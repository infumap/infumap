// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const worker = readFileSync(new URL("./background.js", import.meta.url), "utf8");
const tab = { title: "Example", url: "https://example.org/" };
const saved = { success: true };
const expired = { success: false, err: "auth" };
const renewed = { success: true, accessToken: "new", refreshToken: "rotated" };
const offline = new TypeError("Failed to fetch");

function extension(...responses) {
  const state = {
    requests: [], badges: [], delays: [], optionsOpened: false,
    settings: { baseUrl: "https://server.example/", accessToken: "old", refreshToken: "refresh" }
  };
  const chrome = {
    action: {
      onClicked: { addListener(listener) { state.click = listener; } },
      setBadgeBackgroundColor() {},
      setBadgeText({ text }) { state.badges.push(text); },
      setTitle({ title }) { state.title = title; }
    },
    runtime: { openOptionsPage() { state.optionsOpened = true; } },
    storage: { local: {
      get(defaults) { return { ...defaults, ...state.settings }; },
      set(values) { Object.assign(state.settings, values); },
      remove(keys) { for (const key of keys) delete state.settings[key]; }
    } }
  };
  runInNewContext(worker, {
    chrome, crypto,
    setTimeout(resolve, delay) { state.delays.push(delay); resolve(); },
    async fetch(url, { body, headers }) {
      state.requests.push({ url, authorization: headers.Authorization, ...JSON.parse(body) });
      const response = responses.shift();
      if (response instanceof Error) throw response;
      return response instanceof Response ? response : Response.json(response);
    }
  });
  return state;
}

test("a bookmark links the full title in UTF-16 units, falling back to the URL for untitled tabs", async () => {
  for (const title of ["Page 🌎", ""]) {
    const state = extension(saved);
    await state.click({ ...tab, title });
    const note = JSON.parse(state.requests[0].jsonData);
    assert.equal(note.title, title || tab.url);
    assert.deepEqual(note.urls, [{ start: 0, end: title ? 7 : tab.url.length, url: tab.url }]);
    assert.ok(!("url" in note));
  }
});

test("a transient failure retries the same note, a new click gets a new ID", async () => {
  const state = extension(offline, saved, saved);
  await state.click(tab);
  await state.click(tab);
  const [first, retry, next] = state.requests;
  assert.match(JSON.parse(first.jsonData).id, /^[a-f0-9]{32}$/);
  assert.deepEqual(retry, { ...first, bookmarkRetry: true });
  assert.notEqual(JSON.parse(first.jsonData).id, JSON.parse(next.jsonData).id);
  assert.deepEqual(state.badges, ["", ""]);
  assert.equal(state.delays.length, 1);
  assert.ok(state.delays[0] > 0);
});

test("a connection lost reading the response body also retries", async () => {
  const broken = new Response(new ReadableStream({ start(controller) { controller.error(offline); } }));
  const state = extension(broken, saved);
  await state.click(tab);
  assert.deepEqual(state.requests[1], { ...state.requests[0], bookmarkRetry: true });
  assert.deepEqual(state.badges, [""]);
});

test("two connection failures show a warning and keep the pairing", async () => {
  const state = extension(offline, offline, saved);
  await state.click(tab);
  assert.equal(state.requests.length, 2);
  assert.match(state.title, /Could not confirm/);
  assert.equal(state.settings.refreshToken, "refresh");
  assert.equal(state.optionsOpened, false);
  await state.click(tab);
  assert.deepEqual(state.badges, ["!", ""]);
});

test("network retry and token renewal in either order keep the original note ID", async () => {
  for (const state of [extension(offline, expired, renewed, saved), extension(expired, renewed, offline, saved)]) {
    await state.click(tab);
    const adds = state.requests.filter(r => r.url.endsWith("/ingest/add-item"));
    assert.equal(adds.length, 3);
    assert.ok(adds.every(r => r.jsonData === adds[0].jsonData));
    assert.equal(adds[2].authorization, "Bearer new");
    assert.equal(adds[2].bookmarkRetry, true);
    assert.equal(state.settings.refreshToken, "rotated");
    assert.deepEqual(state.badges, [""]);
  }
});

test("a lost refresh reply, HTTP error, invalid JSON or server rejection is not retried", async () => {
  for (const responses of [[expired, offline], [new Response(null, { status: 503 })],
    [new Response("<html>")], [{ success: false, err: "server" }]]) {
    const state = extension(...responses);
    await state.click(tab);
    assert.equal(state.requests.length, responses.length);
    assert.deepEqual(state.badges, ["!"]);
    assert.equal(state.optionsOpened, false);
  }
});

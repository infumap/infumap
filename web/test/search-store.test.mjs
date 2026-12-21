/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import assert from "node:assert/strict";
import test from "node:test";
import { makeSearchStore, SEARCH_MORE_BUTTON_FOCUS_INDEX } from "../src/store/StoreProvider_Search.ts";

const scope = { kind: "collection", id: "books" };
const hit = id => ({ path: [{ id, itemType: "note" }] });
const firstPage = { results: [hit("one")], hasMore: true };

test("a failed replacement search clears the old results and disables More", () => {
  const search = makeSearchStore();
  search.finish(search.begin("A", scope), firstPage);
  search.setFocusedIndex(0);
  search.setText("B");
  const next = search.begin("B", scope);
  assert.equal(search.beginMore(), null);
  search.finish(next, null);
  assert.equal(search.text(), "B");
  assert.equal(search.session(), null);
  assert.equal(search.focusedIndex(), -1);
  assert.equal(search.beginMore(), null);
});

test("More retries the submitted query and page after a failure, preserving the draft and focus", () => {
  const search = makeSearchStore();
  search.finish(search.begin("A", scope), firstPage);
  search.setText("edited");
  search.focusMore(0);
  const more = search.beginMore();
  assert.deepEqual(more, { text: "A", scope, page: 2 });
  assert.equal(search.beginMore(), null);
  search.finish(more, null);
  assert.equal(search.focusedIndex(), SEARCH_MORE_BUTTON_FOCUS_INDEX);
  assert.equal(search.moreReturnIndex(), 0);
  const retry = search.beginMore();
  assert.deepEqual(retry, more);
  search.finish(retry, { results: [hit("two")], hasMore: false });
  assert.deepEqual(search.session().results, [hit("one"), hit("two")]);
  assert.equal(search.text(), "edited");
  assert.equal(search.beginMore(), null);
});

test("only the latest submission can finish, even when the text and scope are identical", () => {
  const search = makeSearchStore();
  const old = search.begin("A", scope);
  const current = search.begin("A", scope);
  assert.equal(search.finish(old, firstPage), false);
  assert.equal(search.finish(current, firstPage), true);
  const more = search.beginMore();
  const replacement = search.begin("B", scope);
  assert.equal(search.finish(more, null), false);
  assert.equal(search.finish(replacement, { results: [], hasMore: false }), true);
  assert.equal(search.session().text, "B");
});

test("leaving Search cancels pending work while logout or discard also clears the workspace", () => {
  const search = makeSearchStore();
  search.setText("A");
  search.finish(search.begin("A", scope), firstPage);
  search.layout.pageId = "page";
  search.layout.linkIds = ["link"];
  const more = search.beginMore();
  search.cancelPending();
  assert.equal(search.finish(more, firstPage), false);
  assert.deepEqual(search.session().results, firstPage.results);
  const retry = search.beginMore();
  search.clear();
  assert.equal(search.finish(retry, firstPage), false);
  assert.equal(search.session(), null);
  assert.equal(search.text(), "");
  assert.deepEqual(search.layout, { pageId: null, linkIds: [] });
});

test("only the current status subscriber receives progress, including after clearing empty input", () => {
  const search = makeSearchStore();
  const received = [];
  const status = { attentionCount: 4, processingCount: 1200, checking: true, pageLimit: 200 };
  assert.equal(search.statusSubscriber(), null);
  const first = search.subscribeStatus(value => received.push(value));
  const delayed = search.statusSubscriber();
  const second = search.subscribeStatus(value => received.push(value));
  first();
  delayed(status);
  assert.deepEqual(received, []);
  search.clear();
  const active = search.statusSubscriber();
  active(status);
  assert.deepEqual(received, [status]);
  second();
  assert.equal(search.statusSubscriber(), null);
  active(status);
  assert.equal(received.length, 1);
});

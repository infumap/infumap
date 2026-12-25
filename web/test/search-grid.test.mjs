/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import assert from "node:assert/strict";
import test from "node:test";
import { searchGridColumns, searchMatchRow, searchResultLocation, searchResultPdfPage } from "../src/util/search-results.ts";

const home = { itemType: "page", title: "Home" };
const trips = { itemType: "page", title: "Trips" };
const title = { sourceKind: "item_title", text: "Trips" };

test("a page result links to its parent and a root page has no location button", () => {
  assert.deepEqual(searchResultLocation({ path: [home, trips] }), { title: "Home", path: "Home" });
  assert.equal(searchResultLocation({ path: [home] }), null);
});

test("the caption names the closest page and keeps the full containing path for the tooltip", () => {
  const path = [home, trips, { itemType: "table", title: "Hotels" }, { itemType: "note" }, { itemType: "image" }];
  assert.deepEqual(searchResultLocation({ path }), { title: "Trips", path: "Home / Trips / Hotels / [note]" });
  assert.equal(searchResultLocation({ path: [{ itemType: "page", title: " " }, trips] }).title, "Untitled page");
});

test("PDF navigation uses the first available positive page even when the title ranked first", () => {
  const result = { fragmentMatch: title, additionalFragmentMatches: [{ pageStart: 0 }, { pageStart: 12 }, { pageStart: 4 }] };
  assert.equal(searchResultPdfPage(result), 12);
  assert.equal(searchResultPdfPage({ fragmentMatch: title }), undefined);
});

test("document and chat previews prefer a matched passage over an earlier occurrence of the query", () => {
  const rows = ["Trips", "Cortina", "Bus to **Cortina** at 10:30"];
  const passage = { sourceKind: "markdown", text: "... bus to Cortina at 10:30 …" };
  assert.equal(searchMatchRow({ fragmentMatch: title, additionalFragmentMatches: [passage] }, "Cortina", rows), 2);
  assert.equal(searchMatchRow({ fragmentMatch: title }, "Trips", rows), -1);
});

test("split passages fall back to the query or leave the scroll position alone", () => {
  const result = { fragmentMatch: { sourceKind: "chat", text: "早上 train to Zürich" } };
  const rows = ["早上", "Train to Zürich"];
  assert.equal(searchMatchRow(result, "ZÜRICH", rows), 1);
  assert.equal(searchMatchRow(result, "missing", rows), -1);
});

test("the grid leaves room for page names on phones while retaining six desktop columns", () => {
  assert.equal(searchGridColumns(0), 1);
  assert.equal(searchGridColumns(390), 2);
  assert.equal(searchGridColumns(1320), 6);
});

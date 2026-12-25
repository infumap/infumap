/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import assert from "node:assert/strict";
import test from "node:test";
import { calcCatalogLayout } from "../src/layout/catalog.ts";
import { makeSearchStore } from "../src/store/StoreProvider_Search.ts";
import { catalogLocations, searchExcerptParts, searchMatchRow } from "../src/util/search-results.ts";

test("a narrow search catalog keeps the path beside the preview", () => {
  const search = calcCatalogLayout(320, 1.5, 1, true);
  assert.equal(search.showDetailColumn, true);
  assert.equal(search.compactSearchRow, true);
  assert.ok(search.contentWidthPx - search.previewColumnWidthPx >= 200);
  assert.equal(calcCatalogLayout(320, 1.5, 1).showDetailColumn, false);
  assert.equal(calcCatalogLayout(1000, 1.5, 1, true).compactSearchRow, false);
});

test("the location link leaves room for catalog details even with a wide preview aspect", () => {
  for (const width of [320, 1000]) {
    const search = calcCatalogLayout(width, 3, 1, true);
    const scaled = calcCatalogLayout(width / 2, 3, 0.5, true);
    assert.ok(search.captionHeightPx > 0);
    assert.ok(search.rowHeightPx - search.captionHeightPx >= 148);
    assert.equal(scaled.captionHeightPx, search.captionHeightPx / 2);
    assert.equal(scaled.rowHeightPx, search.rowHeightPx / 2);
    assert.equal(calcCatalogLayout(width, 1.5, 1).captionHeightPx, 0);
  }
});

test("the same page can have many hits, but identically named pages need additional context", () => {
  const page = (id, title) => ({ id, title, itemType: "page" });
  const a = { path: [page("trips", "Trips"), page("a", "Photos"), { itemType: "image" }] };
  const b = { path: [page("work", "Work"), page("b", "Photos"), { itemType: "image" }] };
  assert.equal(catalogLocations([a, a])[1].title, "Photos");
  assert.deepEqual(catalogLocations([a, b]).map(loc => loc.title), ["Trips / Photos", "Work / Photos"]);
  assert.equal(catalogLocations([{ path: [page("home", "Home")] }])[0], null);
});

test("highlighting preserves the original excerpt and treats search punctuation as text", () => {
  const text = "<Cortina> / ZÜRICH and cortina.";
  const parts = searchExcerptParts(text, "cortina (Zürich)*", 100);
  assert.equal(parts.join(""), text);
  assert.deepEqual(parts.filter((_, i) => i % 2), ["Cortina", "ZÜRICH", "cortina"]);
  assert.deepEqual(searchExcerptParts(text, "(.*)", 100), [text]);
  const long = searchExcerptParts("Long introduction. ".repeat(20) + text, "Cortina", 50);
  assert.ok(long.join("").indexOf("Cortina") < 25);
});

test("jumping to a secondary match targets that passage, including across rendered blocks", () => {
  const result = {
    fragmentMatch: { sourceKind: "markdown", fragmentOrdinal: 2, text: "First train to Cortina" },
    additionalFragmentMatches: [
      { sourceKind: "markdown", fragmentOrdinal: 9, text: "Last train to Cortina" },
      { sourceKind: "markdown", fragmentOrdinal: 15, text: "Cortina to Venice" },
    ],
  };
  const rows = ["First train to Cortina", "Last train", "", "to **Cortina**", "Cortina to Venice"];
  assert.equal(searchMatchRow(result, "Cortina", rows), 0);
  assert.equal(searchMatchRow(result, "Cortina", rows, 9), 3);
  assert.equal(searchMatchRow(result, "Cortina", rows, 15), 4);
  assert.equal(searchMatchRow(result, "Cortina", rows, 19), -1);
  assert.equal(searchMatchRow(result, "Cortina", rows.slice(0, 1), 9), -1);
});

test("scores are optional and row indexes stay aligned when a result has no target", () => {
  const search = makeSearchStore();
  const valid = { path: [{ itemType: "image", id: "lake" }] };
  search.finish(search.begin("Lake", { kind: "everything" }), { results: [{ path: [] }, valid], hasMore: false });
  assert.equal(search.session().results[0], valid);
  assert.equal(search.showScores(), false);
  search.setShowScores(true);
  assert.equal(search.showScores(), true);
  search.clear();
  assert.equal(search.showScores(), false);
});

/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import type { BoundingBox } from "../util/geometry";
import type { Uid } from "../util/uid";
import type { StoreContextModel } from "../store/StoreProvider";
import { VeFns } from "../layout/visual-element";
import { ClientOnlyItemKind, type Item, type ItemTypeMixin } from "./base/item";
import { ArrangeAlgorithm } from "./page-item";
import {
  QUERY_WORKSPACE_CONTROLS_HEIGHT_PX, QUERY_WORKSPACE_SETTINGS_ROW_GAP_PX, QUERY_WORKSPACE_SETTINGS_ROW_HEIGHT_PX,
} from "./query-workspace";

export const SEARCH_WORKSPACE_TOP_INSET_PX = 25;
export const SEARCH_WORKSPACE_RESULTS_TOP_GAP_PX = 18;
export const SEARCH_WORKSPACE_MORE_BUTTON_WIDTH_PX = 92;
export const SEARCH_WORKSPACE_MORE_BUTTON_HEIGHT_PX = 38;
export const SEARCH_WORKSPACE_MORE_SECTION_GAP_PX = 14;
export const SEARCH_WORKSPACE_MORE_SECTION_BOTTOM_INSET_PX = 18;
export const SEARCH_WORKSPACE_ARRANGE_SELECTOR_HEIGHT_PX = 20;
export const SEARCH_WORKSPACE_ARRANGE_SELECTOR_WIDTH_PX = 64;
export const SEARCH_WORKSPACE_ARRANGE_SELECTOR_RIGHT_INSET_PX = 30;
export const SEARCH_WORKSPACE_ARRANGE_SELECTOR_RESULTS_OVERLAP_PX = Math.round(SEARCH_WORKSPACE_ARRANGE_SELECTOR_HEIGHT_PX / 2);
export const SEARCH_WORKSPACE_ARRANGE_SELECTOR_RESULTS_GAP_PX = 6;

export function markAsQuerySearchResultsPage(item: Item): void {
  item.clientOnly = true;
  item.clientOnlyKind = ClientOnlyItemKind.QuerySearchResultsPage;
}

export function isQuerySearchResultsPage(item: ItemTypeMixin | null): boolean {
  if (item == null) { return false; }
  const maybeItem = item as Partial<Item>;
  return maybeItem.clientOnly === true && maybeItem.clientOnlyKind == ClientOnlyItemKind.QuerySearchResultsPage;
}

export function markAsQuerySearchResultLink(item: Item): void {
  item.clientOnly = true;
  item.clientOnlyKind = ClientOnlyItemKind.QuerySearchResultLink;
}

export function isQuerySearchResultLink(item: ItemTypeMixin | null): boolean {
  if (item == null) { return false; }
  const maybeItem = item as Partial<Item>;
  return maybeItem.clientOnly === true && maybeItem.clientOnlyKind == ClientOnlyItemKind.QuerySearchResultLink;
}

export function searchGridResultForPath(store: StoreContextModel, path: string | null | undefined) {
  if (!path || store.general.searchResultsArrangeAlgorithm() != ArrangeAlgorithm.Grid) { return null; }
  const linkId = VeFns.veidFromPath(path).linkIdMaybe;
  if (!linkId) { return null; }
  const index = store.search.layout.linkIds.indexOf(linkId);
  const session = store.search.session();
  if (!session?.results[index]) { return null; }
  return { index, result: session.results[index], query: session.text, count: session.results.length };
}

/** A text popup is a virtual page. The source path still identifies the corresponding search result. */
export function searchGridPopup(store: StoreContextModel) {
  return searchGridResultForPath(store, store.history.currentPopupSpec()?.vePath);
}

export function searchResultsFooterHostId(searchItemId: Uid): string {
  return `search-results-footer-${searchItemId}`;
}

export function calcSearchWorkspaceResultsTopPx(): number {
  return SEARCH_WORKSPACE_TOP_INSET_PX
    + QUERY_WORKSPACE_CONTROLS_HEIGHT_PX
    + QUERY_WORKSPACE_SETTINGS_ROW_GAP_PX
    + QUERY_WORKSPACE_SETTINGS_ROW_HEIGHT_PX
    + SEARCH_WORKSPACE_RESULTS_TOP_GAP_PX;
}

export function calcSearchWorkspaceResultsFooterHeightPx(showMoreButton: boolean): number {
  if (!showMoreButton) {
    return 0;
  }
  return SEARCH_WORKSPACE_MORE_BUTTON_HEIGHT_PX + SEARCH_WORKSPACE_MORE_SECTION_GAP_PX + SEARCH_WORKSPACE_MORE_SECTION_BOTTOM_INSET_PX;
}

export function calcSearchWorkspaceResultsBoundsPx(boundsPx: BoundingBox): BoundingBox {
  const topPx = calcSearchWorkspaceResultsTopPx();
  return {
    x: 0,
    y: topPx,
    w: boundsPx.w,
    h: Math.max(0, boundsPx.h - topPx),
  };
}

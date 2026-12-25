/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { openWorkItemEditor } from "../components/toolbar/workItemPopupSize";
import { ItemFns } from "../items/base/item-polymorphism";
import { isDivider } from "../items/divider-item";
import { asFileItem, FileFns, isFile } from "../items/file-item";
import { isLink } from "../items/link-item";
import { asNoteItem, isNote, NoteFns } from "../items/note-item";
import { ArrangeAlgorithm, isPage } from "../items/page-item";
import { isQueryItem } from "../items/query-item";
import { isRating } from "../items/rating-item";
import { isText, TextFns } from "../items/text-item";
import { isWork } from "../items/work-item";
import { arrangeNow, requestArrange } from "../layout/arrange";
import { initiateLoadItemMaybe } from "../layout/load";
import { navigateToContainingPageOfItemAndFocus, switchToPage } from "../layout/navigation";
import { VesCache } from "../layout/ves-cache";
import { VeFns, type VisualElement } from "../layout/visual-element";
import type { SearchResult } from "../server";
import type { StoreContextModel } from "../store/StoreProvider";
import { searchResultPdfPage } from "../util/search-grid";
import { searchResultTargetId } from "../util/search-result-display";
import { SEARCH_WORKSPACE_UID } from "../util/uid";

export function revealSearchResult(store: StoreContextModel, result: SearchResult): void {
  const id = searchResultTargetId(result);
  if (!id) { return; }
  if (store.history.currentPopupSpec()) { store.history.popPopup(); }
  void navigateToContainingPageOfItemAndFocus(store, id);
}

export function openResultPage(store: StoreContextModel, pageId: string): void {
  if (store.history.currentPopupSpec()) { store.history.popPopup(); }
  // Search links are temporary and must not become part of the destination page's identity.
  switchToPage(store, VeFns.veidFromId(pageId), true, false, false);
}

export function openSearchResultPopup(store: StoreContextModel, ve: VisualElement): void {
  if (store.general.searchResultsArrangeAlgorithm() != ArrangeAlgorithm.Grid) {
    const bounds = VeFns.veBoundsRelativeToDesktopPx(store, ve);
    ItemFns.handleOpenPopupClick(ve, store, false, { x: bounds.x + bounds.w / 2, y: bounds.y + bounds.h / 2 });
    return;
  }
  const path = VeFns.veToPath(ve);
  if (isText(ve.displayItem)) {
    void TextFns.openDocumentPopup(ve, store).then(() => {
      if (store.history.currentPopupSpec()?.vePath == path) { store.history.setCurrentPopupRestoreFocusPath(path); }
    });
  } else if (isQueryItem(ve.displayItem)) {
    ItemFns.handleOpenPopupClick(ve, store);
    store.history.setCurrentPopupRestoreFocusPath(path);
  } else {
    // Use the desktop cell popup for all previews, even when the original lives in an attachment or table.
    store.history.replacePopup({ actualVeid: VeFns.actualVeidFromVe(ve), vePath: path, restoreFocusPath: path });
    requestArrange(store, "search-result-popup");
  }
}

/** Both the caption and preview remember the clicked result, without scrolling a partially visible row. */
export function activateGridResult(
  store: StoreContextModel, ve: VisualElement, action: "reveal" | "open" | "preview", clickX?: number,
): void {
  const linkId = ve.actualLinkItemMaybe?.id;
  if (!linkId || !ve.parentPath) { return; }
  const index = store.search.layout.linkIds.indexOf(linkId);
  const result = store.search.session()?.results[index];
  if (!result) { return; }
  const id = searchResultTargetId(result);
  if (!id) { return; }
  store.search.setFocusedIndex(index);
  if (isLink(ve.displayItem)) {
    // Don't put focus on the still-loading link. Its toolbar would start editing the link target.
    const parentPath = ve.parentPath;
    const workspace = VeFns.parentPath(parentPath);
    store.history.setFocus(workspace);
    if (action == "reveal") { revealSearchResult(store, result); return; }
    void initiateLoadItemMaybe(store, id).then(() => {
      if (store.history.currentRootItemId() != SEARCH_WORKSPACE_UID || store.history.getFocusPathMaybe() != workspace ||
          store.search.session()?.results[index] !== result || store.search.focusedIndex() != index) { return; }
      arrangeNow(store, "search-click-loaded");
      const loaded = VesCache.render.getChildren(parentPath)()[index]?.get();
      if (loaded && !isLink(loaded.displayItem)) { activateGridResult(store, loaded, action, clickX); }
    });
    return;
  }
  store.history.setFocus(VeFns.veToPath(ve));
  const item = ve.displayItem;
  if (action == "reveal") { revealSearchResult(store, result); return; }
  if (id != item.id) {
    // A generated answer stands for the work item, even if the answer is itself a bookmark or page.
    openSearchResultPopup(store, ve);
    return;
  }
  if (isDivider(item) || isRating(item)) {
    // An enlarged separator or rating loses the context that gives it meaning.
    revealSearchResult(store, result);
  } else if (isPage(item) && action == "open") {
    openResultPage(store, id);
  } else if (isNote(item)) {
    const note = asNoteItem(item);
    const url = NoteFns.wholeTitleUrl(note);
    if (url) {
      NoteFns.handleLinkClick(ve, store, url);
      arrangeNow(store, "search-bookmark");
    } else if (NoteFns.calcSpatialDimensionsBl(note, true).h <= 3) {
      revealSearchResult(store, result);
    } else {
      openSearchResultPopup(store, ve);
    }
  } else if (isFile(item) && item.origin == null && asFileItem(item).mimeType == "application/pdf") {
    FileFns.handleLinkClick(ve, searchResultPdfPage(result));
    arrangeNow(store, "search-pdf");
  } else if (isWork(item)) {
    arrangeNow(store, "search-work-item");
    openWorkItemEditor(store, clickX);
  } else {
    openSearchResultPopup(store, ve);
  }
}

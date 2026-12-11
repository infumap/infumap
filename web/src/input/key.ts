/*
  Copyright (C) The Infumap Authors
  This file is part of Infumap.

  This program is free software: you can redistribute it and/or modify
  it under the terms of the GNU Affero General Public License as
  published by the Free Software Foundation, either version 3 of the
  License, or (at your option) any later version.

  This program is distributed in the hope that it will be useful,
  but WITHOUT ANY WARRANTY; without even the implied warranty of
  MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
  GNU Affero General Public License for more details.

  You should have received a copy of the GNU Affero General Public License
  along with this program.  If not, see <https://www.gnu.org/licenses/>.
*/

import { isAnswerOrInAnswer } from "../items/work-item";
import { answerVeMaybe, offerDetachToEditFocused } from "./answer_detach";
import { collectionModeActive, exitCollectionMode } from "../items/collection-mode";
import { itemCanEdit } from "../items/base/capabilities-item";
import { ArrangeAlgorithm, PageFns, asPageItem, isPage, pageUsesEmbeddedInteractiveMode } from "../items/page-item";
import { ImageFns, isImage } from "../items/image-item";
import { TableFns, isTable } from "../items/table-item";
import { asAttachmentsItem, isAttachmentsItem } from "../items/base/attachments-item";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { arrangeNow, arrangeVirtual } from "../layout/arrange";
import { InitiateLoadResult, initiateLoadChildItemsMaybe, initiateLoadItemMaybe } from "../layout/load";
import { calcJustifiedPagePaddingPx } from "../layout/arrange/justified_metrics";
import { catalogResultControlsTopInsetPx } from "../layout/catalog-display";
import { findClosest, FindDirection, findDirectionFromKeyCode } from "../layout/find";
import { navigateToContainingPageOfItemAndFocus, switchToPage } from "../layout/navigation";
import { isEmptyVeid, VeFns, Veid, VisualElement, VisualElementFlags, veFlagIsRoot, isTableView, type ListPageRowBand, type VisualElementPath } from "../layout/visual-element";


import { StoreContextModel } from "../store/StoreProvider";
import { itemState } from "../store/ItemState";
import { panic } from "../util/lang";
import { IS_MAC } from "../util/platform";
import { calculateCalendarWindowForPage } from "../util/calendar-layout";
import { mouseMove_handleNoButtonDown } from "./mouse_move";
import { CursorEventState, MouseAction, MouseActionState } from "./state";
import { canCreateItemsOnCurrentPage, newItemInContext } from "./create";
import { isLink } from "../items/link-item";
import { VesCache } from "../layout/ves-cache";
import { serverOrRemote } from "../server";
import { Item, ItemType } from "../items/base/item";
import { HitInfoFns } from "./hit";
import { EMPTY_UID, UMBRELLA_PAGE_UID, type Uid } from "../util/uid";
import { clearRowRangeSelectionMaybe, extendRowRangeSelection } from "./row_selection";
import { asContainerItem, isContainer } from "../items/base/container-item";
import { MOUSE_RIGHT, focusPathInPopupForBackMaybe, mouseDownHandler } from "./mouse_down";
import { CompositeFns, isComposite } from "../items/composite-item";
import { FileFns, isFile } from "../items/file-item";
import { TextFns, isText } from "../items/text-item";
import { NoteFns, isNote } from "../items/note-item";
import { PasswordFns, isPassword } from "../items/password-item";
import { ItemFns } from "../items/base/item-polymorphism";
import { getVePropertiesForItem } from "../layout/arrange/util";
import { isPlaceholder } from "../items/placeholder-item";
import {
  QUERY_SEARCH_MORE_BUTTON_FOCUS_INDEX,
  getQuerySearchFocusedResultIndex,
  getQuerySearchHasMoreResults,
  getQuerySearchResults,
  isQueryItem,
  isQuerySearchResultsPage,
  requestQuerySearchLoadMore,
  setQuerySearchFocusedResultIndex,
} from "../items/query-item";
import type { SearchResult } from "../server";
import { commitActiveToolbarTitleEdit } from "./toolbar_title";
import { commitActiveTextEdit, refocusActiveTextEdit } from "./edit";
import { closeToolbarDialog } from "../components/toolbar/toolbarDialog";
import { CREATE_KEYS } from "../components/HelpContent";


/**
 * Whether or not the value of KeyboardEvent.code corresponds to one of the arrow keys.
 */
export function isArrowKey(key: string) {
  if (key == "ArrowDown") { return true; }
  if (key == "ArrowUp") { return true; }
  if (key == "ArrowLeft") { return true; }
  if (key == "ArrowRight") { return true; }
  return false;
}

function isReservedTabKey(ev: KeyboardEvent): boolean {
  return ev.code == "Tab" && !ev.ctrlKey && !ev.metaKey && !ev.altKey;
}

function targetShouldKeepNativeTabBehavior(ev: KeyboardEvent): boolean {
  const target = ev.target;
  return target instanceof HTMLInputElement ||
    target instanceof HTMLTextAreaElement ||
    target instanceof HTMLSelectElement ||
    target instanceof HTMLButtonElement ||
    target instanceof HTMLAnchorElement;
}

function isHelpKey(ev: KeyboardEvent): boolean {
  return ev.key == "?" && !ev.ctrlKey && !ev.metaKey && !ev.altKey;
}

/**
 * A read-only document page (e.g. a text file shown as a document) makes its whole body contenteditable so native text
 * selection works across its rows, and the page blocks all input. A click in its text focuses that body, but it
 * isn't a text field, so the global shortcuts must keep working. Only Shift+arrow keys (and the like) extend the
 * selection natively. Keys the global handler doesn't recognize, such as Ctrl/Cmd+C and Ctrl/Cmd+A, reach the browser
 * either way.
 */
function isReadOnlyDocumentSelectionKey(ev: KeyboardEvent): boolean {
  return ev.shiftKey && (isArrowKey(ev.code) || ev.code == "Home" || ev.code == "End" ||
    ev.code == "PageUp" || ev.code == "PageDown");
}

function targetShouldKeepNativeKeyboardBehavior(ev: KeyboardEvent): boolean {
  const target = ev.target;
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  if (target.isContentEditable && target.closest("[data-infumap-read-only-document]") != null) {
    return isReadOnlyDocumentSelectionKey(ev);
  }
  return target instanceof HTMLInputElement ||
    target instanceof HTMLTextAreaElement ||
    target instanceof HTMLSelectElement ||
    target instanceof HTMLButtonElement ||
    target instanceof HTMLAnchorElement ||
    target.isContentEditable;
}

/**
 * Whether a container's children are drawn under its own visual element, so Enter can move focus to one of them.
 * A container drawn as a line item (a table row, a list page line) or as an attachment (an icon on a spatial item, a
 * cell in a table row) doesn't draw its children there - even the rows of a container expanded in a table are drawn
 * as rows of the table, not under the container's row. Moving focus into one of those would focus something that
 * isn't on screen, so Enter pops it up instead, like a page in a table.
 * This is decided from flags rather than by looking for the child's visual element, because table rows are only
 * arranged for the visible scroll window: a child drawn in place can still be missing.
 */
function childrenRenderedInPlace(ve: VisualElement): boolean {
  return !(ve.flags & (VisualElementFlags.LineItem | VisualElementFlags.Attachment));
}

function pageEmbeddedInteractiveStatusAppliesForEnter(ve: VisualElement): boolean {
  return isPage(ve.displayItem) &&
    !(ve.flags & VisualElementFlags.InsideTable) &&
    childrenRenderedInPlace(ve) &&
    pageUsesEmbeddedInteractiveMode(asPageItem(ve.displayItem));
}

interface ActiveSearchWorkspace {
  searchItemId: string,
  searchVePath: string,
  resultsCount: number,
  results: Array<SearchResult>,
  resultChildVes: Array<VisualElement>,
  resultsPageVe: VisualElement | null,
}

function pathIsSameOrDescendant(path: string, ancestorPath: string): boolean {
  let currentPath: string | null = path;
  while (currentPath) {
    if (currentPath == ancestorPath) {
      return true;
    }
    currentPath = VeFns.parentPath(currentPath);
    if (currentPath == "") {
      break;
    }
  }
  return false;
}

function getActiveSearchWorkspace(store: StoreContextModel): ActiveSearchWorkspace | null {
  if (store.overlay.anOverlayIsVisible()) { return null; }
  if (store.history.currentPopupSpec()) { return null; }

  const listPagePath = store.history.currentPagePath();
  const listPageVeid = store.history.currentPageVeid();
  if (!listPageVeid || !listPagePath) { return null; }

  const listPageItem = itemState.get(listPageVeid.itemId);
  if (!listPageItem || !isPage(listPageItem) || asPageItem(listPageItem).arrangeAlgorithm != ArrangeAlgorithm.List) {
    return null;
  }

  const selectedVeid = store.perItem.getSelectedListPageItem(listPageVeid);
  if (isEmptyVeid(selectedVeid)) {
    return null;
  }

  const selectedItem = itemState.get(selectedVeid.itemId);
  if (!selectedItem || !isQueryItem(selectedItem)) {
    return null;
  }

  const selectedVeSignal = VesCache.render.getSelected(listPagePath)();
  const selectedVe = selectedVeSignal?.get() ?? null;
  if (!selectedVe || !isQueryItem(selectedVe.displayItem)) {
    return null;
  }
  const focusPath = store.history.getFocusPathMaybe();
  const searchVePath = VeFns.veToPath(selectedVe);
  if (!focusPath || !pathIsSameOrDescendant(focusPath, searchVePath)) {
    return null;
  }

  const searchItemId = selectedVe.displayItem.id;
  const results = getQuerySearchResults(store, searchItemId) ?? [];
  const resultsPageVeSignal = VesCache.render.getChildren(VeFns.veToPath(selectedVe))()[0];
  const resultsPageVe = resultsPageVeSignal?.get() ?? null;
  const resultChildVes = resultsPageVe
    ? VesCache.render.getChildren(VeFns.veToPath(resultsPageVe))().map(sig => sig.get())
    : [];

  return {
    searchItemId,
    searchVePath,
    resultsCount: results.length,
    results,
    resultChildVes,
    resultsPageVe,
  };
}

function clampSearchResultIndex(index: number, numResults: number): number {
  if (numResults <= 0) { return -1; }
  if (index < 0) { return -1; }
  return Math.max(0, Math.min(index, numResults - 1));
}

/**
 * Keyboard handling treats both search result layouts as a grid of results: the catalog is a grid with one column.
 * The catalog once kept a separate row selection with the focus ring on the row's item one Tab away, and Enter did a
 * different thing at each level. Its rows hold nothing else the keyboard can reach, so that bought nothing.
 */
function searchResultsPageColumnCount(resultsPageVe: VisualElement | null): number {
  if (!resultsPageVe || !isPage(resultsPageVe.displayItem)) {
    return 1;
  }
  const resultsPage = asPageItem(resultsPageVe.displayItem);
  if (resultsPage.arrangeAlgorithm != ArrangeAlgorithm.Grid) {
    return 1;
  }
  return Math.max(1, resultsPage.gridNumberOfColumns);
}

function getSearchWorkspaceColumnCount(workspace: ActiveSearchWorkspace): number {
  return searchResultsPageColumnCount(workspace.resultsPageVe);
}

function getEffectiveFocusedSearchResultIndex(store: StoreContextModel, workspace: ActiveSearchWorkspace): number {
  const storedFocusedRow = clampSearchResultIndex(
    getQuerySearchFocusedResultIndex(store, workspace.searchItemId),
    workspace.resultsCount,
  );
  if (storedFocusedRow >= 0) {
    return storedFocusedRow;
  }

  const focusPath = store.history.getFocusPathMaybe();
  if (!focusPath) {
    return -1;
  }

  for (let i = 0; i < workspace.resultChildVes.length; i++) {
    const childVe = workspace.resultChildVes[i];
    if (pathIsSameOrDescendant(focusPath, VeFns.veToPath(childVe))) {
      return i;
    }
  }

  return -1;
}

function scrollSearchResultIndexIntoView(store: StoreContextModel, workspace: ActiveSearchWorkspace, resultIndex: number): void {
  scrollSearchResultsPageIndexIntoView(store, workspace.resultsPageVe, getSearchWorkspaceColumnCount(workspace), resultIndex);
}
function scrollSearchResultsPageIndexIntoView(
  store: StoreContextModel,
  resultsPageVe: VisualElement | null,
  numCols: number,
  resultIndex: number,
): void {
  if (!resultsPageVe || !resultsPageVe.viewportBoundsPx || !resultsPageVe.childAreaBoundsPx || !resultsPageVe.cellSizePx || resultIndex < 0) {
    return;
  }

  const veid = VeFns.actualVeidFromVe(resultsPageVe);
  const maxScrollPx = Math.max(0, resultsPageVe.childAreaBoundsPx.h - resultsPageVe.viewportBoundsPx.h);
  if (maxScrollPx <= 0) {
    store.perItem.setPageScrollYProp(veid, 0);
    return;
  }

  const currentProp = store.perItem.getPageScrollYProp(veid);
  const currentScrollPx = currentProp * maxScrollPx;
  const rowIndex = Math.floor(resultIndex / Math.max(1, numCols));
  const resultsPage = asPageItem(resultsPageVe.displayItem);
  const pageTopPaddingPx = catalogResultControlsTopInsetPx(resultsPage) ??
    calcJustifiedPagePaddingPx(resultsPageVe.childAreaBoundsPx.w, resultsPage.justifiedRowAspect);
  const rowTopPx = pageTopPaddingPx + rowIndex * resultsPageVe.cellSizePx.h;
  const rowBottomPx = rowTopPx + resultsPageVe.cellSizePx.h;
  const viewportTopPx = currentScrollPx;
  const viewportBottomPx = currentScrollPx + resultsPageVe.viewportBoundsPx.h;

  let nextScrollPx = currentScrollPx;
  if (rowTopPx < viewportTopPx) {
    nextScrollPx = rowTopPx;
  } else if (rowBottomPx > viewportBottomPx) {
    nextScrollPx = rowBottomPx - resultsPageVe.viewportBoundsPx.h;
  }

  const nextProp = Math.max(0, Math.min(1, nextScrollPx / maxScrollPx));
  if (Math.abs(nextProp - currentProp) > 0.0001) {
    store.perItem.setPageScrollYProp(veid, nextProp);
  }
}

function nextSearchResultIndex(
  resultsCount: number,
  numCols: number,
  baseIndex: number,
  keyCode: string,
): number | null {
  if (baseIndex < 0 || baseIndex >= resultsCount) {
    return null;
  }

  numCols = Math.max(1, numCols);
  const currentRow = Math.floor(baseIndex / numCols);
  const currentCol = baseIndex % numCols;
  const numRows = Math.ceil(resultsCount / numCols);

  const resultIndexForRowAndCol = (row: number, col: number): number => {
    const rowStart = row * numCols;
    const rowEnd = Math.min(rowStart + numCols - 1, resultsCount - 1);
    return Math.min(rowStart + col, rowEnd);
  };

  if (keyCode == "ArrowLeft") {
    if (currentCol == 0) { return null; }
    return baseIndex - 1;
  }
  if (keyCode == "ArrowRight") {
    const rowEnd = Math.min((currentRow + 1) * numCols - 1, resultsCount - 1);
    if (baseIndex >= rowEnd) { return null; }
    return baseIndex + 1;
  }
  if (keyCode == "ArrowUp") {
    if (currentRow == 0) { return null; }
    return resultIndexForRowAndCol(currentRow - 1, currentCol);
  }
  if (keyCode == "ArrowDown") {
    if (currentRow >= numRows - 1) { return null; }
    return resultIndexForRowAndCol(currentRow + 1, currentCol);
  }
  return null;
}


/**
 * A result is a link to the found item, and until that item has loaded (e.g. results just added by More) the link is
 * drawn as itself. Focusing it then would make the link the focused item: the toolbar would show its "link to item"
 * editor, which takes the keyboard focus. So until the item arrives, the focus stays on the workspace with the result's
 * index recorded (arrow keys carry on from it), and moves onto the result once it has loaded.
 */
/** Calls `then`, after an arrange, once the item a result links to has loaded. */
function whenSearchResultLoaded(
  store: StoreContextModel,
  results: Array<SearchResult>,
  resultIndex: number,
  then: () => void,
): void {
  const resultItemId = searchResultItemId(results, resultIndex);
  if (!resultItemId) { return; }
  void initiateLoadItemMaybe(store, resultItemId).then(() => {
    arrangeNow(store, "key-search-result-loaded");
    then();
  });
}

function focusSearchResult(store: StoreContextModel, workspace: ActiveSearchWorkspace, resultIndex: number): void {
  const targetVe = workspace.resultChildVes[resultIndex];
  if (!targetVe) { return; }
  setQuerySearchFocusedResultIndex(store, workspace.searchItemId, resultIndex);
  scrollSearchResultIndexIntoView(store, workspace, resultIndex);

  if (!isLink(targetVe.displayItem)) {
    store.history.setFocus(VeFns.veToPath(targetVe));
    arrangeNow(store, "key-search-focus-result");
    return;
  }

  store.history.setFocus(workspace.searchVePath);
  arrangeNow(store, "key-search-focus-result-loading");
  const searchItemId = workspace.searchItemId;
  whenSearchResultLoaded(store, workspace.results, resultIndex, () => {
    const current = getActiveSearchWorkspace(store);
    // Leave the focus alone if the user moved it while the item was loading.
    if (!current || current.searchItemId != searchItemId ||
        getQuerySearchFocusedResultIndex(store, searchItemId) != resultIndex ||
        store.history.getFocusPathMaybe() != current.searchVePath) {
      return;
    }
    const loadedVe = current.resultChildVes[resultIndex];
    if (!loadedVe || isLink(loadedVe.displayItem)) { return; }
    store.history.setFocus(VeFns.veToPath(loadedVe));
    arrangeNow(store, "key-search-focus-result-ready");
  });
}

/** The query input is above the results, so up from their first row goes straight into editing it. */
function editSearchWorkspaceInput(store: StoreContextModel, workspace: ActiveSearchWorkspace): void {
  setQuerySearchFocusedResultIndex(store, workspace.searchItemId, -1);
  store.history.setFocus(workspace.searchVePath);
  store.overlay.autoFocusSearchInput.set(true);
  arrangeNow(store, "key-search-edit-input");
}

function focusSearchWorkspace(store: StoreContextModel, workspace: ActiveSearchWorkspace): void {
  setQuerySearchFocusedResultIndex(store, workspace.searchItemId, -1);
  store.history.setFocus(workspace.searchVePath);
  arrangeNow(store, "key-search-focus-workspace");
}

function focusListFromSearchWorkspaceMaybe(store: StoreContextModel, workspace: ActiveSearchWorkspace): boolean {
  const currentPagePath = store.history.currentPagePath();
  if (!currentPagePath) { return false; }
  setQuerySearchFocusedResultIndex(store, workspace.searchItemId, -1);
  store.history.setFocus(currentPagePath);
  arrangeNow(store, "key-search-to-list");
  return true;
}

/**
 * Enter or Down from the search workspace (or its query input, once editing has ended) puts the focus ring on the
 * first result. Returns false if there are none.
 */
export function enterSearchResultsMaybe(store: StoreContextModel): boolean {
  const workspace = getActiveSearchWorkspace(store);
  if (!workspace || workspace.resultsCount == 0) { return false; }
  focusSearchResult(store, workspace, 0);
  return true;
}

function searchMoreButtonHasFocus(store: StoreContextModel, workspace: ActiveSearchWorkspace): boolean {
  return getQuerySearchFocusedResultIndex(store, workspace.searchItemId) == QUERY_SEARCH_MORE_BUTTON_FOCUS_INDEX &&
    store.history.getFocusPathMaybe() == workspace.searchVePath;
}

/** The result that had the focus when Down moved to the More button, for Up to go back to. */
let searchMoreButtonReturnIndex = -1;

/** Down from the last row of results moves to the More button below them, if there is one. */
function focusSearchMoreButtonMaybe(store: StoreContextModel, workspace: ActiveSearchWorkspace, fromIndex: number): boolean {
  if (!getQuerySearchHasMoreResults(store, workspace.searchItemId)) { return false; }
  searchMoreButtonReturnIndex = fromIndex;
  setQuerySearchFocusedResultIndex(store, workspace.searchItemId, QUERY_SEARCH_MORE_BUTTON_FOCUS_INDEX);
  store.history.setFocus(workspace.searchVePath);
  // The button is in the footer at the bottom of the results page's scrolled content.
  if (workspace.resultsPageVe) {
    store.perItem.setPageScrollYProp(VeFns.actualVeidFromVe(workspace.resultsPageVe), 1);
  }
  arrangeNow(store, "key-search-focus-more");
  return true;
}

/**
 * Keys on the More button. Enter or space loads the next page of results and, once they arrive, moves on to the first
 * of them, which is what the user asked for more results to see. Up goes back to the result Down came from.
 */
function handleSearchMoreButtonKeyMaybe(store: StoreContextModel, workspace: ActiveSearchWorkspace, code: string): boolean {
  if (!searchMoreButtonHasFocus(store, workspace)) { return false; }

  if (code == "ArrowUp") {
    if (workspace.resultsCount == 0) { return true; }
    const returnIndex = searchMoreButtonReturnIndex >= 0 && searchMoreButtonReturnIndex < workspace.resultsCount
      ? searchMoreButtonReturnIndex
      : workspace.resultsCount - 1;
    focusSearchResult(store, workspace, returnIndex);
    return true;
  }

  if (code == "Enter" || code == "Space") {
    const searchItemId = workspace.searchItemId;
    const firstNewIndex = workspace.resultsCount;
    void requestQuerySearchLoadMore(searchItemId).then(loaded => {
      if (!loaded) { return; }
      arrangeNow(store, "key-search-more-loaded");
      const current = getActiveSearchWorkspace(store);
      // Leave the focus alone if the user moved it while the results were loading.
      if (!current || current.searchItemId != searchItemId || !searchMoreButtonHasFocus(store, current)) { return; }
      if (firstNewIndex < current.resultsCount) {
        focusSearchResult(store, current, firstNewIndex);
      }
    });
    return true;
  }

  // As from the first column of results: back to the list.
  if (code == "ArrowLeft") { return focusListFromSearchWorkspaceMaybe(store, workspace); }

  // Down and Right have nowhere to go, and are not passed on to the page behind.
  return code == "ArrowDown" || code == "ArrowRight";
}

function openSearchResultPopup(store: StoreContextModel, resultVe: VisualElement): void {
  const boundsPx = VeFns.veBoundsRelativeToDesktopPx(store, resultVe);
  ItemFns.handleOpenPopupClick(resultVe, store, false, {
    x: boundsPx.x + boundsPx.w / 2,
    y: boundsPx.y + boundsPx.h / 2,
  });
}

function searchResultItemId(results: Array<SearchResult>, resultIndex: number): Uid | null {
  const path = results[resultIndex]?.path;
  return path?.[path.length - 1]?.id ?? null;
}

function handleSearchWorkspaceArrowMaybe(store: StoreContextModel, ev: KeyboardEvent): boolean {
  const workspace = getActiveSearchWorkspace(store);
  if (!workspace) { return false; }
  if (handleSearchMoreButtonKeyMaybe(store, workspace, ev.code)) { return true; }

  const focusedIndex = getEffectiveFocusedSearchResultIndex(store, workspace);
  const numCols = getSearchWorkspaceColumnCount(workspace);

  if (ev.code == "ArrowLeft" && (focusedIndex < 0 || focusedIndex % numCols == 0)) {
    return focusListFromSearchWorkspaceMaybe(store, workspace);
  }

  if (focusedIndex < 0) {
    if (ev.code == "ArrowDown" && store.history.getFocusPathMaybe() == workspace.searchVePath) {
      return enterSearchResultsMaybe(store);
    }
    return false;
  }

  const nextIndex = nextSearchResultIndex(workspace.resultsCount, numCols, focusedIndex, ev.code);
  if (nextIndex == null) {
    if (ev.code == "ArrowUp") {
      editSearchWorkspaceInput(store, workspace);
    } else if (ev.code == "ArrowDown") {
      focusSearchMoreButtonMaybe(store, workspace, focusedIndex);
    }
    return true;
  }
  focusSearchResult(store, workspace, nextIndex);
  return true;
}

function handleSearchWorkspaceEnterMaybe(store: StoreContextModel): boolean {
  const workspace = getActiveSearchWorkspace(store);
  if (!workspace) { return false; }
  if (handleSearchMoreButtonKeyMaybe(store, workspace, "Enter")) { return true; }

  const focusedIndex = getEffectiveFocusedSearchResultIndex(store, workspace);
  if (focusedIndex >= 0) {
    const resultItemId = searchResultItemId(workspace.results, focusedIndex);
    if (resultItemId) { void navigateToContainingPageOfItemAndFocus(store, resultItemId); }
    return true;
  }

  if (store.history.getFocusPathMaybe() != workspace.searchVePath) { return false; }
  if (!enterSearchResultsMaybe(store)) {
    editSearchWorkspaceInput(store, workspace);
  }
  return true;
}

function handleSearchWorkspaceSpaceMaybe(store: StoreContextModel): boolean {
  const workspace = getActiveSearchWorkspace(store);
  if (!workspace) { return false; }
  if (handleSearchMoreButtonKeyMaybe(store, workspace, "Space")) { return true; }
  const focusedIndex = getEffectiveFocusedSearchResultIndex(store, workspace);
  if (focusedIndex < 0) { return false; }
  const focusedVe = workspace.resultChildVes[focusedIndex];
  if (!focusedVe) { return true; }
  if (!isLink(focusedVe.displayItem)) {
    openSearchResultPopup(store, focusedVe);
    return true;
  }
  // Still loading (see focusSearchResult): open it once it has loaded, if it is still the focused result.
  const searchItemId = workspace.searchItemId;
  whenSearchResultLoaded(store, workspace.results, focusedIndex, () => {
    const current = getActiveSearchWorkspace(store);
    if (!current || current.searchItemId != searchItemId ||
        getEffectiveFocusedSearchResultIndex(store, current) != focusedIndex) {
      return;
    }
    const loadedVe = current.resultChildVes[focusedIndex];
    if (loadedVe && !isLink(loadedVe.displayItem)) { openSearchResultPopup(store, loadedVe); }
  });
  return true;
}

interface SearchResultPopup {
  searchItemId: Uid,
  resultsPageVe: VisualElement,
  resultChildVes: Array<VisualElement>,
  resultIndex: number,
}

/** The open popup, if it shows a search result (opened with space, or stepped to with the arrow keys). */
function searchResultPopupMaybe(store: StoreContextModel): SearchResultPopup | null {
  const popupSpec = store.history.currentPopupSpec();
  if (popupSpec == null || popupSpec.vePath == null) { return null; }
  const resultsPagePath = VeFns.parentPath(popupSpec.vePath);
  if (!resultsPagePath) { return null; }
  const resultsPageVe = VesCache.current.readNode(resultsPagePath);
  if (!resultsPageVe ||
      !isPage(resultsPageVe.displayItem) ||
      !isQuerySearchResultsPage(resultsPageVe.displayItem)) {
    return null;
  }
  const searchVe = resultsPageVe.parentPath ? VesCache.current.readNode(resultsPageVe.parentPath) : null;
  if (!searchVe || !isQueryItem(searchVe.displayItem)) { return null; }
  const resultChildVes = VesCache.render.getChildren(resultsPagePath)().map(sig => sig.get());
  const resultIndex = resultChildVes.findIndex(ve => VeFns.veToPath(ve) == popupSpec.vePath);
  if (resultIndex < 0) { return null; }
  return { searchItemId: searchVe.displayItem.id, resultsPageVe, resultChildVes, resultIndex };
}

/**
 * Arrow keys step the popup through the search results in grid order, keeping the focus ring with it, so closing the
 * popup leaves the ring on the last result shown.
 */
function handleSearchResultPopupArrowMaybe(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (ev.shiftKey || ev.metaKey || ev.ctrlKey || ev.altKey) { return false; }
  const popup = searchResultPopupMaybe(store);
  if (!popup) { return false; }
  const numCols = searchResultsPageColumnCount(popup.resultsPageVe);
  const numResults = popup.resultChildVes.length;
  // Left and right wrap to the adjacent row: browsing results one after another is the common case here.
  const nextIndex =
    ev.code == "ArrowLeft" ? (popup.resultIndex > 0 ? popup.resultIndex - 1 : null) :
    ev.code == "ArrowRight" ? (popup.resultIndex < numResults - 1 ? popup.resultIndex + 1 : null) :
    nextSearchResultIndex(numResults, numCols, popup.resultIndex, ev.code);
  if (nextIndex == null) { return true; }

  setQuerySearchFocusedResultIndex(store, popup.searchItemId, nextIndex);
  scrollSearchResultsPageIndexIntoView(store, popup.resultsPageVe, numCols, nextIndex);
  arrangeNow(store, "key-search-popup-scroll");

  // Read again: the popup opens at the result's position on screen, which scrolling may have changed.
  const resultsPagePath = VeFns.veToPath(popup.resultsPageVe);
  const openTargetMaybe = (): boolean => {
    const targetVe = VesCache.render.getChildren(resultsPagePath)()[nextIndex]?.get();
    // A result still loading is drawn as its link, which must not become the popup (see focusSearchResult).
    if (!targetVe || isLink(targetVe.displayItem)) { return false; }
    openSearchResultPopup(store, targetVe);
    store.history.setCurrentPopupRestoreFocusPath(VeFns.veToPath(targetVe));
    arrangeNow(store, "key-search-popup-step");
    return true;
  };
  if (!openTargetMaybe()) {
    // The popup keeps showing the previous result until this one has loaded, unless the user has moved on or closed it.
    whenSearchResultLoaded(store, getQuerySearchResults(store, popup.searchItemId) ?? [], nextIndex, () => {
      if (searchResultPopupMaybe(store) == null) { return; }
      if (getQuerySearchFocusedResultIndex(store, popup.searchItemId) != nextIndex) { return; }
      openTargetMaybe();
    });
  }
  return true;
}

/** Enter in a search result popup goes to the result's location, as Enter on the focused result does. */
function handleSearchResultPopupEnterMaybe(store: StoreContextModel): boolean {
  const popup = searchResultPopupMaybe(store);
  if (!popup) { return false; }
  const results = getQuerySearchResults(store, popup.searchItemId) ?? [];
  const resultItemId = searchResultItemId(results, popup.resultIndex);
  if (!resultItemId) { return false; }
  store.history.popPopup();
  void navigateToContainingPageOfItemAndFocus(store, resultItemId);
  return true;
}

function handleSearchWorkspaceEscapeMaybe(store: StoreContextModel): boolean {
  const workspace = getActiveSearchWorkspace(store);
  if (!workspace) { return false; }
  const focusedIndex = getEffectiveFocusedSearchResultIndex(store, workspace);
  if (focusedIndex < 0 && !searchMoreButtonHasFocus(store, workspace)) { return false; }
  focusSearchWorkspace(store, workspace);
  return true;
}

/**
 * Top level handler for keydown events.
 */
export function keyDownHandler(store: StoreContextModel, ev: KeyboardEvent): void {
  // Item-local editors may already have handled this key (for example Escape to
  // exit edit mode while preserving item focus). In that case, don't let the
  // document-level handler reinterpret the same key as navigation.
  if (ev.defaultPrevented) { return; }

  // The help overlay is modal: Esc or ? closes it, and other keys do nothing (any editor behind it keeps typing).
  if (store.overlay.helpOverlayVisible.get()) {
    if (ev.code == "Escape" || isHelpKey(ev)) {
      ev.preventDefault();
      store.overlay.helpOverlayVisible.set(false);
    }
    return;
  }

  // IMPORTANT: keep these in sync with the code below.

  const recognizedKeys = [
    "Slash", "Backslash", "Escape", "Enter", "Space", "F2",
    "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown",
    "KeyN", "KeyP", "KeyT", "KeyR", "KeyW", "KeyL", "KeyD", "KeyE", "KeyF", "KeyX",
  ];

  const plainShortcutKeys = [
    "Slash", "KeyN", "KeyP", "KeyT", "KeyR", "KeyW", "KeyL", "KeyD", "KeyE", "KeyX",
  ];

  if (document.activeElement!.id.includes('toolbarTitleDiv')) {
    if (!(document.activeElement instanceof HTMLElement) || !document.activeElement.isContentEditable) {
      return;
    }
    if (ev.code == "Enter" || ev.code == "Escape") {
      commitActiveToolbarTitleEdit(store);
      (document.activeElement! as HTMLElement).blur();
      let selection = window.getSelection();
      if (selection != null) { selection.removeAllRanges(); }
      arrangeNow(store, "key-toolbar-title-commit");
      ev.preventDefault();
    }
    if (isReservedTabKey(ev)) {
      ev.preventDefault();
    }
    return;
  }

  // Ahead of the text edit and native keyboard checks below, because the focus is usually in the editor or the popup.
  // Only the popup closes: the text edit and its selection stay, and a further Escape ends the edit.
  // User settings has no close button: it closes with Escape (even from one of its inputs) or a press outside it.
  if (ev.code == "Escape" && store.overlay.editUserSettingsInfo.get() != null) {
    ev.preventDefault();
    store.overlay.editUserSettingsInfo.set(null);
    return;
  }

  if (ev.code == "Escape" && store.overlay.toolbarPopupInfoMaybe.get()) {
    ev.preventDefault();
    closeToolbarDialog(store);
    refocusActiveTextEdit(store);
    return;
  }

  if (store.overlay.textEditInfo() && !store.overlay.toolbarPopupInfoMaybe.get()) {
    if (ev.code == "Escape") {
      ev.preventDefault();
      commitActiveTextEdit(store, true, "key-escape-exit-edit");
      return;
    }

    if (isReservedTabKey(ev)) {
      ev.preventDefault();
      return;
    }

    // TODO (HIGH)
    // event is fired before content is updated.
    return;
  }

  if (targetShouldKeepNativeKeyboardBehavior(ev)) {
    return;
  }

  // The network status dialog is drawn over everything else, so Escape closes it first. It is not counted by
  // anOverlayIsVisible, so other keys keep working while it is open.
  if (ev.code == "Escape" && store.overlay.networkOverlayVisible.get()) {
    ev.preventDefault();
    store.overlay.networkOverlayVisible.set(false);
    return;
  }

  // The context menu counts as an overlay, so its keys must be handled before the anOverlayIsVisible return below,
  // which would otherwise swallow them. Escape closes it, refreshing hover as when right click does. The create keys
  // shown in the menu create that item where the menu was opened, as clicking the entry does.
  const contextMenuInfo = store.overlay.contextMenuInfo.get();
  if (contextMenuInfo != null) {
    if (ev.code == "Escape") {
      ev.preventDefault();
      store.overlay.contextMenuInfo.set(null);
      mouseMove_handleNoButtonDown(store, store.user.getUserMaybe() != null);
      return;
    }
    if (!ev.ctrlKey && !ev.metaKey && !ev.altKey) {
      const createType = CREATE_KEYS.find(([key, _]) => ev.code == "Key" + key)?.[1];
      if (createType != null) {
        ev.preventDefault();
        newItemInContext(store, createType, contextMenuInfo.hitInfo, contextMenuInfo.posPx);
        return;
      }
    }
  }

  if (isArrowKey(ev.code) && (handleSearchWorkspaceArrowMaybe(store, ev) || handleSearchResultPopupArrowMaybe(store, ev))) {
    ev.preventDefault();
    return;
  }

  if (ev.code == "Enter" && (handleSearchWorkspaceEnterMaybe(store) || handleSearchResultPopupEnterMaybe(store))) {
    ev.preventDefault();
    return;
  }

  if (ev.code == "Space" && handleSearchWorkspaceSpaceMaybe(store)) {
    ev.preventDefault();
    return;
  }

  // input box is in toolbar.
  if (isLink(store.history.getFocusItem())) { return; }

  if (store.overlay.anOverlayIsVisible()) { return; }

  if (isReservedTabKey(ev) && !targetShouldKeepNativeTabBehavior(ev)) {
    ev.preventDefault();
    return;
  }

  // ? is Shift+Slash on some layouts, so it is checked before the Slash key opens the context menu.
  if (isHelpKey(ev)) {
    ev.preventDefault();
    store.overlay.helpOverlayVisible.set(true);
    return;
  }

  if (!recognizedKeys.find(a => a == ev.code)) { return; }

  // The create keys and "/" are unmodified shortcuts. With Ctrl/Cmd/Alt they belong to the browser (e.g. Cmd+R
  // reload, Ctrl+L address bar, Ctrl+D bookmark), so leave them alone rather than creating an item.
  if (plainShortcutKeys.find(a => a == ev.code) && (ev.ctrlKey || ev.metaKey || ev.altKey)) { return; }

  // Above the desktop (the toolbar, including the root page titles in it) the hit falls through to the root page and
  // the item would be created at a negative y, outside the page. As for double click, which does the same check.
  if (plainShortcutKeys.find(a => a == ev.code) && CursorEventState.getLatestDesktopPx(store).y < 0) { return; }

  const hitInfo = HitInfoFns.hit(store, CursorEventState.getLatestDesktopPx(store), [], false);

  if (ev.code == "Slash") {
    if (!canCreateItemsOnCurrentPage(store)) { return; }
    ev.preventDefault();
    store.overlay.contextMenuInfo.set({ posPx: CursorEventState.getLatestDesktopPx(store), hitInfo });
    mouseMove_handleNoButtonDown(store, store.user.getUserMaybe() != null);
  }

  else if (ev.code == "Backslash") {
    return;
  }

  else if (ev.code == "Escape") {
    ev.preventDefault();
    if (MouseActionState.isAction(MouseAction.ResizingCalendarRange)) {
      const resizeState = MouseActionState.getCalendarRangeResize();
      const item = resizeState == null ? null : itemState.get(resizeState.itemId);
      if (resizeState != null && item != null) {
        item.endDateTime = resizeState.originalEndDateTime;
      }
      MouseActionState.set(null);
      store.anItemIsResizing.set(false);
      document.body.style.cursor = "";
      arrangeNow(store, "key-escape-cancel-calendar-range-resize");
      return;
    }
    // Exit text edit mode while keeping focus on the item
    if (store.overlay.textEditInfo()) {
      commitActiveTextEdit(store, true, "key-escape-exit-edit");
      return;
    }
    if (handleSearchWorkspaceEscapeMaybe(store)) {
      return;
    }
    if (store.overlay.selectedVeids.get().length > 0) {
      store.overlay.selectedVeids.set([]);
      arrangeNow(store, "key-escape-clear-selection");
      return;
    }
    // Like right click, Escape on a focused item inside a popup first returns focus to the popup (or the innermost
    // page nested in it) rather than closing the popup.
    const popupFocusPath = focusPathInPopupForBackMaybe(store);
    if (popupFocusPath != null) {
      store.history.setFocus(popupFocusPath);
      arrangeNow(store, "key-escape-focus-popup-from-item");
      return;
    }
    const popupSpec = store.history.currentPopupSpec();
    if (popupSpec) {
      const hasPopupParent = store.history.hasPopupParent();
      store.history.popPopup();
      // Escape should keep focus on the item whose popup was closed. Right click
      // uses its own back/up path and can still move focus elsewhere.
      if (!hasPopupParent && popupSpec.vePath) {
        store.history.setFocus(popupSpec.vePath);
      }
      const topRootVes = VesCache.render.getChildren(VeFns.veToPath(store.umbrellaVisualElement.get()))()[0];
      VesCache.mutate.clearPopup(VeFns.veToPath(topRootVes.get()));
      topRootVes.set(topRootVes.get());
      arrangeNow(store, "key-escape-close-popup");
      return;
    }
    // After the selection and any popup, so Escape still closes a popup opened to look at something while curating,
    // but before moving focus up: leaving the mode is the next thing Escape undoes.
    if (collectionModeActive()) {
      exitCollectionMode();
      return;
    }

    const focusPath = store.history.getFocusPathMaybe();
    const focusVe = focusPath ? VesCache.current.readNode(focusPath) : null;
    if (focusVe && (focusVe.flags & VisualElementFlags.ListPageRoot)) {
      focusParentMaybe(store);
      return;
    }
    if (focusVe && veFlagIsRoot(focusVe.flags)) {
      void mouseDownHandler(store, MOUSE_RIGHT);
      return;
    }

    focusParentMaybe(store);
  }

  else if (isArrowKey(ev.code)) {
    arrowKeyHandler(store, ev);
  }

  else if (ev.code == "Enter") {
    // Ctrl rather than Meta off a Mac: Meta is the Windows/Super key there, which the OS usually takes first.
    if (IS_MAC ? ev.metaKey : ev.ctrlKey) {
      if (!store.dockVisible.get() && !store.topToolbarVisible.get()) {
        store.dockVisible.set(true);
        store.topToolbarVisible.set(true);
      } else {
        store.dockVisible.set(false);
        store.topToolbarVisible.set(false);
      }
      arrangeNow(store, "key-toggle-dock-toolbar");
      return;
    }

    const focusPath = store.history.getFocusPath();
    // Before the focused visual element is required: it may be the source of a popup opened from inside another popup,
    // which isn't drawn any more.
    if (!store.overlay.textEditInfo() && focusFirstChildOfPopupMaybe(store, focusPath)) {
      ev.preventDefault();
      return;
    }
    const focusVe = VesCache.current.readNode(focusPath);
    if (focusVe && !store.overlay.textEditInfo()) {
      const focusIsEmbeddedListPage =
        isPage(focusVe.displayItem) &&
        !!(focusVe.flags & VisualElementFlags.EmbeddedInteractiveRoot) &&
        asPageItem(focusVe.displayItem).arrangeAlgorithm == ArrangeAlgorithm.List;

      if (pageEmbeddedInteractiveStatusAppliesForEnter(focusVe) && ev.shiftKey) {
        ev.preventDefault();
        switchToPage(store, VeFns.actualVeidFromVe(focusVe), true, false, false);
        return;
      }

      if (focusIsEmbeddedListPage && focusFirstChildMaybe(store, focusPath, focusVe)) {
        ev.preventDefault();
        return;
      }

      if (handleFocusedListPageArrowRightMaybe(store)) {
        ev.preventDefault();
        return;
      }

      if (openPopupForFocusedItemMaybe(store, focusVe, false)) {
        ev.preventDefault();
        return;
      }

      if (!isPage(focusVe.displayItem) && focusFirstChildMaybe(store, focusPath, focusVe)) {
        ev.preventDefault();
        return;
      }

      if (isPage(focusVe.displayItem)) {
        if ((veFlagIsRoot(focusVe.flags) || pageEmbeddedInteractiveStatusAppliesForEnter(focusVe)) &&
          focusFirstChildMaybe(store, focusPath, focusVe)) {
          ev.preventDefault();
          return;
        }
      }
    }

    // If an opaque/translucent page has focus (no popup showing), open the popup
    if (focusVe && isPage(focusVe.displayItem) && !store.history.currentPopupSpec()) {
      if (!pageEmbeddedInteractiveStatusAppliesForEnter(focusVe)) {
        ev.preventDefault();
        if (!veFlagIsRoot(focusVe.flags)) {
          // Non-root page: open popup
          PageFns.handleOpenPopupClick(focusVe, store, false);
          return;
        }
      }
    }

    const spec = store.history.currentPopupSpec();
    if (spec && itemState.get(spec.actualVeid.itemId)!.itemType == ItemType.Page) {
      switchToPage(store, store.history.currentPopupSpec()!.actualVeid, true, false, false);
    }
  }

  else if (ev.code == "Space") {
    const focusPath = store.history.getFocusPath();
    const focusVe = VesCache.current.readNode(focusPath);
    if (focusVe && !store.overlay.textEditInfo() && openPopupForFocusedItemMaybe(store, focusVe, true)) {
      ev.preventDefault();
      return;
    }
  }

  else if (ev.code == "F2") {
    ev.preventDefault();
    const focusPath = store.history.getFocusPath();
    const focusVe = VesCache.current.readNode(focusPath);
    if (focusVe) {
      editFocusedItemMaybe(store, focusVe);
    }
  }

  else if (ev.code == "KeyN") {
    ev.preventDefault();
    newItemInContext(store, "note", hitInfo, CursorEventState.getLatestDesktopPx(store));
  }

  else if (ev.code == "KeyP") {
    ev.preventDefault();
    newItemInContext(store, "page", hitInfo, CursorEventState.getLatestDesktopPx(store));
  }

  else if (ev.code == "KeyT") {
    ev.preventDefault();
    newItemInContext(store, "table", hitInfo, CursorEventState.getLatestDesktopPx(store));
  }

  else if (ev.code == "KeyR") {
    ev.preventDefault();
    newItemInContext(store, "rating", hitInfo, CursorEventState.getLatestDesktopPx(store));
  }

  else if (ev.code == "KeyW") {
    ev.preventDefault();
    newItemInContext(store, "password", hitInfo, CursorEventState.getLatestDesktopPx(store));
  }

  else if (ev.code == "KeyL") {
    ev.preventDefault();
    newItemInContext(store, "link", hitInfo, CursorEventState.getLatestDesktopPx(store));
  }

  else if (ev.code == "KeyD") {
    ev.preventDefault();
    newItemInContext(store, "divider", hitInfo, CursorEventState.getLatestDesktopPx(store));
  }

  else if (ev.code == "KeyX") {
    ev.preventDefault();
    newItemInContext(store, "text", hitInfo, CursorEventState.getLatestDesktopPx(store));
  }

  else if (ev.code == "KeyE") {
    ev.preventDefault();
    return;
  }

  else if (ev.code == "KeyF") {
    if ((ev.ctrlKey || ev.metaKey) && !ev.shiftKey) {
      ev.preventDefault();
      store.overlay.findOverlayVisible.set(true);
    }
    return;
  }

  else {
    panic(`Unexpected key code: ${ev.code}`);
  }
}

function focusParentMaybe(store: StoreContextModel): boolean {
  const focusPath = store.history.getFocusPath();
  const focusVe = VesCache.current.readNode(focusPath);
  if (!focusVe) { return false; }

  const parentPath = VeFns.parentPath(focusPath);
  if (!parentPath || parentPath === UMBRELLA_PAGE_UID || parentPath === "") { return false; }

  if (focusVe.flags & VisualElementFlags.EmbeddedInteractiveRoot) {
    store.history.setFocus(parentPath);
    arrangeNow(store, "key-focus-parent-embedded-interactive");
    return true;
  }

  if (focusVe.flags & VisualElementFlags.ListPageRoot) {
    store.history.setFocus(parentPath);
    arrangeNow(store, "key-focus-parent-list-page-root");
    return true;
  }

  if (veFlagIsRoot(focusVe.flags)) { return false; }

  store.history.setFocus(parentPath);
  arrangeNow(store, "key-focus-parent");
  return true;
}

function focusFirstChildMaybe(store: StoreContextModel, focusPath: string, focusVe: VisualElement): boolean {
  const focusItem = focusVe.displayItem;
  // An answer is focused as a whole, as its work item: what's in it is read-only, and not stepped into.
  if (isAnswerOrInAnswer(focusItem)) { return false; }

  if (isPage(focusItem)) {
    const pageItem = asPageItem(focusItem);
    if (pageItem.arrangeAlgorithm == ArrangeAlgorithm.List) {
      const pageVeid = VeFns.actualVeidFromVe(focusVe);
      PageFns.setDefaultListPageSelectedItemMaybe(store, pageVeid);
      if (focusVe.flags & VisualElementFlags.EmbeddedInteractiveRoot) {
        const selectedVe = VesCache.current.readSelected(focusPath);
        if (selectedVe) {
          store.history.setFocus(VeFns.veToPath(selectedVe));
          arrangeNow(store, "key-enter-focus-embedded-list-selected-item");
          return true;
        }
      }
      let selectedVeid = store.perItem.getSelectedListPageItem(pageVeid);
      if (isEmptyVeid(selectedVeid) && pageItem.computed_children.length > 0) {
        selectedVeid = VeFns.veidFromId(pageItem.computed_children[0]);
      }
      if (!isEmptyVeid(selectedVeid)) {
        store.history.setFocus(VeFns.addVeidToPath(selectedVeid, focusPath));
        arrangeNow(store, "key-enter-focus-list-child");
        return true;
      }
      return false;
    }

    if (pageItem.arrangeAlgorithm == ArrangeAlgorithm.SpatialStretch) {
      const topLeftChild = VesCache.current.readIndexedChildren(focusPath)
        .filter(child =>
          !!child.boundsPx &&
          !(child.flags & VisualElementFlags.Attachment) &&
          !(child.flags & VisualElementFlags.Popup) &&
          !(child.flags & VisualElementFlags.LineItem))
        .sort((a, b) => {
          const aDistanceSq = a.boundsPx!.x * a.boundsPx!.x + a.boundsPx!.y * a.boundsPx!.y;
          const bDistanceSq = b.boundsPx!.x * b.boundsPx!.x + b.boundsPx!.y * b.boundsPx!.y;
          if (aDistanceSq !== bDistanceSq) { return aDistanceSq - bDistanceSq; }
          if (a.boundsPx!.y !== b.boundsPx!.y) { return a.boundsPx!.y - b.boundsPx!.y; }
          if (a.boundsPx!.x !== b.boundsPx!.x) { return a.boundsPx!.x - b.boundsPx!.x; }
          return VeFns.veToPath(a).localeCompare(VeFns.veToPath(b));
        })[0];

      if (topLeftChild) {
        store.history.setFocus(VeFns.veToPath(topLeftChild));
        arrangeNow(store, "key-enter-focus-spatial-top-left-child");
        return true;
      }
      return false;
    }

    if (pageItem.computed_children.length > 0) {
      store.history.setFocus(VeFns.addVeidToPath(VeFns.veidFromId(pageItem.computed_children[0]), focusPath));
      arrangeNow(store, "key-enter-focus-page-child");
      return true;
    }
    return false;
  }

  if ((isTable(focusItem) || isComposite(focusItem)) && childrenRenderedInPlace(focusVe)) {
    const containerItem = asContainerItem(focusItem);
    if (containerItem.computed_children.length > 0) {
      store.history.setFocus(VeFns.addVeidToPath(VeFns.veidFromId(containerItem.computed_children[0]), focusPath));
      arrangeNow(store, "key-enter-focus-container-child");
      return true;
    }
  }

  return false;
}

/**
 * Enter on the source of an open table or composite popup (where focus stays while it is open, see pushPopup) moves
 * focus to the popup's first child. So Enter, Enter on a table row pops the item up and then goes into it.
 * The source isn't necessarily drawn: a popup opened from inside another popup replaces it on screen, so this works
 * from the popup spec rather than the focused visual element.
 */
function focusFirstChildOfPopupMaybe(store: StoreContextModel, focusPath: string): boolean {
  const popupSpec = store.history.currentPopupSpec();
  if (!popupSpec || popupSpec.vePath != focusPath) { return false; }
  const popupItem = itemState.get(popupSpec.actualVeid.itemId);
  if (!popupItem || (!isTable(popupItem) && !isComposite(popupItem))) { return false; }

  // The popup is arranged under a synthetic link, so it can't be looked up by veid. Only the top root page arranges
  // one, as its popup relationship.
  const topRootVes = VesCache.render.getChildren(VeFns.veToPath(store.umbrellaVisualElement.get()))()[0];
  if (!topRootVes) { return false; }
  const popupVe = VesCache.current.readPopup(VeFns.veToPath(topRootVes.get()));
  if (!popupVe || popupVe.displayItem.id != popupItem.id) { return false; }
  return focusFirstChildMaybe(store, VeFns.veToPath(popupVe), popupVe);
}

function handleFocusedListPageArrowRightMaybe(store: StoreContextModel): boolean {
  const focusPagePath = store.history.getFocusPath();
  const focusPageVe = VesCache.current.readNode(focusPagePath);
  if (!focusPageVe || !isPage(focusPageVe.displayItem) || !veFlagIsRoot(focusPageVe.flags)) {
    return false;
  }

  const focusPage = asPageItem(focusPageVe.displayItem);
  if (focusPage.arrangeAlgorithm != ArrangeAlgorithm.List) {
    return false;
  }

  const focusPageVeid = VeFns.veidFromVe(focusPageVe);
  const focusPageActualVeid = VeFns.veidFromItems(focusPageVe.displayItem, focusPageVe.actualLinkItemMaybe);
  const selectedVeid = store.perItem.getSelectedListPageItem(focusPageActualVeid);
  const selectedItem = isEmptyVeid(selectedVeid) ? null : itemState.get(selectedVeid.itemId);
  const selectedVeSignal = VesCache.render.getSelected(focusPagePath)();
  const selectedVe = selectedVeSignal?.get() ?? null;
  if (selectedItem && isQueryItem(selectedItem)) {
    if (selectedVe) {
      setQuerySearchFocusedResultIndex(store, selectedItem.id, -1);
      store.overlay.autoFocusSearchInput.set(false);
      store.history.setFocus(VeFns.veToPath(selectedVe));
      arrangeNow(store, "key-list-page-focus-search");
    }
    return true;
  }

  if (selectedVe) {
    store.history.setFocus(VeFns.veToPath(selectedVe));

    if (isPage(selectedVe.displayItem)) {
      const selectedPageActualVeid = VeFns.veidFromItems(selectedVe.displayItem, selectedVe.actualLinkItemMaybe);
      const nextSelectedVeid = store.perItem.getSelectedListPageItem(selectedPageActualVeid);
      if (isEmptyVeid(nextSelectedVeid)) {
        PageFns.setDefaultListPageSelectedItemMaybe(store, selectedPageActualVeid);
      }
    }

    arrangeNow(store, isPage(selectedVe.displayItem)
      ? "key-list-page-focus-selected-page"
      : "key-list-page-focus-selected-item");
    return true;
  }

  if (!isPage(selectedItem)) {
    return true;
  }

  const ttpVePaths = store.topTitledPages.get();
  const ttpVeids = [];
  for (let i = 0; i < ttpVePaths.length; ++i) { ttpVeids.push(VeFns.veidFromPath(ttpVePaths[i])); }
  for (let i = 0; i < ttpVeids.length; ++i) {
    const veid = ttpVeids[i];
    if (veid.itemId == focusPageVeid.itemId &&
      veid.linkIdMaybe == focusPageVeid.linkIdMaybe) {
      const nextIdx = i + 1;
      if (nextIdx < ttpVeids.length) {
        const nextFocusVeid = ttpVeids[nextIdx];
        const nextFocusPath = VeFns.addVeidToPath(nextFocusVeid, focusPagePath);
        store.history.setFocus(nextFocusPath);

        {
          const nextFocusPagePath = store.history.getFocusPath();
          const nextFocusPageVe = VesCache.current.readNode(nextFocusPagePath)!;
          const nextFocusPageActualVeid = VeFns.veidFromItems(nextFocusPageVe.displayItem, nextFocusPageVe.actualLinkItemMaybe);
          const nextSelectedVeid = store.perItem.getSelectedListPageItem(nextFocusPageActualVeid);
          if (isEmptyVeid(nextSelectedVeid)) {
            PageFns.setDefaultListPageSelectedItemMaybe(store, nextFocusPageActualVeid);
          }
        }

        arrangeNow(store, "key-list-page-focus-child-page");
      }
    }
  }

  return true;
}

/**
 * includeContainers: pop up a table or composite even where its children are drawn in place (Space). Enter moves focus
 * into those instead, and only pops up the ones whose children aren't drawn (see childrenRenderedInPlace).
 */
function openPopupForFocusedItemMaybe(store: StoreContextModel, focusVe: VisualElement, includeContainers: boolean): boolean {
  const openUsingPopupHotspot = () => {
    const boundsPx = VeFns.veBoundsRelativeToDesktopPx(store, focusVe);
    const hotspotWidthPx = Math.min(focusVe.blockSizePx?.w ?? focusVe.boundsPx.w, boundsPx.w);
    const hotspotHeightPx = Math.min(focusVe.blockSizePx?.h ?? focusVe.boundsPx.h, boundsPx.h);
    ItemFns.handleOpenPopupClick(focusVe, store, false, {
      x: boundsPx.x + hotspotWidthPx / 2,
      y: boundsPx.y + hotspotHeightPx / 2,
    });
  };

  if (isNote(focusVe.displayItem)) {
    openUsingPopupHotspot();
    return true;
  }
  if (isFile(focusVe.displayItem)) {
    openUsingPopupHotspot();
    return true;
  }
  if (isText(focusVe.displayItem)) {
    openUsingPopupHotspot();
    return true;
  }
  if (isPassword(focusVe.displayItem)) {
    openUsingPopupHotspot();
    return true;
  }
  if (isImage(focusVe.displayItem) && !(focusVe.flags & VisualElementFlags.Popup)) {
    openUsingPopupHotspot();
    return true;
  }
  if ((isTable(focusVe.displayItem) || isComposite(focusVe.displayItem)) &&
    (includeContainers || !childrenRenderedInPlace(focusVe))) {
    openUsingPopupHotspot();
    return true;
  }
  return false;
}

function editFocusedItemMaybe(store: StoreContextModel, focusVe: VisualElement): boolean {
  // Answers are read-only: editing one is offered Detach, then editing what replaces it.
  const answerVe = answerVeMaybe(focusVe);
  if (answerVe != null) {
    offerDetachToEditFocused(store, answerVe, replacementVe => editFocusedItemMaybe(store, replacementVe));
    return true;
  }
  if (isPage(focusVe.displayItem)) {
    PageFns.handleEditTitleClick(focusVe, store);
    return true;
  }
  if (isTable(focusVe.displayItem)) {
    TableFns.handleClick(focusVe, null, store, true);
    return true;
  }
  if (isComposite(focusVe.displayItem)) {
    CompositeFns.handleClick(focusVe, store, true);
    return true;
  }
  if (isNote(focusVe.displayItem)) {
    NoteFns.handleClick(focusVe, store, true, true);
    return true;
  }
  if (isFile(focusVe.displayItem)) {
    FileFns.handleClick(focusVe, store, true, true);
    return true;
  }
  if (isText(focusVe.displayItem)) {
    TextFns.handleClick(focusVe, store, true, true);
    return true;
  }
  if (isPassword(focusVe.displayItem)) {
    PasswordFns.handleClick(focusVe, store, true, true);
    return true;
  }
  if (isImage(focusVe.displayItem)) {
    ImageFns.handleEditClick(focusVe, store);
    return true;
  }
  return false;
}

function getTableHorizontalNavigationTarget(currentPath: string, direction: FindDirection): string | null {
  if (direction != FindDirection.Left && direction != FindDirection.Right) { return null; }

  const currentVe = VesCache.current.readNode(currentPath);
  if (!currentVe || !(currentVe.flags & VisualElementFlags.InsideTable)) { return null; }

  const isAttachment = !!(currentVe.flags & VisualElementFlags.Attachment);
  const currentCol = currentVe.col;
  if (currentCol == null) { return null; }

  if (!isAttachment && currentCol === 0 && direction === FindDirection.Right) {
    const rowAttachmentsVes = VesCache.current.readAttachments(VeFns.veToPath(currentVe));
    for (const attachmentVe of rowAttachmentsVes) {
      if (attachmentVe.col === 1) {
        return VeFns.veToPath(attachmentVe);
      }
    }
    return null;
  }

  if (!isAttachment || !currentVe.parentPath) { return null; }

  const rowVe = VesCache.current.readNode(currentVe.parentPath);
  if (!rowVe) { return null; }

  if (direction === FindDirection.Left) {
    if (currentCol === 1) {
      return VeFns.veToPath(rowVe);
    }

    if (currentCol > 1) {
      const rowAttachmentsVes = VesCache.current.readAttachments(VeFns.veToPath(rowVe));
      for (const attachmentVe of rowAttachmentsVes) {
        if (attachmentVe.col === currentCol - 1) {
          return VeFns.veToPath(attachmentVe);
        }
      }
    }

    return null;
  }

  const rowAttachmentsVes = VesCache.current.readAttachments(VeFns.veToPath(rowVe));
  for (const attachmentVe of rowAttachmentsVes) {
    if (attachmentVe.col === currentCol + 1) {
      return VeFns.veToPath(attachmentVe);
    }
  }

  return null;
}

function handleTableItemFocusHorizontalNavigation(store: StoreContextModel, currentPath: string, direction: FindDirection): boolean {
  const targetPath = getTableHorizontalNavigationTarget(currentPath, direction);
  if (!targetPath) { return false; }

  store.history.setFocus(targetPath);
  arrangeNow(store, "key-table-focus-horizontal-nav");
  return true;
}

type TableRootNavigationSceneReader = {
  readNode: (path: string) => VisualElement | undefined,
  readIndexedChildren: (parentPath: string) => Array<VisualElement>,
};

function sortedTableAttachmentVes(scene: TableRootNavigationSceneReader, rowPath: string): Array<VisualElement> {
  return scene.readIndexedChildren(rowPath)
    .filter(ve => !!(ve.flags & VisualElementFlags.Attachment))
    .sort((a, b) => {
      const aCol = a.col ?? Number.MAX_SAFE_INTEGER;
      const bCol = b.col ?? Number.MAX_SAFE_INTEGER;
      if (aCol != bCol) { return aCol - bCol; }
      if (a.boundsPx.x != b.boundsPx.x) { return a.boundsPx.x - b.boundsPx.x; }
      return VeFns.veToPath(a).localeCompare(VeFns.veToPath(b));
    });
}

function tablePageHorizontalNeighborPathMaybe(
  scene: TableRootNavigationSceneReader,
  currentPath: string,
  direction: FindDirection,
): string | null {
  if (direction != FindDirection.Left && direction != FindDirection.Right) { return null; }

  const currentVe = scene.readNode(currentPath);
  if (!currentVe || !isPage(currentVe.displayItem) || !(currentVe.flags & VisualElementFlags.InsideTable)) {
    return null;
  }

  if (currentVe.flags & VisualElementFlags.Attachment) {
    if (!currentVe.parentPath) { return null; }
    const rowVe = scene.readNode(currentVe.parentPath);
    if (!rowVe) { return null; }
    const attachments = sortedTableAttachmentVes(scene, currentVe.parentPath);
    const currentIdx = attachments.findIndex(ve => VeFns.veToPath(ve) == currentPath);
    if (currentIdx < 0) { return null; }

    const targetIdx = currentIdx + (direction == FindDirection.Left ? -1 : 1);
    if (targetIdx >= 0 && targetIdx < attachments.length) {
      const targetAttachmentVe = attachments[targetIdx];
      return isPage(targetAttachmentVe.displayItem) ? VeFns.veToPath(targetAttachmentVe) : null;
    }

    if (direction == FindDirection.Left && isPage(rowVe.displayItem)) {
      return VeFns.veToPath(rowVe);
    }
    return null;
  }

  if (direction != FindDirection.Right) { return null; }
  if (!currentVe.parentPath) { return null; }
  const tableVe = scene.readNode(currentVe.parentPath);
  if (!tableVe || !isTableView(tableVe)) { return null; }

  const firstAttachmentVe = sortedTableAttachmentVes(scene, currentPath)[0];
  return firstAttachmentVe && isPage(firstAttachmentVe.displayItem)
    ? VeFns.veToPath(firstAttachmentVe)
    : null;
}

const MAX_CONTAINING_PAGE_LEVELS = 8;

/**
 * Whether the page containing `item` is `parent` ("stop"), or further up ("continue"). A page that an item is
 * attached to shows it in its toolbar line when the page is the root, so it contains it, unless the page is a row in
 * a table: there its attachments are in the row's cells, and the table is arranged in the page above. "unknown" if
 * the item that would tell whether the page is in a table isn't loaded.
 */
function containingPageStep(item: Item, parent: Item): "stop" | "continue" | "unknown" {
  if (!isPage(parent)) { return "continue"; }
  if (item.relationshipToParent == RelationshipToParent.Child) { return "stop"; }
  if (parent.relationshipToParent != RelationshipToParent.Child || !parent.parentId || parent.parentId == EMPTY_UID) {
    return "stop";
  }
  const grandparent = itemState.get(parent.parentId);
  if (!grandparent) { return "unknown"; }
  const parentIsTableRow = isTable(grandparent) ||
    (isPage(grandparent) && asPageItem(grandparent).arrangeAlgorithm == ArrangeAlgorithm.Table);
  return parentIsTableRow ? "continue" : "stop";
}

/**
 * The page containing the current root page, and the items from the root page up to it, not including it: e.g.
 * [page, table] for a page in a table, or [page, row, table] for a page attached to a table row. Null if an item on
 * the way isn't loaded, or the root page is at the top of the tree.
 */
function containingPageChainMaybe(currentPageVeid: Veid): { chain: Array<Item>, pageVeid: Veid } | null {
  let item = itemState.get(currentPageVeid.linkIdMaybe ?? currentPageVeid.itemId);
  if (!item) { return null; }
  const chain: Array<Item> = [item];
  for (let i = 0; i < MAX_CONTAINING_PAGE_LEVELS; ++i) {
    const parentId = item.parentId;
    if (!parentId || parentId == EMPTY_UID) { return null; }
    const parent = itemState.get(parentId);
    if (!parent) { return null; }
    const step = containingPageStep(item, parent);
    if (step == "unknown") { return null; }
    if (step == "stop") { return { chain, pageVeid: { itemId: parent.id, linkIdMaybe: null } }; }
    chain.push(parent);
    item = parent;
  }
  return null;
}

/**
 * Whether the containing page, and each container between it and the current root page, is loaded with its children.
 * Attachments are loaded with the item they are attached to.
 */
function containingPageIsLoaded(currentPageVeid: Veid): boolean {
  const containing = containingPageChainMaybe(currentPageVeid);
  if (!containing) { return false; }
  const parents = [...containing.chain.slice(1), itemState.get(containing.pageVeid.itemId)!];
  return containing.chain.every((item, i) =>
    item.relationshipToParent != RelationshipToParent.Child ||
    !isContainer(parents[i]) || asContainerItem(parents[i]).childrenLoaded);
}

/**
 * Loads what containingPageIsLoaded requires. A page opened by URL is loaded with its children only, so its parent,
 * and its siblings, are not.
 */
async function loadContainingPage(store: StoreContextModel, currentPageVeid: Veid): Promise<void> {
  let item = itemState.get(currentPageVeid.linkIdMaybe ?? currentPageVeid.itemId);
  for (let i = 0; item && i < MAX_CONTAINING_PAGE_LEVELS; ++i) {
    const parentId = item.parentId;
    if (!parentId || parentId == EMPTY_UID) { return; }
    if (await initiateLoadItemMaybe(store, parentId) == InitiateLoadResult.Failed) { return; }
    const parent = itemState.get(parentId);
    if (!parent) { return; }
    if (containingPageStep(item, parent) == "unknown") {
      if (await initiateLoadItemMaybe(store, parent.parentId) == InitiateLoadResult.Failed) { return; }
    }
    if (item.relationshipToParent == RelationshipToParent.Child && isContainer(parent)) {
      await initiateLoadChildItemsMaybe(store, VeFns.veidFromId(parentId));
    }
    if (containingPageStep(item, parent) != "continue") { return; }
    item = parent;
  }
}

/**
 * Arranges the page containing the current root page in the virtual scene, so the root page's siblings can be found.
 * Tables only arrange the rows scrolled into view, so each table on the way (including the page itself, if arranged
 * as a table) is scrolled to include the root page's row. Returns false if anything needed isn't loaded.
 */
function arrangeContainingPageVirtualMaybe(store: StoreContextModel, currentPageVeid: Veid): boolean {
  if (!containingPageIsLoaded(currentPageVeid)) { return false; }
  const { chain, pageVeid } = containingPageChainMaybe(currentPageVeid)!;
  arrangeVirtual(store, pageVeid, "key-arrow-nav-containing-page");
  // Outermost first: an inner table is only in the scene once the outer one includes its row.
  const topDown: Array<Item> = [itemState.get(pageVeid.itemId)!, ...[...chain].reverse()];
  for (let i = 0; i < topDown.length - 1; ++i) {
    const tableVe = VesCache.virtual.findNodes(VeFns.veidFromId(topDown[i].id))[0];
    if (!tableVe || !isTableView(tableVe)) { continue; }
    const rowIdx = TableFns.tableVisibleRows(store, tableVe).findIndex(row => row.item.id == topDown[i + 1].id);
    if (rowIdx < 0) { continue; }
    const tableVeid = VeFns.veidFromVe(tableVe);
    const scrollYPos = TableFns.scrollYPosToIncludeRow(store, tableVe, rowIdx);
    if (scrollYPos != store.perItem.getTableScrollYPos(tableVeid)) {
      store.perItem.setTableScrollYPos(tableVeid, scrollYPos);
      arrangeVirtual(store, pageVeid, "key-arrow-nav-containing-page-include-row");
    }
  }
  return true;
}

/** Whether the current root page is in a table: a table item, or a page arranged as a table. */
function currentPageIsInTable(currentPageVeid: Veid): boolean {
  const containing = containingPageChainMaybe(currentPageVeid);
  if (!containing) { return false; }
  const page = asPageItem(itemState.get(containing.pageVeid.itemId)!);
  return containing.chain.some(item => isTable(item)) || page.arrangeAlgorithm == ArrangeAlgorithm.Table;
}

/**
 * The current root page's path in the previous page in history, arranged in the virtual scene, if the user came down
 * from it. After any other move (Home, Up, Queries, a search result) the previous page is just where they came from,
 * and its focus can be on an unrelated page, whose neighbor an arrow key would then open.
 */
function historyParentFocusPathMaybe(store: StoreContextModel, reason: string): VisualElementPath | null {
  const historyParentVeid = store.history.peekPrevPageVeid();
  const currentPageVeid = store.history.currentPageVeid();
  const parentFocusPath = store.history.getParentPageFocusPath();
  if (!historyParentVeid || !currentPageVeid || !parentFocusPath) { return null; }
  // Item ids only: the page may be reached through a link.
  if (VeFns.veidFromPath(parentFocusPath).itemId != currentPageVeid.itemId) { return null; }
  arrangeVirtual(store, historyParentVeid, reason);
  // The path may not be in the scene, e.g. if it includes a link id from a popup.
  return VesCache.virtual.readNode(parentFocusPath) ? parentFocusPath : null;
}

let containingPageLoadInFlight = false;

/**
 * Loads the page containing the current root page, then handles the arrow key again, unless the user has moved on.
 * Arrow keys pressed meanwhile are dropped.
 */
function loadContainingPageThenRetry(store: StoreContextModel, ev: KeyboardEvent, currentPageVeid: Veid): void {
  if (containingPageLoadInFlight) { return; }
  containingPageLoadInFlight = true;
  const focusPath = store.history.getFocusPathMaybe();
  loadContainingPage(store, currentPageVeid)
    .catch(e => console.error("Could not load the page containing the current page:", e))
    .finally(() => {
      containingPageLoadInFlight = false;
      const pageNow = store.history.currentPageVeid();
      if (pageNow == null || VeFns.compareVeids(pageNow, currentPageVeid) != 0) { return; }
      if (store.history.currentPopupSpec() != null || store.history.getFocusPathMaybe() != focusPath) { return; }
      if (!containingPageIsLoaded(currentPageVeid)) { return; }
      arrowKeyHandler(store, ev);
    });
}

function switchToTableRootNavigationTarget(
  store: StoreContextModel,
  targetPath: string,
  updateParentFocusPath: boolean,
): boolean {
  const targetVe = VesCache.virtual.readNode(targetPath);
  if (!targetVe || !isPage(targetVe.displayItem)) { return false; }
  if (updateParentFocusPath) {
    store.history.changeParentPageFocusPath(targetPath);
  }
  switchToPage(store, VeFns.veidFromPath(targetPath), true, false, true);
  return true;
}

/**
 * Up/down from a page that is an attachment in a table row: the page attachment in the same column of the nearest row
 * above or below that has one. Rows are read from the table's items, not the scene, so rows scrolled out of view are
 * found too, and the table is scrolled to include the target row so it is in the scene on the next press.
 */
function switchToTableRootVerticalNeighborMaybe(
  store: StoreContextModel,
  currentPath: string,
  direction: FindDirection,
  updateParentFocusPath: boolean,
): boolean {
  if (direction != FindDirection.Up && direction != FindDirection.Down) { return false; }

  const currentVe = VesCache.virtual.readNode(currentPath);
  if (!currentVe || !isPage(currentVe.displayItem)) { return false; }
  if (!(currentVe.flags & VisualElementFlags.InsideTable) || !(currentVe.flags & VisualElementFlags.Attachment)) { return false; }
  if (currentVe.row == null || currentVe.col == null || currentVe.col < 1 || !currentVe.parentPath) { return false; }
  const rowVe = VesCache.virtual.readNode(currentVe.parentPath);
  if (!rowVe || !rowVe.parentPath) { return false; }
  const tableVe = VesCache.virtual.readNode(rowVe.parentPath);
  if (!tableVe || !isTableView(tableVe)) { return false; }

  const rows = TableFns.tableVisibleRows(store, tableVe);
  const attachmentColPos = currentVe.col - 1;
  const delta = direction == FindDirection.Up ? -1 : 1;
  for (let rowIdx = currentVe.row + delta; rowIdx >= 0 && rowIdx < rows.length; rowIdx += delta) {
    const childItem = rows[rowIdx].item;
    if (!childItem || !isAttachmentsItem(childItem)) { continue; }
    const attachments = asAttachmentsItem(childItem).computed_attachments;
    if (attachmentColPos >= attachments.length) { continue; }
    const attachmentItem = itemState.get(attachments[attachmentColPos]);
    if (!attachmentItem) { continue; }
    const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, attachmentItem);
    // Only a page can become the root, so skip past other attachments rather than stopping at them.
    if (!isPage(displayItem)) { continue; }

    const targetVeid = VeFns.veidFromItems(displayItem, linkItemMaybe);
    store.perItem.setTableScrollYPos(VeFns.veidFromVe(tableVe), TableFns.scrollYPosToIncludeRow(store, tableVe, rowIdx));
    if (updateParentFocusPath) {
      store.history.changeParentPageFocusPath(VeFns.addVeidToPath(targetVeid, rows[rowIdx].path));
    }
    switchToPage(store, targetVeid, true, false, true);
    return true;
  }

  return false;
}

/**
 * Navigate from the current root page, when it is in a table, to a neighbor in that table. The current page is located
 * in its parent via the history's parent focus path where possible, else via the item hierarchy. navigate is given the
 * current page's path in the virtual scene of the parent, and whether to update the parent focus path.
 */
function handleTableRootPageNavigationMaybe(
  store: StoreContextModel,
  navigate: (currentPath: string, updateParentFocusPath: boolean) => boolean,
): boolean {
  if (store.history.currentPopupSpec()) { return false; }

  const currentPageVeid = store.history.currentPageVeid();
  if (!currentPageVeid) { return false; }
  const currentPageItem = itemState.get(currentPageVeid.itemId);
  if (!currentPageItem || !isPage(currentPageItem)) { return false; }

  const parentFocusPath = historyParentFocusPathMaybe(store, "key-table-root-nav-parent-history");
  if (parentFocusPath && navigate(parentFocusPath, true)) { return true; }

  // If the containing page isn't loaded, the general arrow key handling loads it and handles the key again.
  if (!currentPageIsInTable(currentPageVeid) || !arrangeContainingPageVirtualMaybe(store, currentPageVeid)) {
    return false;
  }
  const virtualVesList = VesCache.virtual.findNodes(currentPageVeid);
  for (const virtualVe of virtualVesList) {
    if (navigate(VeFns.veToPath(virtualVe), false)) {
      return true;
    }
  }

  return false;
}

function handleTableRootPageHorizontalNavigationMaybe(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (ev.code != "ArrowLeft" && ev.code != "ArrowRight") { return false; }
  const direction = findDirectionFromKeyCode(ev.code);
  return handleTableRootPageNavigationMaybe(store, (currentPath, updateParentFocusPath) => {
    const targetPath = tablePageHorizontalNeighborPathMaybe(VesCache.virtual, currentPath, direction);
    return !!targetPath && switchToTableRootNavigationTarget(store, targetPath, updateParentFocusPath);
  });
}

function handleTableRootPageVerticalNavigationMaybe(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (ev.code != "ArrowUp" && ev.code != "ArrowDown") { return false; }
  const direction = findDirectionFromKeyCode(ev.code);
  return handleTableRootPageNavigationMaybe(store, (currentPath, updateParentFocusPath) =>
    switchToTableRootVerticalNeighborMaybe(store, currentPath, direction, updateParentFocusPath));
}

export async function keyUpHandler(_store: StoreContextModel, _ev: KeyboardEvent): Promise<void> {
}


/**
 * Handler for arrow key down events.
 */
function arrowKeyHandler(store: StoreContextModel, ev: KeyboardEvent): void {
  ev.preventDefault(); // TODO (MEDIUM): allow default in some circumstances where it is appropriate for a table to scroll.

  // When a translucent page has focus, skip list page selection and grid/justified scroll handling.
  // Arrow keys should apply to the parent context (navigating to sibling items) instead.
  const focusPath = store.history.getFocusPath();
  const focusVe = VesCache.current.readNode(focusPath);
  const focusIsEmbeddedInteractivePageRoot =
    !!focusVe &&
    (focusVe.flags & VisualElementFlags.EmbeddedInteractiveRoot) &&
    isPage(focusVe.displayItem);
  const focusIsEmbeddedListPageRoot =
    focusIsEmbeddedInteractivePageRoot &&
    asPageItem(focusVe.displayItem).arrangeAlgorithm == ArrangeAlgorithm.List;
  const focusIsSelectedPageRoot =
    !!focusVe &&
    (focusVe.flags & VisualElementFlags.ListPageRoot) &&
    isPage(focusVe.displayItem);
  const focusIsSelectedListDetail =
    !!focusVe &&
    !!focusVe.parentPath &&
    (() => {
      const parentVe = VesCache.current.readNode(focusVe.parentPath!);
      if (!parentVe || !isPage(parentVe.displayItem) || asPageItem(parentVe.displayItem).arrangeAlgorithm != ArrangeAlgorithm.List) {
        return false;
      }
      const selectedVe = VesCache.current.readSelected(focusVe.parentPath!);
      return !focusIsEmbeddedInteractivePageRoot && selectedVe != null && VeFns.veToPath(selectedVe) == focusPath;
    })();
  const focusedPageIsRoot = !!focusVe && isPage(focusVe.displayItem) && veFlagIsRoot(focusVe.flags);

  if (ev.code == "ArrowRight" && focusIsEmbeddedListPageRoot && focusFirstChildMaybe(store, focusPath, focusVe!)) {
    return;
  }

  if (ev.code == "ArrowLeft" && (focusIsSelectedPageRoot || focusIsSelectedListDetail) && focusParentMaybe(store)) {
    return;
  }

  if (handleTableRowRangeSelectionMaybe(store, ev)) { return; }
  if (focusedPageIsRoot && handleTableRootPageHorizontalNavigationMaybe(store, ev)) { return; }
  if (focusedPageIsRoot && handleArrowKeyCalendarPageMaybe(store, ev)) { return; }
  if (focusedPageIsRoot && handleArrowKeyListPageChangeMaybe(store, ev)) { return; }
  if (focusedPageIsRoot && handleArrowKeyGridOrJustifiedPageScrollMaybe(store, ev)) { return; }
  // After the page's own handling of up/down, so scrolling it takes precedence over leaving it.
  if (focusedPageIsRoot && handleTableRootPageVerticalNavigationMaybe(store, ev)) { return; }

  // Handle arrow keys when an item (including pages) has focus but no popup, or has focus inside the popup (e.g. a
  // row of a popped up table, after Enter on its source). Otherwise they move the popup between the source's siblings.
  // This enables navigation from a focused (non-editable) item
  const focusIsInsidePopup = focusPathInPopupForBackMaybe(store) != null;
  if (!store.history.currentPopupSpec() || focusIsInsidePopup) {
    const focusPath = store.history.getFocusPath();
    const focusVe = VesCache.current.readNode(focusPath);
    if (focusVe) {
      // Navigate to closest item from current focus
      const direction = findDirectionFromKeyCode(ev.code);
      if (handleVirtualizedTableVerticalNavigationMaybe(store, focusPath, focusVe, direction)) { return; }
      if (handleTableItemFocusHorizontalNavigation(store, focusPath, direction)) { return; }
      const closest = findClosest(VesCache.current, focusPath, direction, true);
      if (closest != null) {
        // Just set focus to the new item - don't pop up pages
        scrollItemIntoViewForKeyNavigation(store, closest);
        store.history.setFocus(closest);
        arrangeNow(store, "key-arrow-focus-closest");
        return;
      }
      // If no visible sibling found and focus is on a page, try navigating in parent container.
      // Not inside a popup: there the edge of the popup's contents is just the edge.
      if (isPage(focusVe.displayItem) && !focusIsInsidePopup) {
        const currentPageVeid = store.history.currentPageVeid();
        if (!currentPageVeid) return;

        // Strategy 1: the previous page in history, if the user came down from it. It records where in it the
        // current page is, which matters if the page is in it more than once.
        const parentFocusPath = historyParentFocusPathMaybe(store, "key-arrow-nav-parent-history");
        if (parentFocusPath) {
          const closestInParent = findClosest(VesCache.virtual, parentFocusPath, direction, false);
          if (closestInParent) {
            const closestVe = VesCache.virtual.readNode(closestInParent);
            if (closestVe && isPage(closestVe.displayItem)) {
              store.history.changeParentPageFocusPath(closestInParent);
              switchToPage(store, VeFns.veidFromPath(closestInParent), true, false, true);
              return;
            }
          }
        }

        // Strategy 2: the page containing it in the item hierarchy, loading it first if need be.
        if (!arrangeContainingPageVirtualMaybe(store, currentPageVeid)) {
          loadContainingPageThenRetry(store, ev, currentPageVeid);
          return;
        }
        const virtualVe = VesCache.virtual.findNodes(currentPageVeid)[0];
        if (virtualVe) {
          const closestInParent = findClosest(VesCache.virtual, VeFns.veToPath(virtualVe), direction, false);
          if (closestInParent) {
            const closestVe = VesCache.virtual.readNode(closestInParent);
            if (closestVe && isPage(closestVe.displayItem)) {
              switchToPage(store, VeFns.veidFromPath(closestInParent), true, false, true);
              return;
            }
          }
        }
      }
    }
    return;
  }

  const currentPopupSpec = store.history.currentPopupSpec()!;
  const path = currentPopupSpec.vePath;
  if (path == null) { return; }
  const direction = findDirectionFromKeyCode(ev.code);
  if (handleTableAttachmentPopupNavigation(store, path, direction)) { return; }
  if (handleTableItemPopupHorizontalNavigation(store, path, direction)) { return; }
  const closest = findClosest(VesCache.current, path, direction, true)!;
  if (closest != null) {
    const closestVeid = VeFns.veidFromPath(closest);
    const closestItem = itemState.get(closestVeid.itemId);
    if (!closestItem) { return; }
    // Before the attachment popup anchor is calculated from the item's position on screen below.
    scrollItemIntoViewForKeyNavigation(store, closest);

    // Check if destination item is a page/image (should become popup)
    const isPageOrImage = isPage(closestItem) || isImage(closestItem);
    // Check if destination item is actually an attachment (should become popup)
    const isActualAttachment = closestItem.relationshipToParent === RelationshipToParent.Attachment;

    if (isPageOrImage || isActualAttachment) {
      // Page/image or attachment items: use popup mechanism
      let sourceTopLeftGr: { x: number, y: number } | undefined = undefined;
      // Only calculate sourceTopLeftGr for non-page/non-image attachments
      // Pages and images have their own popup positioning (popupPositionGr) and should not use attachment positioning
      if (isActualAttachment && !isPageOrImage) {
        // Anchor popup placement to the item's top-left, not the exact click/hotspot position.
        const ve = VesCache.current.readNode(closest);
        if (ve) {
          const veBoundsPx = VeFns.veBoundsRelativeToDesktopPx(store, ve);
          const itemTopLeftPx = {
            x: veBoundsPx.x,
            y: veBoundsPx.y,
          };

          sourceTopLeftGr = VeFns.desktopPxToPopupTopLeftAnchorGr(store, itemTopLeftPx) ?? undefined;

          if (!sourceTopLeftGr) {
            // Fallback to the nearest page ancestor if the current-page VE is temporarily unavailable.
            const parentPath = VeFns.parentPath(closest);
            if (parentPath) {
              let pageVe = VesCache.current.readNode(parentPath);
              while (pageVe && !isPage(pageVe.displayItem)) {
                if (!pageVe.parentPath) { break; }
                pageVe = VesCache.current.readNode(pageVe.parentPath);
              }
              if (pageVe && isPage(pageVe.displayItem)) {
                sourceTopLeftGr = VeFns.desktopPxToPopupTopLeftAnchorGr(store, itemTopLeftPx, pageVe) ?? undefined;
              }
            }
          }
        }
      }

      // Only set isFromAttachment for non-page/non-image attachments
      // Pages and images should use their own popup positioning logic (popupPositionGr, etc.)
      const treatAsAttachment = isActualAttachment && !isPageOrImage;

      store.history.replacePopup({
        vePath: closest,
        actualVeid: closestVeid,
        isFromAttachment: treatAsAttachment ? true : undefined,
        sourceTopLeftGr,
      });
      arrangeNow(store, "key-arrow-replace-popup");
    } else {
      // Non-attachment child items: just set focus, pop the popup
      store.history.popPopup();
      store.history.setFocus(closest);
      arrangeNow(store, "key-arrow-close-popup-focus-item");
    }
  } else {
    // for grid and justified pages, use ordering to wrap around to next or prev line.
    if (direction == FindDirection.Left || direction == FindDirection.Right) {
      const parentPath = VeFns.parentPath(path);
      const parentVe = parentPath ? VesCache.current.readNode(parentPath) : null;
      if (!parentVe) { return; }
      const parentItem = parentVe.displayItem;
      if (isPage(parentItem)) {
        const arrangeAlgorithm = asPageItem(parentItem).arrangeAlgorithm;
        if (arrangeAlgorithm == ArrangeAlgorithm.Grid || arrangeAlgorithm == ArrangeAlgorithm.Justified) {
          const itemVeid = VeFns.veidFromPath(path);
          const childId = itemVeid.linkIdMaybe ? itemVeid.linkIdMaybe : itemVeid.itemId;
          const pageChildren = asContainerItem(parentItem).computed_children;
          let idx = pageChildren.indexOf(childId);
          if (direction == FindDirection.Left) {
            if (idx <= 0) { return; }
            idx = idx - 1;
          }
          if (direction == FindDirection.Right) {
            if (idx >= pageChildren.length - 1) { return; }
            idx = idx + 1;
          }
          const newChildId = pageChildren[idx];
          let newChildVeid = VeFns.veidFromId(newChildId);
          const newPath = VeFns.addVeidToPath(newChildVeid, parentPath);
          scrollItemIntoViewForKeyNavigation(store, newPath);
          store.history.replacePopup({
            vePath: newPath,
            actualVeid: newChildVeid,
          });
          arrangeNow(store, "key-arrow-replace-grid-popup");
        }
      }
    }
  }
}

/**
 * Shift + up/down from a table row (of a table or table page) with the focus ring: select a range of rows, moving
 * focus with it. A row has the focus ring when focused, and also when open in a popup, which this closes.
 */
function handleTableRowRangeSelectionMaybe(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (!ev.shiftKey || (ev.code != "ArrowUp" && ev.code != "ArrowDown")) { return false; }
  const popupSpec = store.history.currentPopupSpec();
  const focusPath = popupSpec != null ? popupSpec.vePath : store.history.getFocusPath();
  if (focusPath == null) { return false; }
  const focusVe = VesCache.current.readNode(focusPath);
  if (!focusVe) { return false; }
  if (!(focusVe.flags & VisualElementFlags.InsideTable)) { return false; }
  if (focusVe.flags & VisualElementFlags.Attachment) { return false; }
  if (focusVe.row == null || focusVe.parentPath == null) { return false; }
  const tableVe = VesCache.current.readNode(focusVe.parentPath);
  if (!tableVe || !isTableView(tableVe)) { return false; }

  if (popupSpec != null) {
    store.history.popPopup();
    store.history.setFocus(focusPath);
  }

  const rows = TableFns.tableVisibleRows(store, tableVe);
  const cursorRow = extendRowRangeSelection(
    store,
    rows.map(row => ({ veid: VeFns.veidFromPath(row.path), parentId: row.item.parentId })),
    VeFns.veidFromPath(focusPath),
    ev.code == "ArrowUp" ? -1 : 1);
  if (cursorRow != null) {
    const targetRow = rows.findIndex(row => VeFns.compareVeids(VeFns.veidFromPath(row.path), cursorRow.veid) == 0);
    const tableVeid = VeFns.veidFromVe(tableVe);
    const nextScrollYPos = TableFns.scrollYPosToIncludeRow(store, tableVe, targetRow);
    if (nextScrollYPos !== store.perItem.getTableScrollYPos(tableVeid)) {
      store.perItem.setTableScrollYPos(tableVeid, nextScrollYPos);
      arrangeNow(store, "key-table-extend-row-selection-scroll");
    }
    store.history.setFocus(rows[targetRow].path);
  }
  // At either end, this does nothing, rather than navigating out of the table as up/down does.
  arrangeNow(store, "key-table-extend-row-selection");
  return true;
}

function handleVirtualizedTableVerticalNavigationMaybe(
  store: StoreContextModel,
  focusPath: string,
  focusVe: VisualElement,
  direction: FindDirection
): boolean {
  if (direction != FindDirection.Up && direction != FindDirection.Down) { return false; }
  if (!(focusVe.flags & VisualElementFlags.InsideTable)) { return false; }
  if (focusVe.row == null) { return false; }
  clearRowRangeSelectionMaybe(store);

  const isAttachment = !!(focusVe.flags & VisualElementFlags.Attachment);
  const rowPath = isAttachment ? focusVe.parentPath : focusPath;
  if (!rowPath) { return false; }

  const rowVe = isAttachment ? VesCache.current.readNode(rowPath) : focusVe;
  if (!rowVe) { return false; }

  const tablePath = rowVe.parentPath;
  if (!tablePath) { return false; }

  const tableVe = VesCache.current.readNode(tablePath);
  if (!tableVe || !isTableView(tableVe) || !(tableVe.tableRowBlockSizePx ?? tableVe.blockSizePx)) { return false; }

  const tableVeid = VeFns.veidFromVe(tableVe);
  const rows = TableFns.tableVisibleRows(store, tableVe);
  const delta = direction == FindDirection.Up ? -1 : 1;

  let targetPath: string | null = null;
  let targetRow = focusVe.row;

  if (!isAttachment) {
    targetRow = focusVe.row + delta;
    if (targetRow < 0 || targetRow >= rows.length) { return false; }

    targetPath = rows[targetRow].path;
  } else {
    if (focusVe.col == null || focusVe.col < 1) { return false; }
    const attachmentColPos = focusVe.col - 1;

    for (let rowIdx = focusVe.row + delta; rowIdx >= 0 && rowIdx < rows.length; rowIdx += delta) {
      const childItem = rows[rowIdx].item;
      if (!childItem || !isAttachmentsItem(childItem)) { continue; }

      const attachments = asAttachmentsItem(childItem).computed_attachments;
      if (attachmentColPos >= attachments.length) { continue; }

      const rowTargetPath = rows[rowIdx].path;

      const attachmentItem = itemState.get(attachments[attachmentColPos]);
      if (!attachmentItem) { continue; }

      const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, attachmentItem);
      targetPath = VeFns.addVeidToPath(VeFns.veidFromItems(displayItem, linkItemMaybe), rowTargetPath);
      targetRow = rowIdx;
      break;
    }
  }

  if (!targetPath) { return false; }

  const scrollYPos = store.perItem.getTableScrollYPos(tableVeid);
  const nextScrollYPos = TableFns.scrollYPosToIncludeRow(store, tableVe, targetRow);

  if (nextScrollYPos !== scrollYPos) {
    store.perItem.setTableScrollYPos(tableVeid, nextScrollYPos);
    arrangeNow(store, "key-arrow-scroll-table-before-focus");
  }

  store.history.setFocus(targetPath);
  arrangeNow(store, "key-arrow-focus-table-virtual-row");
  return true;
}


function handleArrowKeyCalendarPageMaybe(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (store.history.currentPopupSpec()) { return false; }

  const focusItem = store.history.getFocusItem();
  if (!isPage(focusItem) || asPageItem(focusItem).arrangeAlgorithm != ArrangeAlgorithm.Calendar) {
    return false;
  }

  if (ev.code == "ArrowUp" || ev.code == "ArrowDown") {
    return true;
  }

  const focusPath = store.history.getFocusPath();
  const pageVe = VesCache.render.getNode(focusPath)?.get();
  const pageWidthPx = pageVe?.childAreaBoundsPx?.w ?? store.desktopMainAreaBoundsPx().w;
  const calendarWindow = calculateCalendarWindowForPage(store, focusPath, pageWidthPx, asPageItem(focusItem));

  if (ev.code == "ArrowLeft") {
    store.perVe.setCalendarMonthIndex(focusPath, calendarWindow.startMonthIndex - 1);
    arrangeNow(store, "key-calendar-prev-window");
    return true;
  }

  if (ev.code == "ArrowRight") {
    store.perVe.setCalendarMonthIndex(focusPath, calendarWindow.startMonthIndex + 1);
    arrangeNow(store, "key-calendar-next-window");
    return true;
  }

  return false;
}

function orderedListPageLineChildrenForKeyNavigation(focusPagePath: VisualElementPath): Array<VisualElement> {
  const children = VesCache.current.readStructuralChildren(focusPagePath)
    .filter(ve => (ve.flags & VisualElementFlags.LineItem) && !(ve.flags & VisualElementFlags.Moving));
  const bandOrder: Array<ListPageRowBand> = ["top", "middle", "bottom"];
  const result: Array<VisualElement> = [];
  for (const band of bandOrder) {
    result.push(...children.filter(ve => (ve.listPageRowBand ?? "middle") == band));
  }
  return result;
}

/**
 * Scroll the selected row of the focussed list page into view, after keyboard navigation moved the selection. This
 * reads the arranged rows, so must be called after arranging.
 */
function scrollSelectedListPageRowIntoView(store: StoreContextModel, focusPagePath: VisualElementPath, focusPageVeid: Veid): void {
  const pageVe = VesCache.current.readNode(focusPagePath);
  if (pageVe == null) { return; }
  const selectedVeid = store.perItem.getSelectedListPageItem(focusPageVeid);
  const rowVe = orderedListPageLineChildrenForKeyNavigation(focusPagePath)
    .find(ve => VeFns.compareVeids(VeFns.veidFromVe(ve), selectedVeid) == 0);
  if (rowVe != null) { PageFns.scrollListPageRowIntoView(store, pageVe, rowVe); }
}

function moveListPageSelectionInRenderedOrderMaybe(
  store: StoreContextModel,
  focusPagePath: VisualElementPath,
  focusPageVeid: Veid,
  selectedVeid: Veid,
  direction: FindDirection,
): boolean {
  if (direction != FindDirection.Up && direction != FindDirection.Down) {
    return false;
  }

  const lineChildren = orderedListPageLineChildrenForKeyNavigation(focusPagePath);
  const selectedIdx = lineChildren.findIndex(ve => VeFns.compareVeids(VeFns.veidFromVe(ve), selectedVeid) == 0);
  if (selectedIdx == -1) {
    return false;
  }

  const nextIdx = direction == FindDirection.Up
    ? selectedIdx - 1
    : selectedIdx + 1;
  if (nextIdx < 0 || nextIdx >= lineChildren.length) {
    return false;
  }

  store.perItem.setSelectedListPageItem(focusPageVeid, VeFns.veidFromVe(lineChildren[nextIdx]));
  arrangeNow(store, "key-list-page-move-selection");
  scrollSelectedListPageRowIntoView(store, focusPagePath, focusPageVeid);
  return true;
}


/**
 * If arrow keydown event is relevant for a focussed list page, handle it and return true, else return false.
 */
function handleArrowKeyListPageChangeMaybe(store: StoreContextModel, ev: KeyboardEvent): boolean {
  const focusItem = store.history.getFocusItem();
  const focusPath = store.history.getFocusPath();
  const focusVe = VesCache.current.readNode(focusPath)!;
  const focusIsEmbeddedInteractiveListPage =
    !!(focusVe.flags & VisualElementFlags.EmbeddedInteractiveRoot) &&
    isPage(focusVe.displayItem) &&
    asPageItem(focusVe.displayItem).arrangeAlgorithm == ArrangeAlgorithm.List;

  // If the focus item is a grid or justified page, don't handle up/down arrows here.
  // Let the grid/justified scroll handler process them instead.
  if (isPage(focusItem)) {
    const focusArrangeAlgorithm = asPageItem(focusItem).arrangeAlgorithm;
    if ((focusArrangeAlgorithm == ArrangeAlgorithm.Grid || focusArrangeAlgorithm == ArrangeAlgorithm.Justified) &&
      (ev.code == "ArrowUp" || ev.code == "ArrowDown")) {
      return false;
    }
  }

  // Embedded interactive list pages should navigate like other child items on Left,
  // rather than immediately bubbling focus back to their parent.
  if (ev.code == "ArrowLeft" && focusIsEmbeddedInteractiveListPage) {
    return false;
  }

  let handleListPageChange = isPage(focusItem) && asPageItem(focusItem).arrangeAlgorithm == ArrangeAlgorithm.List;
  const focusVeid = VeFns.veidFromVe(focusVe);
  for (let i = 1; i < store.topTitledPages.get().length; ++i) {
    const ttp = VeFns.veidFromPath(store.topTitledPages.get()[i]);
    if (ttp.itemId == focusVeid.itemId && ttp.linkIdMaybe == focusVeid.linkIdMaybe) {
      handleListPageChange = true;
      break;
    }
  }

  if (!handleListPageChange) { return false; }

  if (ev.code == "ArrowUp" || ev.code == "ArrowDown") {
    const focusPagePath = store.history.getFocusPath();
    const focusPageVe = VesCache.current.readNode(focusPagePath)!;
    const focusPageVeid = VeFns.veidFromItems(focusPageVe.displayItem, focusPageVe.actualLinkItemMaybe);
    const selectedVeid = store.perItem.getSelectedListPageItem(focusPageVeid);
    if (isEmptyVeid(selectedVeid)) {
      PageFns.setDefaultListPageSelectedItemMaybe(store, focusPageVeid);
      arrangeNow(store, "key-list-page-set-default-selection");
      scrollSelectedListPageRowIntoView(store, focusPagePath, focusPageVeid);
      return true;
    }
    if (ev.shiftKey) {
      // At either end, this does nothing, rather than navigating in the parent as up/down does.
      const rows = orderedListPageLineChildrenForKeyNavigation(focusPagePath)
        .map(ve => ({ veid: VeFns.veidFromVe(ve), parentId: VeFns.treeItem(ve).parentId }));
      const cursorRow = extendRowRangeSelection(store, rows, selectedVeid, ev.code == "ArrowUp" ? -1 : 1);
      if (cursorRow != null) {
        store.perItem.setSelectedListPageItem(focusPageVeid, cursorRow.veid);
      }
      arrangeNow(store, "key-list-page-extend-row-selection");
      scrollSelectedListPageRowIntoView(store, focusPagePath, focusPageVeid);
      return true;
    }
    clearRowRangeSelectionMaybe(store);
    const direction = findDirectionFromKeyCode(ev.code);
    if (!moveListPageSelectionInRenderedOrderMaybe(store, focusPagePath, focusPageVeid, selectedVeid, direction)) {
      // At boundary (topmost/bottommost item) - fall through to parent context navigation
      return false;
    }
  } else if (ev.code == "ArrowLeft") {
    const focusPagePath = store.history.getFocusPath();
    const newFocusPagePath = VeFns.parentPath(focusPagePath);
    if (newFocusPagePath == UMBRELLA_PAGE_UID) {
      return true;
    }
    store.history.setFocus(newFocusPagePath);
    arrangeNow(store, "key-list-page-focus-parent");
  } else if (ev.code == "ArrowRight") {
    return handleFocusedListPageArrowRightMaybe(store);
  }

  return true;
}

/**
 * If arrow keydown event is for scrolling a focussed grid or justified page, handle it and return true, else return false.
 * This works both when the grid/justified page is the root page, and when it's nested as a selected item within a list page.
 */
function handleArrowKeyGridOrJustifiedPageScrollMaybe(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (store.history.currentPopupSpec()) { return false; }
  if (ev.code != "ArrowUp" && ev.code != "ArrowDown") { return false; }

  const focusItem = store.history.getFocusItem();
  if (isPage(focusItem)) {
    const arrangeAlgorithm = asPageItem(focusItem).arrangeAlgorithm;
    if (arrangeAlgorithm == ArrangeAlgorithm.Grid || arrangeAlgorithm == ArrangeAlgorithm.Justified) {
      const focusVe = VesCache.current.readNode(store.history.getFocusPath());
      if (focusVe && scrollGridOrJustifiedPageVe(store, focusVe, ev.code)) {
        return true;
      }
    }
  }

  return false;
}

/**
 * Helper function to scroll a grid or justified page given its visual element.
 * Returns true if scrolling was performed, false if already at max scroll or no scrolling needed.
 * When false is returned, arrow keys can fall through to page switching functionality.
 */
function scrollGridOrJustifiedPageVe(store: StoreContextModel, pageVe: VisualElement, keyCode: string): boolean {
  if (!pageVe.childAreaBoundsPx || !pageVe.viewportBoundsPx) { return false; }

  const contentHeight = pageVe.childAreaBoundsPx.h;
  const viewportHeight = pageVe.viewportBoundsPx.h;

  // If content fits within viewport, no scrolling needed - allow fall through to page switching
  if (contentHeight <= viewportHeight) { return false; }

  // Use the correct veid that matches how the rendering code reads scroll.
  // When the page is a selected item in a list page (ListPageRoot flag), the rendering
  // code uses getSelectedListPageItem to get the original item's veid.
  let pageVeid = VeFns.veidFromVe(pageVe);
  if (pageVe.flags & VisualElementFlags.ListPageRoot) {
    const parentVeid = VesCache.current.readNode(pageVe.parentPath!)
      ? VeFns.actualVeidFromPath(pageVe.parentPath!)
      : VeFns.veidFromPath(pageVe.parentPath!);
    pageVeid = store.perItem.getSelectedListPageItem(parentVeid);
  }

  const currentScrollProp = store.perItem.getPageScrollYProp(pageVeid);

  // If already at max scroll in the direction of the key, allow fall through to page switching
  if (keyCode == "ArrowUp" && currentScrollProp <= 0) { return false; }
  if (keyCode == "ArrowDown" && currentScrollProp >= 1) { return false; }

  const scrollableDistance = contentHeight - viewportHeight;
  const scrollStep = (viewportHeight * 0.2) / scrollableDistance;

  const newScrollProp = keyCode == "ArrowUp"
    ? Math.max(0, currentScrollProp - scrollStep)
    : Math.min(1, currentScrollProp + scrollStep);

  store.perItem.setPageScrollYProp(pageVeid, newScrollProp);
  arrangeNow(store, "key-scroll-grid-or-justified-page");

  return true;
}

/**
 * Rebuild popup anchor data so keyboard table-popup navigation matches mouse-open behavior.
 */
function buildTablePopupReplacementSpec(
  store: StoreContextModel,
  targetPath: string
): { vePath: string, actualVeid: { itemId: string, linkIdMaybe: string | null }, isFromAttachment?: boolean, sourceTopLeftGr?: { x: number, y: number } } | null {
  const targetVe = VesCache.current.readNode(targetPath);
  if (!targetVe) { return null; }

  const actualVeid = VeFns.veidFromPath(targetPath);
  const targetItem = targetVe.displayItem;
  if (isPage(targetItem) || isImage(targetItem)) {
    return { vePath: targetPath, actualVeid };
  }

  const isActualAttachment = VeFns.treeItem(targetVe).relationshipToParent === RelationshipToParent.Attachment;
  let sourceTopLeftGr: { x: number, y: number } | undefined = undefined;
  if (isActualAttachment) {
    const boundsPx = VeFns.veBoundsRelativeToDesktopPx(store, targetVe);
    const itemTopLeftPx = { x: boundsPx.x, y: boundsPx.y };
    sourceTopLeftGr = VeFns.desktopPxToPopupTopLeftAnchorGr(store, itemTopLeftPx) ?? undefined;

    if (!sourceTopLeftGr && targetVe.parentPath) {
      // Fallback to the nearest page ancestor if the current-page VE is temporarily unavailable.
      let pageVe = VesCache.current.readNode(targetVe.parentPath);
      while (pageVe && !isPage(pageVe.displayItem)) {
        if (!pageVe.parentPath) { break; }
        pageVe = VesCache.current.readNode(pageVe.parentPath);
      }
      if (pageVe && isPage(pageVe.displayItem)) {
        sourceTopLeftGr = VeFns.desktopPxToPopupTopLeftAnchorGr(store, itemTopLeftPx, pageVe) ?? undefined;
      }
    }
  }

  return {
    vePath: targetPath,
    actualVeid,
    isFromAttachment: isActualAttachment ? true : undefined,
    sourceTopLeftGr,
  };
}

/**
 * Handle up/down navigation between attachments in different table rows.
 */
/**
 * Scroll the page or table showing the item at path as little as shows it, as arrow keys move a popup or the focus to
 * an item that may be scrolled out of view. Moving a popup or the focus does not move items, so this reads the current
 * scene, and is called before the arrange that follows the move so the scroll is arranged with it.
 */
function scrollItemIntoViewForKeyNavigation(store: StoreContextModel, path: VisualElementPath): void {
  let ve = VesCache.current.readNode(path);
  let parentVe = ve?.parentPath ? VesCache.current.readNode(ve.parentPath) : undefined;
  // An attachment is placed relative to the item it is attached to, so show that item.
  if (ve && parentVe && (ve.flags & VisualElementFlags.Attachment)) {
    ve = parentVe;
    parentVe = ve.parentPath ? VesCache.current.readNode(ve.parentPath) : undefined;
  }
  if (!ve || !parentVe) { return; }
  if (isTableView(parentVe)) {
    // Table rows are virtualized, so they are scrolled to by row rather than by bounds.
    if (ve.row == null) { return; }
    store.perItem.setTableScrollYPos(VeFns.veidFromVe(parentVe), TableFns.scrollYPosToIncludeRow(store, parentVe, ve.row));
    return;
  }
  if (!isPage(parentVe.displayItem)) { return; }
  if (ve.listPageRowBand != null) {
    PageFns.scrollListPageRowIntoView(store, parentVe, ve);
    return;
  }
  PageFns.scrollChildIntoView(store, parentVe, ve);
}

function replacePopupOrFocusPlaceholder(store: StoreContextModel, targetPath: string, reason: string): boolean {
  const targetVe = VesCache.current.readNode(targetPath);
  if (!targetVe) { return false; }
  scrollItemIntoViewForKeyNavigation(store, targetPath);

  if (isPlaceholder(targetVe.displayItem)) {
    store.history.popPopup();
    store.history.setFocus(targetPath);
  } else {
    const popupSpec = buildTablePopupReplacementSpec(store, targetPath);
    if (!popupSpec) { return false; }
    store.history.replacePopup(popupSpec);
  }

  arrangeNow(store, reason);
  return true;
}

function handleTableAttachmentPopupNavigation(store: StoreContextModel, currentPath: string, direction: FindDirection): boolean {
  if (direction != FindDirection.Up && direction != FindDirection.Down) { return false; }

  const currentVe = VesCache.current.readNode(currentPath);
  if (!currentVe) { return false; }
  if (!(currentVe.flags & VisualElementFlags.InsideTable) || !(currentVe.flags & VisualElementFlags.Attachment)) {
    return false;
  }

  if (currentVe.col == null || currentVe.row == null || currentVe.parentPath == null) {
    return false;
  }

  const columnIndex = currentVe.col;
  const currentRow = currentVe.row;

  const rowVe = VesCache.current.readNode(currentVe.parentPath);
  if (!rowVe) { return false; }
  if (!rowVe.parentPath) { return false; }

  const tableVe = VesCache.current.readNode(rowVe.parentPath);
  if (!tableVe) { return false; }

  const childRows = VesCache.current.readIndexedChildren(VeFns.veToPath(tableVe));

  let targetPath: string | null = null;
  let targetRow: number | null = null;

  for (const childVe of childRows) {
    const atts = VesCache.current.readAttachments(VeFns.veToPath(childVe));
    if (childVe.row == null || !atts) { continue; }

    const childRow = childVe.row;
    let rowIsCandidate = false;

    if (direction == FindDirection.Up) {
      rowIsCandidate = childRow < currentRow && (targetRow == null || childRow > targetRow);
    } else {
      rowIsCandidate = childRow > currentRow && (targetRow == null || childRow < targetRow);
    }

    if (!rowIsCandidate) { continue; }

    const attachmentsVes = VesCache.current.readAttachments(VeFns.veToPath(childVe));
    for (const attachmentVe of attachmentsVes) {
      if (!(attachmentVe.flags & VisualElementFlags.Attachment)) { continue; }
      if (attachmentVe.col != columnIndex) { continue; }

      targetPath = VeFns.veToPath(attachmentVe);
      targetRow = childRow;
      break;
    }
  }

  if (!targetPath) { return false; }

  return replacePopupOrFocusPlaceholder(store, targetPath, "key-table-attachment-popup-nav");
}

/**
 * Handle left/right navigation between table children and their attachments.
 * - On a table child (col=0), Right navigates to first attachment
 * - On an attachment (col>0), Left navigates to previous column (attachment or table child)
 * - On an attachment (col>0), Right navigates to next attachment if available
 */
function handleTableItemPopupHorizontalNavigation(store: StoreContextModel, currentPath: string, direction: FindDirection): boolean {
  const targetPath = getTableHorizontalNavigationTarget(currentPath, direction);
  if (!targetPath) { return false; }

  return replacePopupOrFocusPlaceholder(store, targetPath, "key-table-popup-horizontal-nav");
}

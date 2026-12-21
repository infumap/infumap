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

import { ROOT_USERNAME } from "../constants";
import { GET_ITEMS_MODE__ITEM_ATTACHMENTS_CHILDREN_AND_THEIR_ATTACHMENTS, requestContainerSyncSoon, server } from "../server";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import { Item, PinnedTo } from "../items/base/item";
import { ArrangeAlgorithm, PageFns, asPageItem, isPage } from "../items/page-item";
import { ensureQueryEntryUnderQueries } from "../items/query-entry";
import { asQueryItem, QueryFns, isQueryItem } from "../items/query-item";
import { queryChatHasContent } from "../items/chat";
import { sourceTextItemForVirtualTextDocumentPage, textDocumentUrl } from "../items/text-document";
import { StoreContextModel } from "../store/StoreProvider";
import { itemState } from "../store/ItemState";
import { assert, panic } from "../util/lang";
import { EMPTY_UID, SEARCH_WORKSPACE_UID, SOLO_ITEM_HOLDER_PAGE_UID, UMBRELLA_PAGE_UID, Uid, isUid } from "../util/uid";
import { arrangeNow, requestArrange } from "./arrange";
import { groupPageIdMaybe, initiateLoadChildItemsMaybe, initiateLoadItemMaybe, InitiateLoadResult, markChildrenLoadAsInitiatedOrComplete } from "./load";
import { isEmptyVeid, isTableView, VeFns, Veid, VisualElementPath } from "./visual-element";
import { RelationshipToParent } from "./relationship-to-parent";
import { VesCache } from "./ves-cache";
import { TableFns } from "../items/table-item";


export function switchToNonPage(store: StoreContextModel, url: string) {
  store.history.beginNavigationRequest();
  store.history.writeBrowserEntry(url, "push", false);
  store.currentUrlPath.set(new URL(url, window.location.href).pathname);
}

function currentUrl(store: StoreContextModel, overrideItemId: Uid | null): string {
  const currentVeid = store.history.currentPageVeid();
  const itemId = overrideItemId ?? currentVeid?.itemId;
  if (!itemId || itemId == EMPTY_UID) {
    return "/";
  }

  const item = itemState.get(itemId);
  if (item && item.origin != null) {
    const encodedOrigin = encodeURIComponent(item.origin);
    return `/remote/${encodedOrigin}/${itemId}`;
  }

  const userMaybe = store.user.getUserMaybe();
  if (!userMaybe) {
    return `/${itemId}`;
  }

  const user = userMaybe;
  if (overrideItemId != null) {
    return `/${overrideItemId}`;
  }

  if (itemId !== user.homePageId) {
    return `/${itemId}`;
  }

  if (user.username === ROOT_USERNAME) {
    return "/";
  }

  return `/${user.username}`;
}

/**
 * How a navigation changes the in-app breadcrumb history. Every move other than Back pushes, so Back returns to where
 * the user was. "replace" is for moves that stand in for the current entry (the current page was converted, or a
 * no-history fallback, see navigateUp). "clear" is for when earlier entries can't be trusted.
 */
export type NavigationHistoryMode = "push" | "replace" | "clear";

export function switchToItem(store: StoreContextModel, itemId: Uid, clearHistory: boolean, updateHistory: boolean = true, replace: boolean = false) {
  const selectedItem = itemState.get(itemId)!;
  assert(!isPage(selectedItem), "cannot call switchToItem on page item");

  itemState.addSoloItemHolderPage(selectedItem!.ownerId);
  asPageItem(itemState.get(SOLO_ITEM_HOLDER_PAGE_UID)!).computed_children = [itemId];
  if (clearHistory) {
    store.history.setHistoryToSinglePage(VeFns.veidFromId(SOLO_ITEM_HOLDER_PAGE_UID), undefined, itemId);
  } else if (replace) {
    store.history.replacePageVeid(VeFns.veidFromId(SOLO_ITEM_HOLDER_PAGE_UID), undefined, itemId);
  } else {
    store.history.pushPageVeid(VeFns.veidFromId(SOLO_ITEM_HOLDER_PAGE_UID), undefined, itemId);
  }
  arrangeNow(store, "switch-to-item");
  requestContainerSyncSoon(store);

  const url = itemId == SEARCH_WORKSPACE_UID ? SEARCH_PATH : currentUrl(store, itemId);
  store.history.writeBrowserEntry(url, updateHistory ? (replace && !clearHistory ? "replace" : "push") : "restore");
  store.currentUrlPath.set(updateHistory ? url : window.location.pathname);
}

// /search can be an account's home page. The first segment here cannot be a username.
export const SEARCH_PATH = "/~/search";

export function navigateToSearch(store: StoreContextModel, restore = false): void {
  const user = store.user.getUserMaybe();
  if (!user) { return; }
  store.history.beginNavigationRequest();
  store.overlay.autoFocusChatInput.set(false);
  if (!itemState.get(SEARCH_WORKSPACE_UID)) {
    // Share the full-window item layout and history, without adding a row to the user's chats.
    const search = QueryFns.create(user.userId, SOLO_ITEM_HOLDER_PAGE_UID, RelationshipToParent.Child, new Uint8Array([128]));
    search.id = SEARCH_WORKSPACE_UID;
    search.title = "Search";
    search.clientOnly = true;
    search.capabilities = { move: false, copy: false, resize: false, editChildren: false };
    itemState.upsertItemFromServerObject(search, null);
  }
  if (restore || store.history.currentRootItemId() != SEARCH_WORKSPACE_UID || store.history.currentPopupSpec()) {
    switchToItem(store, SEARCH_WORKSPACE_UID, restore, !restore);
  }
  store.overlay.autoFocusSearchInput.set(true);
}

function fallbackToItem(store: StoreContextModel, item: Item): boolean {
  if (isPage(item)) {
    switchToPage(store, { itemId: item.id, linkIdMaybe: null }, true, false, false);
  } else {
    switchToItem(store, item.id, false);
  }
  return true;
}

function focusPathForItemChain(pageVeid: Veid, bottomUpItemChain: Array<Veid>): VisualElementPath {
  let focusPath = VeFns.addVeidToPath(pageVeid, UMBRELLA_PAGE_UID);
  for (let i = bottomUpItemChain.length - 1; i >= 0; --i) {
    focusPath = VeFns.addVeidToPath(bottomUpItemChain[i], focusPath);
  }
  return focusPath;
}

async function navigateToContainingPageOfItemWithOptions(
  store: StoreContextModel,
  itemId: Uid,
  options: { focusTarget: boolean, fallbackToItem: boolean },
): Promise<boolean> {
  store.history.beginNavigationRequest();
  let currentItem = itemState.get(itemId);
  if (!currentItem) {
    const loadResult = await initiateLoadItemMaybe(store, itemId);
    if (loadResult == InitiateLoadResult.Failed || !itemState.get(itemId)) {
      return false;
    }
    currentItem = itemState.get(itemId)!;
  }

  const targetItem = currentItem;
  const targetIsRemote = currentItem.origin != null;
  const bottomUpItemChain: Array<Veid> = [VeFns.veidFromId(currentItem.id)];
  const MAX_LEVELS = 8;
  let cnt = 0;
  let parentId = currentItem.parentId;
  let relationshipToParent = currentItem.relationshipToParent;

  while (cnt++ < MAX_LEVELS) {
    if (parentId == EMPTY_UID) {
      if (options.fallbackToItem) {
        return fallbackToItem(store, targetItem);
      }
      if (targetIsRemote) {
        await navigateToLocalRoot(store, "push");
        return true;
      }
      return false;
    }

    const userMaybe = store.user.getUserMaybe();
    if (userMaybe && parentId == userMaybe.dockPageId) {
      if (options.fallbackToItem) {
        return fallbackToItem(store, targetItem);
      }
      if (targetIsRemote) {
        await navigateToLocalRoot(store, "push");
        return true;
      }
      return false;
    }

    let parentItem = itemState.get(parentId);
    if (!parentItem) {
      if (await initiateLoadItemMaybe(store, parentId) == InitiateLoadResult.Failed || !itemState.get(parentId)) {
        return options.fallbackToItem ? fallbackToItem(store, targetItem) : false;
      }
      parentItem = itemState.get(parentId)!;
    }

    if (targetIsRemote && parentItem.origin !== targetItem.origin) {
      if (options.fallbackToItem) {
        return fallbackToItem(store, targetItem);
      }
      await navigateToLocalRoot(store, "push");
      return true;
    }

    if (isPage(parentItem) && relationshipToParent === RelationshipToParent.Child) {
      const page = asPageItem(parentItem);
      const pageVeid = { itemId: parentId, linkIdMaybe: null };
      // Select the item in a list page even without focusing it: otherwise the page opens on its previous selection,
      // e.g. New Chat rather than the chat a search result points to.
      if (page.arrangeAlgorithm == ArrangeAlgorithm.List) {
        const directChildVeid = bottomUpItemChain[bottomUpItemChain.length - 1];
        store.perItem.setSelectedListPageItem(pageVeid, directChildVeid);
      }
      const focusPath = options.focusTarget ? focusPathForItemChain(pageVeid, bottomUpItemChain) : undefined;
      switchToPage(store, pageVeid, true, false, false, focusPath);
      await revealItemInTables(store, pageVeid, bottomUpItemChain);
      await revealItemInPages(store, pageVeid, bottomUpItemChain);
      return true;
    }

    bottomUpItemChain.push(VeFns.veidFromId(parentItem.id));
    parentId = parentItem.parentId;
    relationshipToParent = parentItem.relationshipToParent;
  }

  if (options.fallbackToItem) {
    return fallbackToItem(store, targetItem);
  }
  panic(`navigateToContainingPageOfItem: could not find page after ${MAX_LEVELS} levels.`);
}

/**
 * Scroll each table between a page and an item (the page itself, if it is arranged as a table) so the item's row, or
 * that of the container it is in, is visible. A table may need to load its children first.
 */
async function revealItemInTables(store: StoreContextModel, pageVeid: Veid, bottomUpItemChain: Array<Veid>): Promise<void> {
  const topDownItemChain = [...bottomUpItemChain].reverse();
  let containerPath = VeFns.addVeidToPath(pageVeid, UMBRELLA_PAGE_UID);
  for (let i = 0; i < topDownItemChain.length; ++i) {
    const containerVe = VesCache.current.readNode(containerPath);
    if (containerVe != null && isTableView(containerVe)) {
      await initiateLoadChildItemsMaybe(store, VeFns.veidFromVe(containerVe));
      const currentPageVeid = store.history.currentPageVeid();
      if (currentPageVeid == null || VeFns.compareVeids(currentPageVeid, pageVeid) != 0) { return; }
      const tableVe = VesCache.current.readNode(containerPath);
      if (tableVe == null || !isTableView(tableVe)) { return; }
      const rows = TableFns.tableVisibleRows(store, tableVe);
      let rowIdx = -1;
      for (let j = topDownItemChain.length - 1; j >= i && rowIdx < 0; --j) {
        rowIdx = rows.findIndex(row => row.item.id == topDownItemChain[j].itemId);
      }
      if (rowIdx >= 0) {
        const tableVeid = VeFns.veidFromVe(tableVe);
        const scrollYPos = TableFns.scrollYPosToRevealRow(store, tableVe, rowIdx);
        if (scrollYPos != store.perItem.getTableScrollYPos(tableVeid)) {
          store.perItem.setTableScrollYPos(tableVeid, scrollYPos);
          arrangeNow(store, "navigate-reveal-table-row");
        }
      }
    }
    containerPath = VeFns.addVeidToPath(topDownItemChain[i], containerPath);
  }
}

/**
 * Scroll the page, and each page between it and the item, so the item (or the container it is in, for an item in a
 * composite or an attachment) is visible. Item positions are only final once the page's children are loaded, which
 * they may not be when it is first shown.
 */
async function revealItemInPages(store: StoreContextModel, pageVeid: Veid, bottomUpItemChain: Array<Veid>): Promise<void> {
  await initiateLoadChildItemsMaybe(store, pageVeid);
  const currentPageVeid = store.history.currentPageVeid();
  if (currentPageVeid == null || VeFns.compareVeids(currentPageVeid, pageVeid) != 0) { return; }
  arrangeNow(store, "navigate-reveal-item-loaded");

  let path: VisualElementPath = focusPathForItemChain(pageVeid, bottomUpItemChain);
  let parentPath = VeFns.parentPath(path);
  while (parentPath) {
    const ve = VesCache.current.readNode(path);
    const parentVe = VesCache.current.readNode(parentPath);
    // Tables are scrolled by row, in revealItemInTables.
    if (ve && parentVe && isPage(parentVe.displayItem) && !isTableView(parentVe)) {
      if (ve.listPageRowBand != null) {
        PageFns.scrollListPageRowIntoView(store, parentVe, ve);
      } else {
        PageFns.scrollChildIntoView(store, parentVe, ve);
      }
    }
    path = parentPath;
    parentPath = VeFns.parentPath(path);
  }
  arrangeNow(store, "navigate-reveal-item");
}

export async function navigateToContainingPageOfItem(store: StoreContextModel, itemId: Uid): Promise<boolean> {
  return navigateToContainingPageOfItemWithOptions(store, itemId, { focusTarget: false, fallbackToItem: false });
}

/** Navigates to the page containing the item, with the item focused. */
export async function navigateToContainingPageOfItemAndFocus(store: StoreContextModel, itemId: Uid): Promise<boolean> {
  return navigateToContainingPageOfItemWithOptions(store, itemId, { focusTarget: true, fallbackToItem: false });
}

export function itemIdFromInfumapUrl(url: string): Uid | null {
  const trimmed = url.trim();
  if (trimmed == "") {
    return null;
  }

  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol != "infumap:") {
      return null;
    }
    if (parsed.pathname != "" && parsed.pathname != "/") {
      return null;
    }
    if (parsed.search != "" || parsed.hash != "") {
      return null;
    }

    const itemId = parsed.hostname.toLowerCase();
    return isUid(itemId) ? itemId : null;
  } catch (_e) {
    return null;
  }
}

/** Accept a pasted UID, infumap:// link or item URL on this server. */
export function pastedItemId(text: string): Uid | null {
  const trimmed = text.trim();
  if (isUid(trimmed)) { return trimmed; }
  if (/\s/.test(trimmed)) { return null; }
  const linked = itemIdFromInfumapUrl(trimmed);
  if (linked != null) { return linked; }

  try {
    const url = new URL(trimmed);
    if ((url.protocol != "http:" && url.protocol != "https:") || url.host != window.location.host) { return null; }
    const id = url.pathname.replace(/^\/+|\/+$/g, "");
    return isUid(id) ? id : null;
  } catch {
    return null;
  }
}

export async function navigateToInfumapItemUrl(store: StoreContextModel, url: string): Promise<boolean> {
  const itemId = itemIdFromInfumapUrl(url);
  if (itemId == null) {
    return false;
  }
  if (itemState.get(itemId) == null) {
    store.history.beginNavigationRequest();
    await initiateLoadItemMaybe(store, itemId);
    const groupPageId = groupPageIdMaybe(itemId);
    if (groupPageId != null) {
      switchToPage(store, { itemId: groupPageId, linkIdMaybe: null }, true, false, false);
      highlightGroup(store, groupPageId, itemId);
      return true;
    }
  }
  return navigateToContainingPageOfItemWithOptions(store, itemId, { focusTarget: true, fallbackToItem: true });
}

const GROUP_HIGHLIGHT_MS = 3000;
let groupHighlightTimer: ReturnType<typeof setTimeout> | null = null;

/** Shows a group on its page for a few seconds. A group is not an item, so it is never focused. */
export function highlightGroup(store: StoreContextModel, pageItemId: Uid, groupId: Uid) {
  const inspection = { pageItemId, groupId, ownerId: "navigation" };
  store.overlay.highlightedGroup.set(inspection);
  if (groupHighlightTimer != null) { clearTimeout(groupHighlightTimer); }
  groupHighlightTimer = setTimeout(() => {
    groupHighlightTimer = null;
    if (store.overlay.highlightedGroup.get() === inspection) { store.overlay.highlightedGroup.set(null); }
  }, GROUP_HIGHLIGHT_MS);
}

/** Replaces the browser URL with the current page's, e.g. after opening a group by its id. */
export function replaceUrlWithCurrentPage(store: StoreContextModel) {
  const url = currentUrl(store, null);
  store.history.writeBrowserEntry(url, "replace");
  store.currentUrlPath.set(url);
}

export function switchToPage(store: StoreContextModel, pageVeid: Veid, updateHistory: boolean, clearHistory: boolean, replace: boolean, focusPath?: VisualElementPath) {
  if (isEmptyVeid(pageVeid)) {
    console.warn("switchToPage: ignored empty page veid.", { pageVeid, focusPath });
    return;
  }

  // Virtual text document pages are addressed by their source text item.
  const sourceTextItemMaybe = sourceTextItemForVirtualTextDocumentPage(pageVeid.itemId);
  const sourceItemId = sourceTextItemMaybe?.id ?? pageVeid.itemId;

  if (clearHistory) {
    store.history.setHistoryToSinglePage(pageVeid, focusPath, sourceItemId);
  } else if (replace) {
    store.history.replacePageVeid(pageVeid, focusPath, sourceItemId);
  } else {
    store.history.pushPageVeid(pageVeid, focusPath, sourceItemId);
  }

  arrangeNow(store, "switch-to-page");
  requestContainerSyncSoon(store);

  const url = sourceTextItemMaybe != null ? textDocumentUrl(sourceTextItemMaybe) : currentUrl(store, null);
  store.history.writeBrowserEntry(url, updateHistory ? (replace && !clearHistory ? "replace" : "push") : "restore");
  store.currentUrlPath.set(updateHistory ? url : window.location.pathname);
}

/** A status page has no parent snapshot. Load its title and links together, including on a return visit. */
export async function navigateToSearchStatus(store: StoreContextModel, itemId: Uid): Promise<void> {
  const request = store.history.beginNavigationRequest();
  try {
    const result = await server.fetchItems(itemId, GET_ITEMS_MODE__ITEM_ATTACHMENTS_CHILDREN_AND_THEIR_ATTACHMENTS);
    if (!store.history.isNavigationRequestCurrent(request)) { return; }
    const page = itemState.upsertItemFromServerObject(result.item, null);
    itemState.applyContainerSnapshotFromServerObjects(itemId, result.children, result.attachments, null);
    asPageItem(page).childrenLoaded = true;
    markChildrenLoadAsInitiatedOrComplete(itemId);
  } catch (error) {
    if (!store.history.isNavigationRequestCurrent(request)) { return; }
    console.error("Could not load search status", error);
    store.overlay.toolbarTransientMessage.set({ text: "Could not load search status.", type: TransientMessageType.Error });
    return;
  }
  switchToPage(store, { itemId, linkIdMaybe: null }, true, false, false);
}

export async function ensureQueryItemUnderQueries(store: StoreContextModel, queriesPageId: Uid): Promise<Uid | null> {
  const queriesPageMaybe = itemState.get(queriesPageId);
  if (!queriesPageMaybe || !isPage(queriesPageMaybe)) {
    return null;
  }

  await initiateLoadChildItemsMaybe(store, { itemId: queriesPageId, linkIdMaybe: null });

  try {
    return (await ensureQueryEntryUnderQueries(store, queriesPageId))?.queryItemId ?? null;
  } catch (e) {
    console.error("Failed to ensure New Chat under the Chats page:", e);
    return null;
  }
}

export async function preloadQueries(store: StoreContextModel): Promise<void> {
  const userMaybe = store.user.getUserMaybe();
  if (!userMaybe) { return; }

  const queriesPageId = userMaybe.queriesPageId;
  let queriesPageMaybe = itemState.get(queriesPageId);
  if (!queriesPageMaybe) {
    const loadResult = await initiateLoadItemMaybe(store, queriesPageId);
    if (loadResult == InitiateLoadResult.Failed) {
      return;
    }
    queriesPageMaybe = itemState.get(queriesPageId);
  }

  if (!queriesPageMaybe || !isPage(queriesPageMaybe)) {
    return;
  }

  await initiateLoadChildItemsMaybe(store, { itemId: queriesPageId, linkIdMaybe: null });
}

/**
 * The pinned New Chat already in the loaded Chats page, if it has no chat yet. Normally there is one: the first
 * turn of a chat archives it and pins a new one (see archiveQueryChatAfterFirstTurn).
 */
function loadedBlankQueryEntryId(store: StoreContextModel, queriesPageId: Uid): Uid | null {
  const queriesPageMaybe = itemState.get(queriesPageId);
  if (!queriesPageMaybe || !isPage(queriesPageMaybe) || !asPageItem(queriesPageMaybe).childrenLoaded) { return null; }
  for (const childId of asPageItem(queriesPageMaybe).computed_children) {
    const child = itemState.get(childId);
    if (child != null && isQueryItem(child) && child.pinnedTo == PinnedTo.Top) {
      return queryChatHasContent(store, asQueryItem(child)) ? null : child.id;
    }
  }
  return null;
}

/** Select the pinned entry and focus its composer. */
export async function navigateToQueries(
  store: StoreContextModel, prepareNewQuery?: (id: Uid) => void,
): Promise<void> {
  const userMaybe = store.user.getUserMaybe();
  if (!userMaybe) { return; }
  const navigationRequestId = store.history.beginNavigationRequest();
  store.overlay.autoFocusSearchInput.set(false);
  store.overlay.autoFocusChatInput.set(false);

  const queriesPageId = userMaybe.queriesPageId;

  // Show the loaded New Chat at once and let the server confirm it afterwards. Awaiting ensureQueryEntry first made
  // navigation wait behind every queued mutation plus a transcript read, and repeated requests could land after
  // the user had navigated elsewhere.
  const loadedQueryItemId = loadedBlankQueryEntryId(store, queriesPageId);
  if (loadedQueryItemId != null) {
    prepareNewQuery?.(loadedQueryItemId);
    showQueryEntry(store, queriesPageId, loadedQueryItemId);
    void confirmQueryEntry(store, queriesPageId, loadedQueryItemId, prepareNewQuery);
    return;
  }

  await preloadQueries(store);
  if (!store.history.isNavigationRequestCurrent(navigationRequestId)) { return; }
  const queriesPageMaybe = itemState.get(queriesPageId);

  if (!queriesPageMaybe || !isPage(queriesPageMaybe)) {
    return;
  }

  const queryItemId = await ensureQueryItemUnderQueries(store, queriesPageId);
  if (!store.history.isNavigationRequestCurrent(navigationRequestId)) { return; }
  if (queryItemId != null) { prepareNewQuery?.(queryItemId); }
  showQueryEntry(store, queriesPageId, queryItemId);
}

/** Another tab may have used the shown New Chat. Moves to the server's one only if the user is still on the shown one. */
async function confirmQueryEntry(
  store: StoreContextModel, queriesPageId: Uid, shownQueryItemId: Uid, prepareNewQuery?: (id: Uid) => void,
): Promise<void> {
  const queryItemId = await ensureQueryItemUnderQueries(store, queriesPageId);
  const queriesPageVeid = { itemId: queriesPageId, linkIdMaybe: null };
  const currentPageVeid = store.history.currentPageVeid();
  const selectedVeid = store.perItem.getSelectedListPageItem(queriesPageVeid);
  if (currentPageVeid?.itemId != queriesPageId || currentPageVeid.linkIdMaybe != null ||
    store.history.currentPopupSpec() != null ||
    selectedVeid.itemId != shownQueryItemId || selectedVeid.linkIdMaybe != null) {
    return;
  }
  if (queryItemId != null && queryItemId != shownQueryItemId) {
    prepareNewQuery?.(queryItemId);
    store.perItem.setSelectedListPageItem(queriesPageVeid, { itemId: queryItemId, linkIdMaybe: null });
    store.overlay.autoFocusChatInput.set(true);
  }
  // The reply may also have added chats archived elsewhere. Buffered presses share one arrange.
  requestArrange(store, "navigate-to-queries-confirmed");
}

export function showQueryEntry(store: StoreContextModel, queriesPageId: Uid, queryItemId: Uid | null): void {
  if (queryItemId != null) {
    store.perItem.setSelectedListPageItem({ itemId: queriesPageId, linkIdMaybe: null }, { itemId: queryItemId, linkIdMaybe: null });
  }

  const currentPageVeid = store.history.currentPageVeid();
  if (currentPageVeid?.itemId == queriesPageId && currentPageVeid.linkIdMaybe == null &&
    store.history.currentPopupSpec() == null) {
    // Drop focus on the previous selection before arranging New Chat.
    store.history.setFocus(VeFns.addVeidToPath(currentPageVeid, UMBRELLA_PAGE_UID));
    arrangeNow(store, "navigate-to-queries");
  } else {
    switchToPage(store, { itemId: queriesPageId, linkIdMaybe: null }, true, false, false);
  }

  // Request focus after the new selection is rendered so the old input cannot consume it.
  store.overlay.autoFocusChatInput.set(queryItemId != null);
}


/**
 * Goes back to targetVeid if it is the previous page in the history, synchronously (see
 * HistoryStoreContextModel.returnToPreviousPage). For leaving a page that was converted and can no longer be shown
 * as a page; if this returns false, the caller replaces the current entry instead.
 */
export function returnToPreviousPageMaybe(store: StoreContextModel, targetVeid: Veid): boolean {
  const urlPath = store.history.returnToPreviousPage(targetVeid);
  if (urlPath == null) { return false; }
  arrangeNow(store, "return-to-previous-page");
  requestContainerSyncSoon(store);
  store.currentUrlPath.set(urlPath);
  return true;
}

function switchToPageWithHistoryMode(store: StoreContextModel, pageVeid: Veid, mode: NavigationHistoryMode) {
  switchToPage(store, pageVeid, true, mode == "clear", mode == "replace");
}

export async function navigateToLocalRoot(store: StoreContextModel, mode: NavigationHistoryMode): Promise<void> {
  store.history.beginNavigationRequest();
  const userMaybe = store.user.getUserMaybe();
  if (!userMaybe) {
    switchToNonPage(store, "/");
    return;
  }
  const user = userMaybe;
  const homeVeid = { itemId: user.homePageId, linkIdMaybe: null };
  const currentPageVeid = store.history.currentPageVeid();
  if (mode != "clear" && currentPageVeid != null && VeFns.compareVeids(currentPageVeid, homeVeid) == 0 &&
    store.history.currentPopupSpec() == null) {
    // Already home: navigating again would stack a duplicate entry, and Back would then appear to do nothing.
    store.history.setFocus(VeFns.addVeidToPath(homeVeid, UMBRELLA_PAGE_UID));
    arrangeNow(store, "navigate-to-local-root-already-home");
    return;
  }
  let homePageItem = itemState.get(user.homePageId);
  if (!homePageItem) {
    const loadResult = await initiateLoadItemMaybe(store, user.homePageId);
    if (loadResult == InitiateLoadResult.Failed || !itemState.get(user.homePageId)) {
      if (user.username == ROOT_USERNAME) {
        window.location.href = "/";
      } else {
        window.location.href = `/${user.username}`;
      }
      return;
    }
    homePageItem = itemState.get(user.homePageId);
  }
  if (homePageItem) {
    switchToPageWithHistoryMode(store, homeVeid, mode);
  }
}

// Browser Back and in-app Back both close the top popup before leaving its page.
// Closing traverses to the popup's parent entry; Forward can reopen the popup.
export async function navigateBack(store: StoreContextModel, focusRootPageOnPopupClose: boolean = false): Promise<boolean> {
  store.history.beginNavigationRequest();
  if (store.history.currentPopupSpec() != null) {
    store.history.popPopup(focusRootPageOnPopupClose);
    const currentPageVeid = store.history.currentPageVeid();
    if (currentPageVeid) {
      const pageItem = itemState.get(currentPageVeid.itemId);
      if (pageItem && isPage(pageItem)) {
        const page = asPageItem(pageItem);
        page.pendingPopupPositionGr = null;
        page.pendingPopupWidthGr = null;
        page.pendingCellPopupPositionNorm = null;
        page.pendingCellPopupWidthNorm = null;
        // Focus is already set by popPopup() according to the caller's policy.
      }
    }
    arrangeNow(store, "navigate-back-pop-popup");

    return true;
  }

  if (store.history.peekPrevPageVeid() != null) {
    store.history.back();
    return true;
  }

  const currentPageVeid = store.history.currentPageVeid();
  if (currentPageVeid != null) {
    const currentItem = itemState.get(currentPageVeid.itemId);
    if (currentItem && currentItem.origin != null) {
      // Replace, not push: this only runs with no history, and a pushed entry would send the next Back (right-click)
      // straight back to the remote page.
      await navigateToLocalRoot(store, "replace");
      return true;
    }
  }

  return false;
}


let navigateUpInProgress = false;
/**
 * Goes to the page containing the current one. An explicit Up (the toolbar button) pushes, so Back returns to the
 * child. Right-click is "Back, else Up" and must replace: it only falls back to Up when there is no history, and a
 * pushed entry would make the next right-click go Back down to the child, so repeated right-clicks would oscillate
 * between the two instead of climbing.
 */
export async function navigateUp(store: StoreContextModel, mode: NavigationHistoryMode) {
  const currentPageVeid = store.history.currentPageVeid();
  if (currentPageVeid == null) { return; }

  if (navigateUpInProgress) { return; }
  store.history.beginNavigationRequest();
  navigateUpInProgress = true;

  const userMaybe = store.user.getUserMaybe();
  if (userMaybe && (currentPageVeid.itemId == userMaybe.queriesPageId || store.history.currentRootItemId() == SEARCH_WORKSPACE_UID) &&
      currentPageVeid.linkIdMaybe == null) {
    await navigateToLocalRoot(store, mode);
    navigateUpInProgress = false;
    return;
  }

  const currentPage = asPageItem(itemState.get(currentPageVeid.itemId)!);
  const currentItem = itemState.get(currentPageVeid.itemId)!;
  const isRemote = currentItem.origin != null;

  const MAX_LEVELS = 8;
  let cnt = 0;
  let parentId = currentPage.parentId;

  let relationshipToParent = currentPage.relationshipToParent;

  // single cell pages are used to house non-page items at the top level.
  if (currentPage.arrangeAlgorithm == ArrangeAlgorithm.SingleCell) {
    const itemId = currentPage.computed_children[0];
    const item = itemState.get(itemId)!;
    parentId = item.parentId;
    relationshipToParent = item.relationshipToParent;
  }

  while (cnt++ < MAX_LEVELS) {
    // check if already at top.
    if (parentId == EMPTY_UID) {
      if (isRemote) {
        await navigateToLocalRoot(store, mode);
      }
      navigateUpInProgress = false;
      return;
    }
    if (userMaybe) {
      if (parentId == userMaybe!.dockPageId) {
        if (isRemote) {
          await navigateToLocalRoot(store, mode);
        }
        navigateUpInProgress = false;
        return;
      }
    }

    const parentPageMaybe = itemState.get(parentId);
    if (parentPageMaybe) {
      if (isRemote) {
        if (parentPageMaybe.origin !== currentItem.origin) {
          await navigateToLocalRoot(store, mode);
          navigateUpInProgress = false;
          return;
        }
      }
      if (isPage(parentPageMaybe) && relationshipToParent === RelationshipToParent.Child) {
        switchToPageWithHistoryMode(store, { itemId: parentId, linkIdMaybe: null }, mode);
        navigateUpInProgress = false;
        return;
      } else {
        parentId = parentPageMaybe.parentId;
        relationshipToParent = parentPageMaybe.relationshipToParent;
        continue;
      }
    }

    if (isRemote) {
      await navigateToLocalRoot(store, mode);
      navigateUpInProgress = false;
      return;
    }

    if (await initiateLoadItemMaybe(store, parentId) == InitiateLoadResult.Failed ||
      !itemState.get(parentId)) {
      navigateUpInProgress = false;
      return;
    }
  }

  panic(`navigateUp: could not find page after ${MAX_LEVELS} levels.`);
}

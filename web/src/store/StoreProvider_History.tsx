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

import { createSignal } from "solid-js";
import { VeFns, Veid, VisualElementPath } from "../layout/visual-element";
import { LIST_PAGE_MAIN_ITEM_LINK_ITEM } from "../layout/arrange/page_list";
import { panic } from "../util/lang";
import { EMPTY_ITEM, Item, ItemType } from "../items/base/item";
import { itemState } from "./ItemState";
import { isUid, newUid, POPUP_LINK_UID, SOLO_ITEM_HOLDER_PAGE_UID, UMBRELLA_PAGE_UID, Uid } from "../util/uid";
import { isImage, asImageItem } from "../items/image-item";
import { isPage, asPageItem } from "../items/page-item";


export interface PopupSpec {
  actualVeid: Veid,
  vePath: VisualElementPath | null,
  restoreFocusPath?: VisualElementPath | null,
  // For attachment popups: flag indicating this popup was opened from an attachment
  isFromAttachment?: boolean,
  // For page/image attachment popups: source attachment center in parent page coordinates (Gr units)
  sourcePositionGr?: { x: number, y: number } | null,
  // For non-page attachment-style popups: desired popup top-left in current page coordinates (Gr units)
  sourceTopLeftGr?: { x: number, y: number } | null,
  // For attachment popups: pending position for movement (not persisted, cleared on popup close)
  pendingPositionGr?: { x: number, y: number } | null,
};

interface PageBreadcrumb {
  pageVeid: Veid,
  sourceItemId: Uid,
  focusPath: VisualElementPath | null,
  popupBreadcrumbs: Array<PopupSpec>,
}

interface BrowserEntryState {
  infumapHistory: {
    version: 1,
    entryId: Uid,
    position: number,
  },
}

interface BrowserEntry {
  position: number,
  url: string,
  breadcrumbs: Array<PageBreadcrumb>,
  popupParentEntryId: Uid | null,
}

type BrowserAction =
  { type: "push" | "replace", state: BrowserEntryState, url: string } |
  { type: "traverse", state: BrowserEntryState } |
  { type: "back" };

function browserEntryState(value: unknown): BrowserEntryState | null {
  if (value == null || typeof value !== "object" || !("infumapHistory" in value)) { return null; }
  const entry = value.infumapHistory;
  if (entry == null || typeof entry !== "object" ||
    !("version" in entry) || entry.version !== 1 ||
    !("entryId" in entry) || typeof entry.entryId !== "string" || !isUid(entry.entryId) ||
    !("position" in entry) || typeof entry.position !== "number" ||
    !Number.isSafeInteger(entry.position) || entry.position < 0) {
    return null;
  }
  return value as BrowserEntryState;
}

export type BrowserEntryWrite = "push" | "replace" | "restore";
export type BrowserEntryDirection = "back" | "forward" | "same";


export interface HistoryStoreContextModel {
  beginNavigationRequest: () => number,
  isNavigationRequestCurrent: (requestId: number) => boolean,
  initializeBrowserEntry: () => void,
  activateBrowserEntry: (state: unknown) => BrowserEntryDirection | null,
  finishBrowserTraversal: (state: unknown) => boolean,
  shouldClosePopupOnBrowserBack: (state: unknown) => boolean,
  back: () => void,
  restoreBrowserEntry: () => boolean,
  writeBrowserEntry: (url: string, mode: BrowserEntryWrite, hasPage?: boolean) => void,
  isCurrentBrowserEntryReady: () => boolean,
  setHistoryToSinglePage: (currentPage: Veid, focusPath?: VisualElementPath, sourceItemId?: Uid) => void,
  pushPageVeid: (veid: Veid, focusPath?: VisualElementPath, sourceItemId?: Uid) => void,
  replacePageVeid: (veid: Veid, focusPath?: VisualElementPath, sourceItemId?: Uid) => void,
  /**
   * Synchronously shows the previous browser entry if it is the previous page in the breadcrumb chain and that page
   * is expectedVeid, as Back would. Returns that entry's URL path, or null (nothing changed) if it can't.
   */
  returnToPreviousPage: (expectedVeid: Veid) => string | null,
  currentPageVeid: () => Veid | null,
  /** For a non-page opened as root, this identifies the item inside the single-cell holder. */
  currentRootItemId: () => Uid | null,
  currentPagePath: () => string | null,
  peekPrevPageVeid: () => Veid | null,

  pushPopup: (popupSpec: PopupSpec) => void,
  replacePopup: (popupSpec: PopupSpec) => void,
  popPopup: (focusRootPage?: boolean) => void,
  popAllPopups: () => void,
  currentPopupSpec: () => PopupSpec | null,
  currentPopupSpecVeid: () => Veid | null,
  hasPopupParent: () => boolean,
  /** Sets where focus goes when the current popup closes. */
  setCurrentPopupRestoreFocusPath: (path: VisualElementPath) => void,

  /**
   * Sets the focus path. If suppressFocusRing is set, the focus ring is not drawn while focus remains on this path
   * (focus was given incidentally, e.g. by a mouse click, rather than deliberately).
   */
  setFocus: (focusPath: VisualElementPath, suppressFocusRing?: boolean) => void,
  focusRingIsSuppressed: (path: VisualElementPath) => boolean,
  getFocusItem: () => Item,
  getFocusPath: () => VisualElementPath,
  getFocusPathMaybe: () => VisualElementPath | null,
  getFocusIsCurrentPage: () => boolean,
  getParentPageFocusPath: () => VisualElementPath | null,
  changeParentPageFocusPath: (path: VisualElementPath) => void,

  clear: () => void,

  debugLog: () => void,
}


// Each browser entry saves a copy of the breadcrumb chain, so without a cap memory grows with the square of the number
// of pages visited. Dropping the oldest pages doesn't limit Back: Back restores the previous entry's own copy, which
// was capped when it was written and so still reaches one page further back.
const MAX_BREADCRUMBS = 200;

export function makeHistoryStore(beforeNavigation: () => void): HistoryStoreContextModel {
  const [breadcrumbs, setBreadcrumbs] = createSignal<Array<PageBreadcrumb>>([], { equals: false });
  const [focusRingSuppressedPath, setFocusRingSuppressedPath] = createSignal<VisualElementPath | null>(null);
  const browserEntries = new Map<Uid, BrowserEntry>();
  let activeBrowserEntry: BrowserEntryState | null = null;
  let displayedBrowserEntryId: Uid | null = null;
  const browserActions: Array<BrowserAction> = [];
  let pendingTraversalId: Uid | null = null;
  // Pending document opens use this to ignore results after another navigation starts.
  let navigationRequestId = 0;
  const beginNavigationRequest = (): number => {
    beforeNavigation();
    return ++navigationRequestId;
  };
  const isNavigationRequestCurrent = (requestId: number): boolean => requestId == navigationRequestId;

  const flushBrowserActions = (): void => {
    if (pendingTraversalId != null) { return; }
    while (browserActions.length > 0) {
      const action = browserActions.shift()!;
      if (action.type == "back") {
        window.history.back();
        return;
      }
      if (action.type == "traverse") {
        const actual = browserEntryState(window.history.state);
        if (actual?.infumapHistory.entryId == action.state.infumapHistory.entryId) { continue; }
        if (actual == null) { throw new Error("Cannot traverse history without a valid ID."); }
        pendingTraversalId = action.state.infumapHistory.entryId;
        window.history.go(action.state.infumapHistory.position - actual.infumapHistory.position);
        return;
      }
      if (action.type == "push") {
        window.history.pushState(action.state, "", action.url);
      } else {
        window.history.replaceState(action.state, "", action.url);
      }
    }
  };

  const queueBrowserAction = (action: BrowserAction): void => {
    // A newer interaction supersedes a page Back waiting behind a popup close.
    // Keep Back last so no writes run against a page traversal still in flight.
    for (let i = browserActions.length - 1; i >= 0; --i) {
      if (browserActions[i].type == "back") { browserActions.splice(i, 1); }
    }
    browserActions.push(action);
    flushBrowserActions();
  };

  // Popup close is synchronous for callers that immediately set focus or navigate.
  // Native traversal is asynchronous, so defer subsequent writes until it arrives.
  const finishBrowserTraversal = (state: unknown): boolean => {
    if (pendingTraversalId == null) { return false; }
    const isExpected = browserEntryState(state)?.infumapHistory.entryId == pendingTraversalId;
    pendingTraversalId = null;
    if (!isExpected) {
      // A separate browser action superseded the pending application traversal.
      browserActions.length = 0;
      displayedBrowserEntryId = null;
      return false;
    }
    flushBrowserActions();
    return true;
  };

  const back = (): void => queueBrowserAction({ type: "back" });

  const initializeBrowserEntry = (): void => {
    activeBrowserEntry = browserEntryState(window.history.state);
    if (activeBrowserEntry == null) {
      activeBrowserEntry = { infumapHistory: { version: 1, entryId: newUid(), position: 0 } };
      window.history.replaceState(activeBrowserEntry, "");
    }
  };

  const activateBrowserEntry = (state: unknown): BrowserEntryDirection | null => {
    const previousPosition = activeBrowserEntry?.infumapHistory.position;
    activeBrowserEntry = browserEntryState(state);
    displayedBrowserEntryId = null;
    if (activeBrowserEntry == null) { return null; }
    const position = activeBrowserEntry.infumapHistory.position;
    if (previousPosition == null || position == previousPosition) { return "same"; }
    return position < previousPosition ? "back" : "forward";
  };

  const writeBrowserEntry = (url: string, mode: BrowserEntryWrite, hasPage: boolean = true, popupParentEntryId: Uid | null = null): void => {
    if (mode == "push") {
      const position = activeBrowserEntry?.infumapHistory.position ?? -1;
      // A push after Back abandons the browser's Forward branch.
      for (const [id, entry] of browserEntries) {
        if (entry.position > position) { browserEntries.delete(id); }
      }
      activeBrowserEntry = { infumapHistory: { version: 1, entryId: newUid(), position: position + 1 } };
      queueBrowserAction({ type: "push", state: activeBrowserEntry, url });
    } else {
      if (activeBrowserEntry == null) {
        if (mode == "restore") { throw new Error("Cannot restore a history entry without a valid ID."); }
        initializeBrowserEntry();
      }
      if (mode == "replace") { queueBrowserAction({ type: "replace", state: activeBrowserEntry!, url }); }
    }
    const { entryId, position } = activeBrowserEntry!.infumapHistory;
    // Copy the chain, retaining each visit's mutable focus and popup context.
    // Later pushes/replacements must not change the saved chain's length.
    browserEntries.set(entryId, {
      position,
      url: mode == "restore" ? window.location.href : new URL(url, window.location.href).href,
      breadcrumbs: hasPage ? breadcrumbs().slice() : [],
      popupParentEntryId,
    });
    displayedBrowserEntryId = hasPage ? entryId : null;
  };

  // Synthetic links are never in itemState. Missing the list page main item link made Back into a list page whose
  // selected item had focus (e.g. New Chat after opening Chats) drop the rest of the breadcrumb chain.
  const linkIsAvailable = (linkIdMaybe: Uid | null): boolean =>
    linkIdMaybe == null || linkIdMaybe == POPUP_LINK_UID || linkIdMaybe == LIST_PAGE_MAIN_ITEM_LINK_ITEM ||
    itemState.get(linkIdMaybe) != null;

  const pathItemsAreAvailable = (path: VisualElementPath | null): boolean => {
    while (path && path != UMBRELLA_PAGE_UID) {
      const veid = VeFns.veidFromPath(path);
      if (!itemState.get(veid.itemId) || !linkIsAvailable(veid.linkIdMaybe)) {
        return false;
      }
      path = VeFns.parentPath(path);
    }
    return true;
  };

  const restoreBrowserEntry = (): boolean => {
    const entryId = activeBrowserEntry?.infumapHistory.entryId;
    const entry = entryId == null ? null : browserEntries.get(entryId);
    const current = entry?.breadcrumbs[entry.breadcrumbs.length - 1];
    if (!entry || !current) { return false; }
    const breadcrumbIsAvailable = (breadcrumb: PageBreadcrumb): boolean =>
      !!itemState.get(breadcrumb.sourceItemId) &&
      (breadcrumb.pageVeid.itemId == SOLO_ITEM_HOLDER_PAGE_UID || isPage(itemState.get(breadcrumb.pageVeid.itemId))) &&
      (!breadcrumb.pageVeid.linkIdMaybe || !!itemState.get(breadcrumb.pageVeid.linkIdMaybe));
    if (!breadcrumbIsAvailable(current)) { return false; }
    // Ancestors are used by keyboard navigation (the previous page), so the chain must not include one that was
    // deleted or converted. Drop the chain up to the last such page rather than all of it: a session's chain is long
    // (Home doesn't reset it), and rejecting the whole entry made the URL loader start over with a single page.
    let chainStart = 0;
    for (let i = entry.breadcrumbs.length - 2; i >= 0; --i) {
      if (!breadcrumbIsAvailable(entry.breadcrumbs[i])) { chainStart = i + 1; break; }
    }
    const sourceItem = itemState.get(current.sourceItemId);
    if (!sourceItem) { return false; }
    if (current.pageVeid.itemId == SOLO_ITEM_HOLDER_PAGE_UID) {
      itemState.addSoloItemHolderPage(sourceItem.ownerId);
      asPageItem(itemState.get(SOLO_ITEM_HOLDER_PAGE_UID)!).computed_children = [sourceItem.id];
    }
    if (!isPage(itemState.get(current.pageVeid.itemId)) ||
      (current.pageVeid.linkIdMaybe && !itemState.get(current.pageVeid.linkIdMaybe)) ||
      !pathItemsAreAvailable(current.focusPath) ||
      current.popupBreadcrumbs.some(popup =>
        !itemState.get(popup.actualVeid.itemId) ||
        !linkIsAvailable(popup.actualVeid.linkIdMaybe) ||
        !pathItemsAreAvailable(popup.vePath))) {
      return false;
    }
    setBreadcrumbs(entry.breadcrumbs.slice(chainStart));
    displayedBrowserEntryId = entryId!;
    return true;
  };

  const isCurrentBrowserEntryReady = (): boolean =>
    displayedBrowserEntryId != null && displayedBrowserEntryId == activeBrowserEntry?.infumapHistory.entryId;

  const currentBrowserEntry = (): BrowserEntry | undefined => {
    const id = activeBrowserEntry?.infumapHistory.entryId;
    return id == null ? undefined : browserEntries.get(id);
  };

  const shouldClosePopupOnBrowserBack = (state: unknown): boolean => {
    const destination = browserEntryState(state);
    return destination != null && activeBrowserEntry != null && isCurrentBrowserEntryReady() &&
      destination.infumapHistory.position < activeBrowserEntry.infumapHistory.position &&
      currentPopupSpec() != null && currentBrowserEntry()?.popupParentEntryId != null;
  };

  const popupParentEntryId = (closeAll: boolean): Uid | null => {
    let parentId = currentBrowserEntry()?.popupParentEntryId ?? null;
    if (closeAll) {
      while (parentId != null) {
        const nextParentId = browserEntries.get(parentId)?.popupParentEntryId;
        if (nextParentId == null) { break; }
        parentId = nextParentId;
      }
    }
    return parentId;
  };

  const detachCurrentBreadcrumb = (): PageBreadcrumb => {
    const chain = breadcrumbs().slice();
    const current = chain[chain.length - 1];
    const detached = { ...current, popupBreadcrumbs: current.popupBreadcrumbs.slice() };
    chain[chain.length - 1] = detached;
    setBreadcrumbs(chain);
    return detached;
  };

  const returnFromPopup = (parentId: Uid | null): void => {
    const parent = parentId == null ? null : browserEntries.get(parentId);
    if (parent == null || parentId == null) { return; }
    activeBrowserEntry = { infumapHistory: { version: 1, entryId: parentId, position: parent.position } };
    parent.breadcrumbs = breadcrumbs().slice();
    displayedBrowserEntryId = parentId;
    queueBrowserAction({ type: "traverse", state: activeBrowserEntry });
  };

  const setHistoryToSinglePage = (pageVeid: Veid, focusPath?: VisualElementPath, sourceItemId: Uid = pageVeid.itemId): void => {
    beginNavigationRequest();
    const actualFocusPath = focusPath ?? VeFns.addVeidToPath(pageVeid, UMBRELLA_PAGE_UID);

    setBreadcrumbs([{
      pageVeid,
      sourceItemId,
      popupBreadcrumbs: [],
      focusPath: actualFocusPath
    }]);
  };

  const pushPageVeid = (pageVeid: Veid, focusPath?: VisualElementPath, sourceItemId: Uid = pageVeid.itemId): void => {
    beginNavigationRequest();
    const actualFocusPath = focusPath ?? VeFns.addVeidToPath(pageVeid, UMBRELLA_PAGE_UID);

    breadcrumbs().push({
      pageVeid,
      sourceItemId,
      popupBreadcrumbs: [],
      focusPath: actualFocusPath
    });
    if (breadcrumbs().length > MAX_BREADCRUMBS) {
      breadcrumbs().splice(0, breadcrumbs().length - MAX_BREADCRUMBS);
    }
    setBreadcrumbs(breadcrumbs());
  };

  const replacePageVeid = (pageVeid: Veid, focusPath?: VisualElementPath, sourceItemId: Uid = pageVeid.itemId): void => {
    beginNavigationRequest();
    const replacement = {
      pageVeid,
      sourceItemId,
      focusPath: focusPath ?? VeFns.addVeidToPath(pageVeid, UMBRELLA_PAGE_UID),
      popupBreadcrumbs: [],
    };
    setBreadcrumbs([...breadcrumbs().slice(0, -1), replacement]);
  };

  // Back is asynchronous (the browser traverses, then popstate restores). This is for callers that must leave the
  // current page at once, e.g. because it was converted to a table and can no longer be shown as a page. Like
  // returnFromPopup, it shows the entry now and has the browser catch up. Replacing the current entry with the
  // previous page instead would leave that page in the history twice in a row, and Back would appear to do nothing.
  const returnToPreviousPage = (expectedVeid: Veid): string | null => {
    if (activeBrowserEntry == null || !isCurrentBrowserEntryReady()) { return null; }
    const position = activeBrowserEntry.infumapHistory.position;
    let previousId: Uid | null = null;
    let previous: BrowserEntry | null = null;
    for (const [id, entry] of browserEntries) {
      if (entry.position == position - 1) { previousId = id; previous = entry; break; }
    }
    if (previous == null || previousId == null) { return null; }
    const chain = previous.breadcrumbs;
    // At the cap, the previous page's chain has the same length as this one: the push trimmed the oldest page.
    const expectedLength = breadcrumbs().length == MAX_BREADCRUMBS ? [MAX_BREADCRUMBS - 1, MAX_BREADCRUMBS] : [breadcrumbs().length - 1];
    if (chain.length == 0 || !expectedLength.includes(chain.length) ||
      VeFns.compareVeids(chain[chain.length - 1].pageVeid, expectedVeid) != 0) {
      return null;
    }
    beginNavigationRequest();
    setBreadcrumbs(chain.slice());
    activeBrowserEntry = { infumapHistory: { version: 1, entryId: previousId, position: previous.position } };
    displayedBrowserEntryId = previousId;
    queueBrowserAction({ type: "traverse", state: activeBrowserEntry });
    return new URL(previous.url).pathname;
  };

  const currentPageVeid = (): Veid | null => {
    if (breadcrumbs().length == 0) { return null; }
    return breadcrumbs()[breadcrumbs().length - 1].pageVeid;
  };
  const currentRootItemId = () => breadcrumbs().at(-1)?.sourceItemId ?? null;

  const parentPageBreadcrumb = (): PageBreadcrumb | null => {
    if (breadcrumbs().length < 2) { return null; }
    return breadcrumbs()[breadcrumbs().length - 2];
  };

  const peekPrevPageVeid = (): Veid | null => {
    const parentBc = parentPageBreadcrumb();
    if (parentBc) { return parentBc.pageVeid; }
    return null;
  };

  const getParentPageFocusPath = (): VisualElementPath | null => {
    const parentBc = parentPageBreadcrumb();
    if (parentBc) { return parentBc.focusPath; }
    return null;
  };

  const changeParentPageFocusPath = (path: VisualElementPath) => {
    if (path && (path.startsWith("-") || path.includes("--"))) {
      console.error("MALFORMED PATH DETECTION: changeParentPageFocusPath received malformed path");
      console.error("  path:", path);
      console.error("  Stack trace:");
      console.trace();
      panic(`changeParentPageFocusPath: malformed path received: "${path}"`);
    }

    const parentBc = parentPageBreadcrumb();
    parentBc!.focusPath = path;
    setBreadcrumbs(breadcrumbs());
  };



  const pushPopup = (popupSpec: PopupSpec): void => {
    if (breadcrumbs().length == 0) { panic("pushPopup: no breadcrumbs."); }
    if (!isCurrentBrowserEntryReady()) { return; }

    if (popupSpec.vePath && (popupSpec.vePath.startsWith("-") || popupSpec.vePath.includes("--"))) {
      console.error("MALFORMED PATH DETECTION: pushPopup received malformed vePath");
      console.error("  popupSpec:", popupSpec);
      console.error("  Stack trace:");
      console.trace();
      panic(`pushPopup: malformed vePath received: "${popupSpec.vePath}"`);
    }

    const parentId = activeBrowserEntry!.infumapHistory.entryId;
    const url = currentBrowserEntry()!.url;
    beginNavigationRequest();
    const breadcrumb = detachCurrentBreadcrumb();
    const popupSpecWithRestoreFocusPath: PopupSpec = {
      ...popupSpec,
      restoreFocusPath: popupSpec.restoreFocusPath ?? breadcrumb.focusPath,
    };
    breadcrumb.popupBreadcrumbs.push(popupSpecWithRestoreFocusPath);
    breadcrumb.focusPath = popupSpecWithRestoreFocusPath.vePath;
    setBreadcrumbs(breadcrumbs());
    writeBrowserEntry(url, "push", true, parentId);
  };

  const replacePopup = (popupSpec: PopupSpec): void => {
    if (breadcrumbs().length == 0) { panic("replacePopup: no breadcrumbs."); }
    if (!isCurrentBrowserEntryReady()) { return; }
    if (currentPopupSpec() == null) {
      pushPopup(popupSpec);
      return;
    }

    if (popupSpec.vePath && (popupSpec.vePath.startsWith("-") || popupSpec.vePath.includes("--"))) {
      console.error("MALFORMED PATH DETECTION: replacePopup received malformed vePath");
      console.error("  popupSpec:", popupSpec);
      console.error("  Stack trace:");
      console.trace();
      panic(`replacePopup: malformed vePath received: "${popupSpec.vePath}"`);
    }

    const parentId = popupParentEntryId(true);
    const url = currentBrowserEntry()!.url;
    beginNavigationRequest();
    const breadcrumb = detachCurrentBreadcrumb();
    const popupSpecWithRestoreFocusPath: PopupSpec = {
      ...popupSpec,
      restoreFocusPath:
        popupSpec.restoreFocusPath ??
        breadcrumb.popupBreadcrumbs[breadcrumb.popupBreadcrumbs.length - 1]?.restoreFocusPath ??
        breadcrumb.focusPath,
    };
    breadcrumb.popupBreadcrumbs = [popupSpecWithRestoreFocusPath];
    breadcrumb.focusPath = popupSpecWithRestoreFocusPath.vePath;
    setBreadcrumbs(breadcrumbs());
    writeBrowserEntry(url, "replace", true, parentId);
  };

  const popPopup = (focusRootPage?: boolean): void => {
    if (breadcrumbs().length == 0) { panic("popPopup: no breadcrumbs."); }
    if (currentPopupSpec() == null) { return; }
    beginNavigationRequest();
    const parentId = popupParentEntryId(false);
    const breadcrumb = detachCurrentBreadcrumb();
    const popupSpec = breadcrumb.popupBreadcrumbs.pop();

    // Clear pending popup position fields from the popup item (not persisted changes are discarded)
    const popupItem = itemState.get(popupSpec!.actualVeid.itemId);
    if (popupItem) {
      if (isImage(popupItem)) {
        const imageItem = asImageItem(popupItem);
        imageItem.pendingPopupPositionGr = null;
        imageItem.pendingPopupWidthGr = null;
        imageItem.pendingCellPopupPositionNorm = null;
        imageItem.pendingCellPopupWidthNorm = null;
      } else if (isPage(popupItem)) {
        const pageItem = asPageItem(popupItem);
        pageItem.pendingPopupPositionGr = null;
        pageItem.pendingPopupWidthGr = null;
        pageItem.pendingCellPopupPositionNorm = null;
        pageItem.pendingCellPopupWidthNorm = null;
      }
    }

    if (focusRootPage) {
      breadcrumb.focusPath = VeFns.addVeidToPath(breadcrumb.pageVeid, UMBRELLA_PAGE_UID);
    } else if (breadcrumb.popupBreadcrumbs.length == 0) {
      if (!popupSpec!.restoreFocusPath && !popupSpec!.vePath) {
        console.error("MALFORMED PATH DETECTION: popPopup restoreFocusPath and vePath are null/undefined");
        console.error("  popupSpec:", popupSpec);
        console.error("  Stack trace:");
        console.trace();
        panic("popPopup: restoreFocusPath and vePath are null");
      }

      // Restore the focus that was active before this popup opened.
      breadcrumb.focusPath = popupSpec!.restoreFocusPath ?? popupSpec!.vePath;
    } else {
      const nextVePath = breadcrumb.popupBreadcrumbs[breadcrumb.popupBreadcrumbs.length - 1].vePath;

      if (nextVePath && (nextVePath.startsWith("-") || nextVePath.includes("--"))) {
        console.error("MALFORMED PATH DETECTION: popPopup next popup vePath is malformed");
        console.error("  nextVePath:", nextVePath);
        console.error("  breadcrumb:", breadcrumb);
        console.error("  Stack trace:");
        console.trace();
      }

      breadcrumb.focusPath = nextVePath;
    }
    setBreadcrumbs(breadcrumbs());
    returnFromPopup(parentId);
  };

  const popAllPopups = (): void => {
    if (breadcrumbs().length == 0) { panic("popAllPopups: no breadcrumbs."); }
    if (currentPopupSpec() == null) { return; }
    beginNavigationRequest();
    const parentId = popupParentEntryId(true);
    const breadcrumb = detachCurrentBreadcrumb();

    // Clear pending popup position fields from all popup items
    for (const popupSpec of breadcrumb.popupBreadcrumbs) {
      const popupItem = itemState.get(popupSpec.actualVeid.itemId);
      if (popupItem) {
        if (isImage(popupItem)) {
          const imageItem = asImageItem(popupItem);
          imageItem.pendingPopupPositionGr = null;
          imageItem.pendingPopupWidthGr = null;
          imageItem.pendingCellPopupPositionNorm = null;
          imageItem.pendingCellPopupWidthNorm = null;
        } else if (isPage(popupItem)) {
          const pageItem = asPageItem(popupItem);
          pageItem.pendingPopupPositionGr = null;
          pageItem.pendingPopupWidthGr = null;
          pageItem.pendingCellPopupPositionNorm = null;
          pageItem.pendingCellPopupWidthNorm = null;
        }
      }
    }

    const focusPath = VeFns.addVeidToPath(breadcrumb.pageVeid, UMBRELLA_PAGE_UID);

    breadcrumb.popupBreadcrumbs = [];
    breadcrumb.focusPath = focusPath;
    setBreadcrumbs(breadcrumbs());
    returnFromPopup(parentId);
  };

  const currentPopupSpec = (): PopupSpec | null => {
    if (breadcrumbs().length == 0) { return null; }
    if (breadcrumbs()[breadcrumbs().length - 1].popupBreadcrumbs.length == 0) { return null; }
    const lastBreadcrumbPopups = breadcrumbs()[breadcrumbs().length - 1].popupBreadcrumbs;
    return lastBreadcrumbPopups[lastBreadcrumbPopups.length - 1];
  };

  const currentPopupSpecVeid = (): Veid | null => {
    if (breadcrumbs().length == 0) { return null; }
    if (breadcrumbs()[breadcrumbs().length - 1].popupBreadcrumbs.length == 0) { return null; }
    const lastBreadcrumbPopups = breadcrumbs()[breadcrumbs().length - 1].popupBreadcrumbs;
    const currentSpec = lastBreadcrumbPopups[lastBreadcrumbPopups.length - 1];
    return currentSpec.actualVeid;
  };

  const hasPopupParent = (): boolean => {
    if (breadcrumbs().length == 0) { return false; }
    return breadcrumbs()[breadcrumbs().length - 1].popupBreadcrumbs.length > 1;
  };

  const setCurrentPopupRestoreFocusPath = (path: VisualElementPath): void => {
    const spec = currentPopupSpec();
    if (spec == null) { return; }
    // Only read when the popup closes, so nothing reactive depends on it.
    spec.restoreFocusPath = path;
  };


  const setFocus = (focusPath: VisualElementPath, suppressFocusRing: boolean = false): void => {
    if (breadcrumbs().length < 1) { panic("cannot set focus item when there is no current page."); }

    if (focusPath.startsWith("-") || focusPath === "" || focusPath.includes("--")) {
      console.error("MALFORMED PATH DETECTION: setFocus called with malformed path");
      console.error("  focusPath:", focusPath);
      console.error("  Stack trace:");
      console.trace();
      panic(`setFocus: Attempting to set malformed focus path: "${focusPath}"`);
    }

    VeFns.validatePath(focusPath);

    breadcrumbs()[breadcrumbs().length - 1].focusPath = focusPath;
    setFocusRingSuppressedPath(suppressFocusRing ? focusPath : null);
    setBreadcrumbs(breadcrumbs());
  };

  const focusRingIsSuppressed = (path: VisualElementPath): boolean =>
    focusRingSuppressedPath() == path && getFocusPathMaybe() == path;

  const getFocusItem = (): Item => {
    const breadcrumb = breadcrumbs()[breadcrumbs().length - 1];
    if (!breadcrumb) { return ((EMPTY_ITEM as any) as Item); } // happens on initialization. This is a bit of a hack, it would be better if the logic was tighter.
    if (breadcrumb.focusPath != null) {
      try {
        const veid = VeFns.veidFromPath(breadcrumb.focusPath!);
        const item = itemState.get(veid.itemId);
        if (item) { return item; }
      } catch (e) {
        console.error(e);
        panic(`getFocusItem: error parsing focus path: ${breadcrumb.focusPath}`);
      }
      panic(`getFocusItem: item not found for path: ${breadcrumb.focusPath}`);
    }
    if (currentPopupSpec() != null) {
      if (itemState.get(currentPopupSpec()!.actualVeid.itemId)!.itemType == ItemType.Page) {
        return itemState.get(currentPopupSpec()!.actualVeid.itemId)!;
      }
    }
    return itemState.get(currentPageVeid()!.itemId)!;
  };

  const getFocusPath = (): VisualElementPath => {
    const breadcrumb = breadcrumbs()[breadcrumbs().length - 1];
    if (breadcrumb.focusPath != null) {
      return breadcrumb.focusPath;
    }
    panic("TODO (HIGH): focusPath fallback should never be hit");
  };

  const getFocusPathMaybe = (): VisualElementPath | null => {
    const breadcrumb = breadcrumbs()[breadcrumbs().length - 1];
    if (!breadcrumb) {
      return null;
    }
    return breadcrumb.focusPath;
  };

  const getFocusIsCurrentPage = (): boolean => {
    const breadcrumb = breadcrumbs()[breadcrumbs().length - 1];
    if (!breadcrumb) {
      return true;
    }
    if (breadcrumb.focusPath != null) {
      return currentPagePath() == getFocusPath();
    }
    return true;
  };

  const currentPagePath = (): string | null => {
    if (currentPageVeid() == null) { return null; }
    return VeFns.addVeidToPath(currentPageVeid()!, UMBRELLA_PAGE_UID);
  };

  const clear = (): void => {
    beginNavigationRequest();
    browserEntries.clear();
    displayedBrowserEntryId = null;
    setBreadcrumbs([]);
  };

  const debugLog = (): void => {
    console.log(breadcrumbs());
  }


  return ({
    beginNavigationRequest,
    isNavigationRequestCurrent,
    initializeBrowserEntry,
    activateBrowserEntry,
    finishBrowserTraversal,
    shouldClosePopupOnBrowserBack,
    back,
    restoreBrowserEntry,
    writeBrowserEntry,
    isCurrentBrowserEntryReady,
    setHistoryToSinglePage,
    pushPageVeid,
    returnToPreviousPage,
    replacePageVeid,
    currentPageVeid,
    currentRootItemId,
    currentPagePath,
    peekPrevPageVeid,

    pushPopup,
    replacePopup,
    popPopup,
    popAllPopups,
    currentPopupSpec,
    currentPopupSpecVeid,
    hasPopupParent,
    setCurrentPopupRestoreFocusPath,

    setFocus,
    focusRingIsSuppressed,
    getFocusItem,
    getFocusPath,
    getFocusPathMaybe,
    getFocusIsCurrentPage,
    getParentPageFocusPath,
    changeParentPageFocusPath,

    clear,
    debugLog,
  });
}

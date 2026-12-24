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

import { Component, onCleanup, onMount, Show } from "solid-js";
import {
  clearLocalSyncState,
  GET_ITEMS_MODE__ITEM_ATTACHMENTS_CHILDREN_AND_THEIR_ATTACHMENTS,
  ItemsAndTheirAttachments,
  post,
  remote,
  server,
  startContainerSyncLoop,
  stopContainerSyncLoop,
} from "../server";
import { useStore } from "../store/StoreProvider";
import { ROOT_USERNAME } from "../constants";
import { Desktop } from "./Desktop";
import { ItemType } from "../items/base/item";
import { openChatPanel } from "../items/chat-panel";
import {
  clearLoadState,
  InitiateLoadResult,
  initiateLoadChildItemsMaybe,
  initiateLoadItemMaybe,
  markChildrenLoadAsInitiatedOrComplete,
} from "../layout/load";
import { itemState } from "../store/ItemState";
import { ensureQueryItemUnderQueries, highlightGroup, navigateToLocalRoot, navigateToQueries, navigateToSearch, preloadQueries, SEARCH_PATH, replaceUrlWithCurrentPage, switchToItem, switchToNonPage, switchToPage } from "../layout/navigation";
import { panic } from "../util/lang";
import { VesCache } from "../layout/ves-cache";
import { Toolbar } from "./toolbar/Toolbar";
import { ChatPanel } from "./ChatPanel";
import { ColumnDragPreview } from "./overlay/ColumnDragPreview";
import { FindOverlay } from "./overlay/FindOverlay";
import { UploadOverlay } from "./overlay/UploadOverlay";
import { EmptyTrashOverlay } from "./overlay/EmptyTrashOverlay";
import { DetachOffer } from "./overlay/DetachOffer";
import { RecipeTrashOffer } from "./overlay/RecipeTrashOffer";
import { Toolbar_Popup } from "./toolbar/Toolbar_Popup";
import { mouseUpHandler } from "../input/mouse_up";
import { mouseMoveHandler, clearMouseOverState, mouseMove_handleNoButtonDown, stopDragAutoScroll } from "../input/mouse_move";
import { CursorEventState, MouseAction, MouseActionState } from "../input/state";
import { MOUSE_RIGHT, mouseDownHandler } from "../input/mouse_down";
import { shouldOpenNativeTextContextMenu } from "../input/native_text_context_menu";
import { keyDownHandler, keyUpHandler } from "../input/key";
import { readOnlyDocumentCopyText } from "../input/read_only_document_copy";
import { noteClipboardCopyOrCutHandler } from "../input/note_clipboard";
import { requestArrange } from "../layout/arrange";
import { startImageFetchBlockageWatch } from "../imageFetchWatch";
import { imageFetchesPending } from "../imageManager";
import { scheduleDeferredFeaturesPreload } from "./deferred";
import { MouseEventActionFlags } from "../input/enums";
import { pasteHandler, pasteKeyDownListener } from "../input/paste";
import { commitActiveTextEdit, edit_compositionEndHandler, edit_compositionKeyGuard, edit_compositionStartHandler, edit_structuralBeforeInputGuard, edit_structuralClipboardGuard, edit_structuralDropGuard, edit_structuralKeyDownGuard, textEditSelectionChangeListener } from "../input/edit";
import { commitActiveToolbarTitleEdit } from "../input/toolbar_title";
import { Toolbar_NetworkStatus_Overlay } from "./toolbar/Toolbar_NetworkStatus";
import { isPage } from "../items/page-item";
import { enterPrintMode, exitPrintMode, printCurrentPage } from "../print";
import { isContainer } from "../items/base/container-item";
import { deferredComponent } from "./deferred";
import { AttachmentsPopupFrame } from "./overlay/AttachmentsPopupFrame";
import { isAttachmentsItem } from "../items/base/attachments-item";
import { asTextItem, isText } from "../items/text-item";
import { openTextDocumentProjection } from "../items/text-document";
import { RemoteLoginOverlay } from "./overlay/RemoteLogin";
import { HelpOverlay } from "./overlay/HelpOverlay";
import { clearExternalUploadHover, dataTransferContainsFiles, handleExternalUploadDrop, markPageDrag, updateExternalUploadHover } from "../upload";


/** Resolves false, leaving the user logged in, when unsaved text could not be saved first. */
export let logout: (() => Promise<boolean>) | null = null;

const TWO_FINGER_TAP_MAX_DURATION_MS = 300;
const TWO_FINGER_TAP_MAX_CENTROID_MOVEMENT_PX = 24;
const TWO_FINGER_TAP_MAX_SPREAD_CHANGE_PX = 18;
const COMPATIBILITY_MOUSE_SUPPRESSION_MS = 400;

type ClientPoint = {
  x: number,
  y: number,
};

type TouchCentroidInfo = {
  centroidPx: ClientPoint,
  spreadPx: number,
};

type TwoFingerTapState = {
  startedAtMs: number,
  startCentroidPx: ClientPoint,
  lastCentroidPx: ClientPoint,
  startSpreadPx: number,
  maxCentroidMovementPx: number,
  maxSpreadDeltaPx: number,
  eligible: boolean,
};

async function preloadDockForInitialArrange(store: ReturnType<typeof useStore>): Promise<void> {
  const userMaybe = store.user.getUserMaybe();
  if (!userMaybe) {
    return;
  }

  let dockPageMaybe = itemState.get(userMaybe.dockPageId);
  if (!dockPageMaybe) {
    const loadResult = await initiateLoadItemMaybe(store, userMaybe.dockPageId);
    if (loadResult == InitiateLoadResult.Failed) {
      return;
    }
    dockPageMaybe = itemState.get(userMaybe.dockPageId);
  }

  if (!dockPageMaybe || !isPage(dockPageMaybe)) {
    return;
  }

  await initiateLoadChildItemsMaybe(store, { itemId: userMaybe.dockPageId, linkIdMaybe: null });
}

const AttachmentsPopup = deferredComponent("AttachmentsPopup", status =>
  <AttachmentsPopupFrame>{status}</AttachmentsPopupFrame>);

export const Main: Component = () => {
  const store = useStore();

  let mainDiv: HTMLDivElement | undefined;
  let disposed = false;
  let stopImageFetchBlockageWatch: (() => void) | null = null;
  let cancelDeferredFeaturesPreload: (() => void) | null = null;
  let clearExternalUploadHoverTimeoutId: number | null = null;
  const touchListenerOptions: AddEventListenerOptions = { passive: false };
  const externalFileDragListenerOptions: AddEventListenerOptions = { capture: true, passive: false };

  const loadInitialPage = async (): Promise<void> => {
    const navigationRequestId = store.history.beginNavigationRequest();
    const isCurrent = () => !disposed && store.history.isNavigationRequestCurrent(navigationRequestId);
    if (!store.general.installationState()!.hasRootUser) {
      switchToNonPage(store, '/setup');
      return;
    }

    if (store.currentUrlPath.get() == SEARCH_PATH && store.user.getUserMaybe()) {
      await preloadDockForInitialArrange(store);
      if (isCurrent()) { navigateToSearch(store, true); }
      return;
    }

    let id;
    let origin: string | null = null;
    let parts = store.currentUrlPath.get().split("/");
    if (parts.length == 1) {
      id = "root";
    } else if (parts.length == 2) {
      id = parts[1];
    } else if (parts.length == 3) {
      if (parts[1] == "remote") {
        panic("Main.onMount: remote URL missing item ID.");
      } else {
        id = `${parts[1]}/${parts[2]}`;
      }
    } else if (parts.length >= 4 && parts[1] == "remote") {
      origin = decodeURIComponent(parts[2]);
      id = parts[3];
    } else if (parts.length == 4) {
      panic("Main.onMount: unexpected params.");
    } else {
      panic("Main.onMount: unexpected params.");
    }
    // console.debug(`Main onMount id: '${id}', origin: '${origin}'`);

    try {
      let result: ItemsAndTheirAttachments
      try {
        if (origin != null) {
          result = await remote.fetchItems(origin, id, GET_ITEMS_MODE__ITEM_ATTACHMENTS_CHILDREN_AND_THEIR_ATTACHMENTS);
        } else {
          result = await server.fetchItems(id, GET_ITEMS_MODE__ITEM_ATTACHMENTS_CHILDREN_AND_THEIR_ATTACHMENTS);
        }
      } catch (e: any) {
        if (!isCurrent()) { return; }
        console.error(`Main.onMount fetchItems failed ${id}`, e);
        if (window.location.pathname == "/") {
          location.href = window.location.protocol + "//" + window.location.host + "/login";
        } else {
          location.href = window.location.protocol + "//" + window.location.host + "/login" + "?redirect=" + encodeURIComponent(window.location.pathname);
        }
        return;
      }
      if (!isCurrent()) { return; }

      const itemObject = result.item as any;
      const itemId = itemObject.id;

      try {
        itemState.setItemFromServerObject(itemObject, origin);
      } catch (e: any) {
        console.error(`Main.onMount setItemFromServerObject failed ${id}`, e);
        throw e;
      }

      if (isAttachmentsItem(itemState.get(itemId)!)) {
        try {
          itemState.applyAttachmentItemsSnapshotFromServerObjects(itemId, result.attachments[itemId] ?? [], origin);
        } catch (e: any) {
          console.error(`Main.onMount applyAttachmentItemsSnapshotFromServerObjects (1) failed ${id}`, e);
          throw e;
        }
      }

      const item = itemState.get(itemId)!;
      if (isContainer(item)) {
        markChildrenLoadAsInitiatedOrComplete(itemId);
        try {
          itemState.applyContainerSnapshotFromServerObjects(itemId, result.children, result.attachments, origin);
        } catch (e: any) {
          console.error(`Main.onMount applyContainerSnapshotFromServerObjects failed ${id}`, e);
          throw e;
        }
      }

      const userMaybe = store.user.getUserMaybe();
      if (origin == null && userMaybe && itemId == userMaybe.queriesPageId) {
        const queryItemId = await ensureQueryItemUnderQueries(store, itemId);
        if (!isCurrent()) { return; }
        if (queryItemId != null) {
          store.perItem.setSelectedListPageItem({ itemId, linkIdMaybe: null }, { itemId: queryItemId, linkIdMaybe: null });
          store.overlay.autoFocusChatInput.set(true);
        }
      }

      await preloadDockForInitialArrange(store);
      if (!isCurrent()) { return; }

      try {
        if (isText(item)) {
          await openTextDocumentProjection(store, asTextItem(item), false, true);
        } else if (isPage(item)) {
          switchToPage(store, { itemId, linkIdMaybe: null }, false, true, false);
          if (result.groupId != null) {
            // A group's id opens its page. The page's own URL replaces the group's, which dissolves as members move.
            replaceUrlWithCurrentPage(store);
            highlightGroup(store, itemId, result.groupId);
          }
        } else {
          switchToItem(store, itemId, true, false);
        }
      } catch (e: any) {
        console.error(`Main.onMount switchToPage ${itemId} failed`, e);
        throw e;
      }

    } catch (e: any) {
      if (!isCurrent()) { return; }
      console.error(`An error occurred loading root page, clearing user session: ${e.message}.`, e);
      store.general.clearInstallationState();
      await store.general.retrieveInstallationState();
      if (!isCurrent()) { return; }
      switchToNonPage(store, '/login');
    }
  };

  onMount(async () => {
    // Fetch before the chat composer renders so its setup control has a stable size.
    if (store.user.getUserMaybe() != null) { void store.general.retrieveChatBackends(); }
    // App may have restored a page before switching away from an auth route.
    if (!store.history.isCurrentBrowserEntryReady()) {
      await loadInitialPage();
    }
    if (disposed) { return; }

    // Also warm Chats when App has already restored the initial page.
    void preloadQueries(store);
    startContainerSyncLoop(store);

    mainDiv!.addEventListener('contextmenu', contextMenuListener);
    mainDiv!.addEventListener('touchstart', touchStartListener, touchListenerOptions);
    mainDiv!.addEventListener('touchmove', touchMoveListener, touchListenerOptions);
    mainDiv!.addEventListener('touchend', touchEndListener, touchListenerOptions);
    mainDiv!.addEventListener('touchcancel', touchCancelListener, touchListenerOptions);
    document.addEventListener('keydown', keyDownListener);
    window.addEventListener('keydown', captureKeyDownListener, true);
    for (const event of ['pointerdown', 'mousedown', 'click', 'touchstart', 'dragstart', 'drop']) {
      window.addEventListener(event, historyInteractionGuard, { capture: true, passive: false });
    }
    window.addEventListener('keyup', compositionKeyUpListener, true);
    window.addEventListener('compositionstart', compositionStartListener, true);
    window.addEventListener('compositionend', compositionEndListener, true);
    window.addEventListener('beforeinput', structuralBeforeInputListener, true);
    window.addEventListener('copy', structuralClipboardListener, true);
    window.addEventListener('cut', structuralClipboardListener, true);
    window.addEventListener('paste', structuralClipboardListener, true);
    document.addEventListener('copy', readOnlyDocumentCopyListener);
    document.addEventListener('dragstart', readOnlyDocumentDragStartListener);
    // On document, not #main: with an item focused but nothing being edited, the paste target is <body>, which is
    // above #main, so a listener on #main never sees it.
    document.addEventListener('paste', pasteListener);
    window.addEventListener('drop', structuralDropListener, true);
    document.addEventListener('keyup', keyUpListener);
    window.addEventListener('resize', windowResizeListener);
    watchDevicePixelRatio();
    window.addEventListener('beforeprint', beforePrintListener);
    window.addEventListener('afterprint', afterPrintListener);
    document.addEventListener('selectionchange', selectionChangeListener);
    document.addEventListener('visibilitychange', textEditVisibilityListener);
    window.addEventListener('online', retryTextSaves);
    window.addEventListener('beforeunload', textEditBeforeUnloadListener);
    window.addEventListener('dragstart', pageDragStartListener, true);
    window.addEventListener('dragenter', externalFileDragGuardListener, externalFileDragListenerOptions);
    window.addEventListener('dragover', externalFileDragGuardListener, externalFileDragListenerOptions);
    window.addEventListener('drop', externalFileDragGuardListener, externalFileDragListenerOptions);
    window.addEventListener('drop', externalFileDropFallbackListener);
    window.addEventListener('dragleave', externalFileDragLeaveListener, externalFileDragListenerOptions);
    window.addEventListener('mousemove', calendarRangeWindowMouseMoveListener);
    window.addEventListener('mouseup', calendarRangeWindowMouseUpListener);
    stopImageFetchBlockageWatch = startImageFetchBlockageWatch(store);
    if (store.history.currentPageVeid() != null) {
      cancelDeferredFeaturesPreload = scheduleDeferredFeaturesPreload(() =>
        store.general.inProgressNetworkRequests().length == 0 && !imageFetchesPending());
    }
  });

  onCleanup(() => {
    disposed = true;
    stopContainerSyncLoop();
    stopImageFetchBlockageWatch?.();
    cancelDeferredFeaturesPreload?.();
    cancelExternalFileDragLeaveClear();

    mainDiv!.removeEventListener('contextmenu', contextMenuListener);
    mainDiv!.removeEventListener('touchstart', touchStartListener, touchListenerOptions);
    mainDiv!.removeEventListener('touchmove', touchMoveListener, touchListenerOptions);
    mainDiv!.removeEventListener('touchend', touchEndListener, touchListenerOptions);
    mainDiv!.removeEventListener('touchcancel', touchCancelListener, touchListenerOptions);
    document.removeEventListener('keydown', keyDownListener);
    window.removeEventListener('keydown', captureKeyDownListener, true);
    for (const event of ['pointerdown', 'mousedown', 'click', 'touchstart', 'dragstart', 'drop']) {
      window.removeEventListener(event, historyInteractionGuard, true);
    }
    window.removeEventListener('keyup', compositionKeyUpListener, true);
    window.removeEventListener('compositionstart', compositionStartListener, true);
    window.removeEventListener('compositionend', compositionEndListener, true);
    window.removeEventListener('beforeinput', structuralBeforeInputListener, true);
    window.removeEventListener('copy', structuralClipboardListener, true);
    window.removeEventListener('cut', structuralClipboardListener, true);
    window.removeEventListener('paste', structuralClipboardListener, true);
    document.removeEventListener('copy', readOnlyDocumentCopyListener);
    document.removeEventListener('dragstart', readOnlyDocumentDragStartListener);
    document.removeEventListener('paste', pasteListener);
    window.removeEventListener('drop', structuralDropListener, true);
    document.removeEventListener('keyup', keyUpListener);
    window.removeEventListener('resize', windowResizeListener);
    devicePixelRatioQuery?.removeEventListener('change', devicePixelRatioListener);
    window.removeEventListener('beforeprint', beforePrintListener);
    window.removeEventListener('afterprint', afterPrintListener);
    document.removeEventListener('selectionchange', selectionChangeListener)
    document.removeEventListener('visibilitychange', textEditVisibilityListener);
    window.removeEventListener('online', retryTextSaves);
    window.removeEventListener('beforeunload', textEditBeforeUnloadListener);
    window.removeEventListener('dragstart', pageDragStartListener, true);
    window.removeEventListener('dragenter', externalFileDragGuardListener, externalFileDragListenerOptions);
    window.removeEventListener('dragover', externalFileDragGuardListener, externalFileDragListenerOptions);
    window.removeEventListener('drop', externalFileDragGuardListener, externalFileDragListenerOptions);
    window.removeEventListener('drop', externalFileDropFallbackListener);
    window.removeEventListener('dragleave', externalFileDragLeaveListener, externalFileDragListenerOptions);
    window.removeEventListener('mousemove', calendarRangeWindowMouseMoveListener);
    window.removeEventListener('mouseup', calendarRangeWindowMouseUpListener);
  });

  const selectionChangeListener = () => {
    textEditSelectionChangeListener(store);
  }

  const historyInteractionGuard = (ev: Event) => {
    if (!store.editorHistory.busy()) {
      if (ev.type == "pointerdown") { store.editorHistory.breakGroup(); }
      return;
    }
    ev.preventDefault();
    ev.stopImmediatePropagation();
  };

  const captureKeyDownListener = (ev: KeyboardEvent) => {
    if (store.overlay.attachmentsPopup.get()) { return; }
    pasteKeyDownListener(ev);
    if (edit_structuralKeyDownGuard(store, ev) || ev.defaultPrevented) { return; }
    const user = store.user.getUserMaybe();
    // Capture these shortcuts even while a search or chat input has focus.
    if (((ev.code == "KeyF" && ev.shiftKey) || ev.code == "KeyK") && (ev.ctrlKey || ev.metaKey) && !ev.altKey &&
        user != null && !ev.isComposing && (ev.metaKey || !ev.getModifierState("AltGraph"))) {
      if (ev.code == "KeyK" && !ev.shiftKey && (store.smallScreenMode() || store.history.currentPageVeid()?.itemId == user.queriesPageId)) {
        return;
      }
      ev.preventDefault();
      ev.stopPropagation();
      if (ev.repeat) { return; }
      if (ev.code == "KeyF") {
        navigateToSearch(store);
      } else if (ev.shiftKey) {
        void navigateToQueries(store);
      } else {
        openChatPanel(store);
      }
      return;
    }
    // Same chord as Home in macOS Finder, Safari and Chrome, so it's what the hand already expects.
    if (ev.code == "KeyH" && (ev.ctrlKey || ev.metaKey) && ev.shiftKey && !ev.altKey && user != null) {
      ev.preventDefault();
      ev.stopPropagation();
      void navigateToLocalRoot(store, "push");
    }
  };
  const compositionKeyUpListener = (ev: KeyboardEvent) => { edit_compositionKeyGuard(store, ev); };
  const compositionStartListener = (ev: CompositionEvent) => { edit_compositionStartHandler(store, ev); };
  const compositionEndListener = (ev: CompositionEvent) => { edit_compositionEndHandler(store, ev); };
  const structuralBeforeInputListener = (ev: InputEvent) => { edit_structuralBeforeInputGuard(store, ev); };
  const structuralClipboardListener = (ev: ClipboardEvent) => {
    if (noteClipboardCopyOrCutHandler(store, ev)) { return; }
    // A copy changes nothing, so needs no guarding.
    if (ev.type == "copy") { return; }
    const selection = edit_structuralClipboardGuard(store, ev);
    if (typeof selection != "boolean") {
      // Handle a cross-paragraph paste here, before the browser or a nested editor can change the selection.
      ev.stopImmediatePropagation();
      pasteHandler(store, ev, selection);
    }
  };
  const readOnlyDocumentCopyListener = (ev: ClipboardEvent) => {
    if (ev.clipboardData == null) { return; }
    const text = readOnlyDocumentCopyText(window.getSelection());
    if (text == null) { return; }
    ev.clipboardData.setData("text/plain", text);
    ev.preventDefault();
  };
  // Dragging selected text out of a read-only document carries the same text as copying it.
  const readOnlyDocumentDragStartListener = (ev: DragEvent) => {
    if (ev.dataTransfer == null || !(ev.target instanceof Node)) { return; }
    const selection = window.getSelection();
    if (selection == null || selection.rangeCount == 0 || !selection.getRangeAt(0).intersectsNode(ev.target)) { return; }
    const text = readOnlyDocumentCopyText(selection);
    if (text == null) { return; }
    ev.dataTransfer.setData("text/plain", text);
    ev.dataTransfer.clearData("text/html");
  };
  const structuralDropListener = (ev: DragEvent) => {
    if (!dataTransferContainsFiles(ev.dataTransfer)) { edit_structuralDropGuard(store, ev); }
  };

  const retryTextSaves = () => {
    commitActiveToolbarTitleEdit(store);
    void store.textEdit.flush();
  };
  const textEditVisibilityListener = () => {
    if (document.hidden) { retryTextSaves(); }
  };
  const textEditBeforeUnloadListener = (ev: BeforeUnloadEvent) => {
    commitActiveToolbarTitleEdit(store);
    store.textEdit.flushActive();
    if (store.textEdit.unsavedCount() > 0 || store.textEdit.activeSession()?.isComposing || store.editorHistory.busy()) {
      ev.preventDefault();
      ev.returnValue = "";
    }
  };

  const cancelExternalFileDragLeaveClear = () => {
    if (clearExternalUploadHoverTimeoutId == null) {
      return;
    }

    clearTimeout(clearExternalUploadHoverTimeoutId);
    clearExternalUploadHoverTimeoutId = null;
  };

  const externalFileDragGuardListener = (ev: DragEvent) => {
    // Not narrowed by the type guard below, which would make it `never` in the non-file branch.
    const dataTransfer: DataTransfer | null = ev.dataTransfer;
    if (!dataTransferContainsFiles(ev.dataTransfer)) {
      // Only files can be dropped. Refuse anything else (text, links, html) so it shows the no-drop cursor and
      // the browser doesn't act on it, e.g. by navigating to a dropped link. Editable fields keep the browser's
      // text drop, unless on the desktop, which refuses these itself.
      const target = ev.target;
      const isEditableTarget = target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement ||
        (target instanceof HTMLElement && target.isContentEditable);
      if (ev.type != "drop" && !isEditableTarget) {
        ev.preventDefault();
        if (dataTransfer) { dataTransfer.dropEffect = "none"; }
      }
      return;
    }

    ev.preventDefault();
    if (ev.type == "dragenter" || ev.type == "dragover") {
      cancelExternalFileDragLeaveClear();
      CursorEventState.setFromMouseEvent(ev);
      const accepted = updateExternalUploadHover(store, ev.dataTransfer, CursorEventState.getLatestDesktopPx(store));
      ev.dataTransfer.dropEffect = accepted ? "copy" : "none";
    }
  };

  const pageDragStartListener = (ev: DragEvent) => { markPageDrag(ev.dataTransfer); };

  const externalFileDropFallbackListener = async (ev: DragEvent) => {
    if (!dataTransferContainsFiles(ev.dataTransfer)) {
      return;
    }

    CursorEventState.setFromMouseEvent(ev);
    ev.preventDefault();
    await handleExternalUploadDrop(store, ev.dataTransfer, CursorEventState.getLatestDesktopPx(store));
  };

  const externalFileDragLeaveListener = (ev: DragEvent) => {
    if (!dataTransferContainsFiles(ev.dataTransfer)) {
      return;
    }

    cancelExternalFileDragLeaveClear();
    clearExternalUploadHoverTimeoutId = window.setTimeout(() => {
      clearExternalUploadHover(store);
      clearExternalUploadHoverTimeoutId = null;
    }, 80);
  };

  const keyDownListener = (ev: KeyboardEvent) => {
    if (ev.code == "KeyP" && (ev.ctrlKey || ev.metaKey) && !ev.altKey && !ev.shiftKey) {
      ev.preventDefault();
      void printCurrentPage(store);
      return;
    }
    refreshHoverForCursorModifier(ev);
    keyDownHandler(store, ev);
  };

  const keyUpListener = (ev: KeyboardEvent) => {
    refreshHoverForCursorModifier(ev);
    void keyUpHandler(store, ev);
  };

  function refreshHoverForCursorModifier(ev: KeyboardEvent) {
    if (ev.code != "ShiftLeft" && ev.code != "ShiftRight" &&
      ev.code != "ControlLeft" && ev.code != "ControlRight") {
      return;
    }

    CursorEventState.setModifierKeys(ev.shiftKey, ev.ctrlKey);
    if (MouseActionState.empty()) {
      mouseMove_handleNoButtonDown(store, store.user.getUserMaybe() != null);
    }
  }

  const windowResizeListener = () => {
    store.resetDesktopSizePx();
    requestArrange(store, "window-resize");
  };

  // A resolution media query matching the current ratio stops matching when the ratio changes, at which point a new
  // query is registered for the new ratio.
  let devicePixelRatioQuery: MediaQueryList | null = null;
  const watchDevicePixelRatio = () => {
    devicePixelRatioQuery?.removeEventListener('change', devicePixelRatioListener);
    devicePixelRatioQuery = window.matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
    devicePixelRatioQuery.addEventListener('change', devicePixelRatioListener);
  };
  const devicePixelRatioListener = () => {
    const ratio = window.devicePixelRatio || 1;
    if (store.devicePixelRatio.get() != ratio) { store.devicePixelRatio.set(ratio); }
    watchDevicePixelRatio();
  };

  const beforePrintListener = () => { enterPrintMode(store); };

  const afterPrintListener = () => { exitPrintMode(store); };

  const contextMenuListener = (ev: MouseEvent) => {
    if (shouldOpenNativeTextContextMenu(store, ev)) { return; }
    ev.stopPropagation();
    ev.preventDefault();
  };

  logout = async () => {
    commitActiveToolbarTitleEdit(store);
    commitActiveTextEdit(store, true, "text-edit-logout");
    if (!await store.textEdit.flush()) {
      store.overlay.networkOverlayVisible.set(true);
      return false;
    }
    store.clear();
    itemState.clear();
    VesCache.clear();
    clearLoadState();
    clearLocalSyncState();
    const r = await store.user.logout();
    if (r.err == "other-user") {
      // Another tab logged in as a different user, whose session the server kept. The login page would offer to
      // log in again, which ends theirs: reload as them instead. "/" is root's home, as after logging in.
      const v = await post(null, "/account/validate-session", {}).catch(() => null);
      const username: string | null = v?.success ? v.username : null;
      window.location.assign(username == null || username == ROOT_USERNAME ? "/" : `/${username}`);
      return true;
    }
    switchToNonPage(store, '/login');
    return true;
  };

  const mouseDoubleClickListener = (ev: MouseEvent) => {
    // More trouble than value.
  };

  let compatibilityMouseDownSuppressedUntilMs = 0;
  let twoFingerTapState: TwoFingerTapState | null = null;

  const preventDefaultIfCancelable = (ev: Event) => {
    if (ev.cancelable) {
      ev.preventDefault();
    }
  };

  const suppressCompatibilityMouseDown = () => {
    compatibilityMouseDownSuppressedUntilMs = window.performance.now() + COMPATIBILITY_MOUSE_SUPPRESSION_MS;
  };

  const shouldIgnoreCompatibilityMouseDown = () =>
    window.performance.now() < compatibilityMouseDownSuppressedUntilMs;

  const distancePx = (a: ClientPoint, b: ClientPoint) => {
    const deltaX = a.x - b.x;
    const deltaY = a.y - b.y;
    return Math.sqrt(deltaX * deltaX + deltaY * deltaY);
  };

  const touchCentroidInfo = (touches: TouchList): TouchCentroidInfo | null => {
    if (touches.length == 0) {
      return null;
    }

    let sumX = 0;
    let sumY = 0;
    for (let i = 0; i < touches.length; ++i) {
      sumX += touches[i].clientX;
      sumY += touches[i].clientY;
    }

    const centroidPx = {
      x: sumX / touches.length,
      y: sumY / touches.length,
    };

    let spreadPx = 0;
    if (touches.length >= 2) {
      const firstTouch = touches[0];
      const secondTouch = touches[1];
      spreadPx = distancePx(
        { x: firstTouch.clientX, y: firstTouch.clientY },
        { x: secondTouch.clientX, y: secondTouch.clientY },
      );
    }

    return { centroidPx, spreadPx };
  };

  const setCursorFromClientPoint = (point: ClientPoint) => {
    CursorEventState.setFromClientPx(point.x, point.y);
  };

  const setCursorFromTouches = (touches: TouchList): TouchCentroidInfo | null => {
    const info = touchCentroidInfo(touches);
    if (info == null) {
      return null;
    }
    setCursorFromClientPoint(info.centroidPx);
    return info;
  };

  const mouseDownListener = async (ev: MouseEvent) => {
    if (shouldIgnoreCompatibilityMouseDown()) {
      preventDefaultIfCancelable(ev);
      return;
    }
    CursorEventState.setFromMouseEvent(ev);
    if (ev.button == MOUSE_RIGHT && shouldOpenNativeTextContextMenu(store, ev)) { return; }
    let flags = await mouseDownHandler(store, ev.button);
    if (flags & MouseEventActionFlags.PreventDefault) {
      ev.preventDefault();
    }
  };

  const touchStartListener = (ev: TouchEvent) => {
    const touchInfo = setCursorFromTouches(ev.touches);
    if (touchInfo == null) {
      return;
    }

    if (ev.touches.length == 1) {
      twoFingerTapState = null;
      return;
    }

    suppressCompatibilityMouseDown();
    preventDefaultIfCancelable(ev);

    if (ev.touches.length != 2) {
      twoFingerTapState = null;
      return;
    }

    twoFingerTapState = {
      startedAtMs: window.performance.now(),
      startCentroidPx: touchInfo.centroidPx,
      lastCentroidPx: touchInfo.centroidPx,
      startSpreadPx: touchInfo.spreadPx,
      maxCentroidMovementPx: 0,
      maxSpreadDeltaPx: 0,
      eligible: true,
    };
  };

  const touchMoveListener = (ev: TouchEvent) => {
    if (twoFingerTapState == null) {
      return;
    }

    preventDefaultIfCancelable(ev);

    if (ev.touches.length != 2) {
      twoFingerTapState.eligible = false;
      return;
    }

    const touchInfo = setCursorFromTouches(ev.touches);
    if (touchInfo == null) {
      twoFingerTapState.eligible = false;
      return;
    }

    twoFingerTapState.lastCentroidPx = touchInfo.centroidPx;
    twoFingerTapState.maxCentroidMovementPx = Math.max(
      twoFingerTapState.maxCentroidMovementPx,
      distancePx(twoFingerTapState.startCentroidPx, touchInfo.centroidPx),
    );
    twoFingerTapState.maxSpreadDeltaPx = Math.max(
      twoFingerTapState.maxSpreadDeltaPx,
      Math.abs(touchInfo.spreadPx - twoFingerTapState.startSpreadPx),
    );
    if (twoFingerTapState.maxCentroidMovementPx > TWO_FINGER_TAP_MAX_CENTROID_MOVEMENT_PX ||
      twoFingerTapState.maxSpreadDeltaPx > TWO_FINGER_TAP_MAX_SPREAD_CHANGE_PX) {
      twoFingerTapState.eligible = false;
    }
  };

  const touchEndListener = async (ev: TouchEvent) => {
    if (twoFingerTapState == null) {
      return;
    }

    preventDefaultIfCancelable(ev);

    if (ev.touches.length > 0) {
      return;
    }

    setCursorFromClientPoint(twoFingerTapState.lastCentroidPx);
    const shouldTriggerTapOut =
      twoFingerTapState.eligible &&
      window.performance.now() - twoFingerTapState.startedAtMs <= TWO_FINGER_TAP_MAX_DURATION_MS &&
      twoFingerTapState.maxCentroidMovementPx <= TWO_FINGER_TAP_MAX_CENTROID_MOVEMENT_PX &&
      twoFingerTapState.maxSpreadDeltaPx <= TWO_FINGER_TAP_MAX_SPREAD_CHANGE_PX;

    twoFingerTapState = null;
    if (!shouldTriggerTapOut) {
      return;
    }

    suppressCompatibilityMouseDown();
    await mouseDownHandler(store, MOUSE_RIGHT);
  };

  const touchCancelListener = (ev: TouchEvent) => {
    if (twoFingerTapState == null) {
      return;
    }

    preventDefaultIfCancelable(ev);
    twoFingerTapState = null;
    suppressCompatibilityMouseDown();
  };

  const mouseMoveListener = (ev: MouseEvent) => {
    CursorEventState.setFromMouseEvent(ev);
    mouseMoveHandler(store);
  };

  const eventTargetIsInsideMain = (ev: MouseEvent): boolean =>
    ev.target instanceof Node && mainDiv!.contains(ev.target);

  const calendarRangeWindowMouseMoveListener = (ev: MouseEvent) => {
    if (!MouseActionState.isAction(MouseAction.ResizingCalendarRange) || eventTargetIsInsideMain(ev)) {
      return;
    }
    CursorEventState.setFromMouseEvent(ev);
    mouseMoveHandler(store);
  };

  const calendarRangeWindowMouseUpListener = (ev: MouseEvent) => {
    if (!MouseActionState.isAction(MouseAction.ResizingCalendarRange) || eventTargetIsInsideMain(ev)) {
      return;
    }
    CursorEventState.setFromMouseEvent(ev);
    const flags = mouseUpHandler(store);
    if (flags & MouseEventActionFlags.PreventDefault) {
      ev.preventDefault();
    }
  };

  const mouseLeaveListener = () => {
    if (MouseActionState.isAction(MouseAction.Moving)) { stopDragAutoScroll(); }
    clearMouseOverState(store);
  };

  const mouseUpListener = (ev: MouseEvent) => {
    CursorEventState.setFromMouseEvent(ev);
    let flags = mouseUpHandler(store);
    if (flags & MouseEventActionFlags.PreventDefault) {
      ev.preventDefault();
    }
  };

  const pasteListener = (ev: ClipboardEvent) => {
    pasteHandler(store, ev);
  };

  return (
    <div ref={mainDiv}
      id="main"
      class="absolute top-0 left-0 right-0 bottom-0 select-none touch-pan-x touch-pan-y overflow-hidden"
      onmousedown={mouseDownListener}
      onmousemove={mouseMoveListener}
      onmouseleave={mouseLeaveListener}
      ondblclick={mouseDoubleClickListener}
      onmouseup={mouseUpListener}>

      <Show when={store.umbrellaVisualElement.get().displayItem.itemType != ItemType.Empty}>
        <Desktop visualElement={store.umbrellaVisualElement.get()} />
      </Show>

      <Toolbar />

      <ChatPanel />

      {/* global overlays */}
      <div class="contents print:hidden">
        <Show when={store.overlay.attachmentsPopup.get()} keyed><AttachmentsPopup /></Show>
        <Show when={store.overlay.toolbarPopupInfoMaybe.get() != null}>
          <Toolbar_Popup />
        </Show>
        <Show when={store.overlay.findOverlayVisible.get()}>
          <FindOverlay />
        </Show>
        <Show when={store.overlay.networkOverlayVisible.get()}>
          <Toolbar_NetworkStatus_Overlay />
        </Show>
        <Show when={store.overlay.uploadOverlayInfo.get() != null}>
          <UploadOverlay />
        </Show>
        <Show when={store.overlay.remoteLoginInfo.get() != null}>
          <RemoteLoginOverlay />
        </Show>
        <ColumnDragPreview />
        <EmptyTrashOverlay />
        <Show when={store.overlay.detachOfferInfo.get() != null}>
          <DetachOffer />
        </Show>
        <Show when={store.overlay.recipeTrashOfferInfo.get() != null}>
          <RecipeTrashOffer />
        </Show>
        <Show when={store.overlay.helpOverlayVisible.get()}>
          <HelpOverlay />
        </Show>
      </div>

    </div>
  );
}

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

import { GRID_SIZE, MOUSE_MOVE_AMBIGUOUS_PX, NATURAL_BLOCK_SIZE_PX } from "../constants";
import { AttachmentsItem, asAttachmentsItem, isAttachmentsItem } from "../items/base/attachments-item";
import { canChangeAttachments, isRowStrip, rowStripInsertionPosition } from "./attachments";
import { cellPlacement, fieldOccupied } from "./table_cell";
import { fieldKey, fieldName } from "../items/base/table-row";
import { asTabularItem, tabularRow } from "../items/base/tabular-item";
import { itemCanCopy, itemCanEdit, itemCanEditChildren, itemCanMove } from "../items/base/capabilities-item";
import { closestCaretPositionToClientPx, setCaretPosition } from "../util/caret";
import { ContainerItem, asContainerItem, isContainer } from "../items/base/container-item";
import { itemCanAcceptManualChildren } from "../items/base/flags-item";
import { GroupFns } from "../items/base/group-item";
import { ClientOnlyItemKind, Item } from "../items/base/item";
import { ItemFns } from "../items/base/item-polymorphism";
import { PositionalItem, asPositionalItem, isPositionalItem } from "../items/base/positional-item";
import { asXSizableItem, isXSizableItem } from "../items/base/x-sizeable-item";
import { asYSizableItem, isYSizableItem } from "../items/base/y-sizeable-item";
import { asCompositeItem, isComposite, CompositeFns, CompositeItem } from "../items/composite-item";
import { asFileItem, isFile } from "../items/file-item";
import { TextFns, asTextItem, isText } from "../items/text-item";
import { continuePersistedChat } from "../items/query";
import { clearQueryChat } from "../items/chat";
import { CHAT_TRANSCRIPT_MIME_TYPE, clientTextCopyData, isChatTextItem } from "../items/text-document";
import { openQueryChatTurnMarkdownPopup } from "../items/chat-turn-markdown";
import { LinkFns, asLinkItem, isLink, isStandInType } from "../items/link-item";
import { attachItemsToChatPanel, chatPanelContainsClientPoint } from "../items/chat-panel";
import { insertionIndexFromSlotIndex, moveSourceSlotIndices } from "../layout/arrange/util";
import { ArrangeAlgorithm, PageFns, asPageItem, documentPageChildClickIsInsideVisibleBounds, editLastDocumentRowFromBelowClickMaybe, handleDocumentRowSideClickMaybe, isPage } from "../items/page-item";
import { NoteFns, asNoteItem, isNote } from "../items/note-item";
import { asPasswordItem, isPassword } from "../items/password-item";
import { NoteFlags } from "../items/base/flags-item";
import { isPlaceholder, PlaceholderFns } from "../items/placeholder-item";
import { asQueryItem, isQueryItem, isQuerySearchResultsPage, setChatPersistPreview, setTranscriptMoveInFlight } from "../items/query-item";
import { TableFns, asTableItem, isTable } from "../items/table-item";
import { newOrderingAfter, newOrderingAtBeginning, newOrderingAtEnd, newOrderingBetween } from "../util/ordering";
import { arrangeNow, requestArrange } from "../layout/arrange";
import { navigateToContainingPageOfItemAndFocus, switchToPage } from "../layout/navigation";
import { HitboxFlags } from "../layout/hitbox";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { VesCache } from "../layout/ves-cache";
import { VisualElement, VisualElementPath, VeFns, VisualElementFlags, veFlagIsRoot, isEmptyVeid, isVeTranslucentPage, isTableView } from "../layout/visual-element";
import { childrenAreKnown } from "../layout/load";
import { GET_ITEMS_MODE__CHILDREN_AND_THEIR_ATTACHMENTS_ONLY, server, serverOrRemote, trackLocalMutationGroup, whenLocalMutationsSettled } from "../server";
import { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import { itemState, wouldCreateRelationshipCycle } from "../store/ItemState";
import { panic } from "../util/lang";
import { HitInfoFns } from "./hit";
import { asWorkItem, isWork, WorkFns } from "../items/work-item";
import { detachAllOfRecipe, detachRecipeFromInstances } from "../items/work-actions";
import { answerVeMaybe, offerDetach } from "./answer_detach";
import { clearFieldHint, mouseAction_moving } from "./mouse_move_move";
import { openWorkItemEditor } from "../components/toolbar/workItemPopupSize";
import { DoubleClickState, MouseAction, MouseActionState, UserSettingsMoveState, ClickState, CursorEventState, MoveRollbackSnapshotEntry, itemCopyMovePendingIds } from "./state";
import { applyCollectionClick, applySelectionClick, isCollectionClick } from "./click_selection";
import { rememberOpaquePageDrop } from "./opaque_page_drop";
import { MouseEventActionFlags } from "./enums";
import { boundingBoxFromDOMRect, isInside, vectorSubtract } from "../util/geometry";
import {
  calculateCalendarDateTimeForPosition,
  calculateCalendarPosition,
  calendarDateFromDateTime,
  calendarDayDifference,
  decodeCalendarCombinedIndex,
  moveCalendarDateTimeRangeToStart,
  shiftCalendarDateTimeByDays,
} from "../util/calendar-layout";
import { ImageFns, asImageItem, isImage } from "../items/image-item";
import { marqueeSelection, mouseMove_handleNoButtonDown, resolveActiveTreeItemForResize } from "./mouse_move";
import { calculateMoveToPagePositionGr, canDragSelectionFrom, moveGroupToChildParentPreservingOffsets, movingHitIgnoreIds, orderedGroupMoveItems, placeItemsAtChildrenPosition, placeItemsInListPageBand } from "./move_group";
import { moveTargetWouldCreateRelationshipCycle, resolveInternalMoveTarget } from "./move_target";
import { createMaterializedTextDocumentItems } from "../items/text-document";
import { NativeTextSelectionState, ReadOnlyDocumentLinkPress } from "./native_text_selection";
import { ReadOnlyDocumentHandlePress } from "./document_move_out";
import { isInsideDocumentPageClickContext, isInsideReadOnlyDocumentPage } from "../items/base/item-common-fns";
import { appendEmptyNoteToDocumentPage } from "./edit";


/** A move the server refused for a reason worth showing the user, instead of the generic failure message. */
class MoveRejectedError extends Error { }

/**
 * Set when a chat persist or continue operation handles the dragged item on the server. The item is then removed
 * locally once the server has acted, so a rollback must never take its absence to mean the drag created it, and delete
 * it on the server.
 */
let chatOperationHandlesDraggedItem = false;

interface MovePersistOperation {
  apply: () => Promise<void>,
  rollback?: () => Promise<void>,
}

interface MoveRollbackContext {
  snapshot: Array<MoveRollbackSnapshotEntry>,
  activeTreeItemId: string | null,
  /** For a copy drag, the copies and their descendants, each followed by its descendants. Removed in reverse. */
  pendingCopyIds: Array<string>,
  newPlaceholderItemId: string | null,
  rollbackExtras: (() => void) | null,
  activeTreeItemServerCleanupHandledByOps: boolean,
}

interface MoveFinalizeContext {
  startAttachmentsItemId: string | null,
  startCompositeItemIds: Array<string>,
  newPlaceholderItemId: string | null,
}

interface MoveCommitOptions {
  rollbackExtras?: (() => void) | null,
  selectionTarget?: VisualElement,
}


function updateFocusPageSelectionAndMaybeSwitchRoot(store: StoreContextModel, shouldSwitchRoot: boolean): void {
  const focusPagePath = store.history.getFocusPath();
  const focusPageVe = MouseActionState.readVisualElement(focusPagePath);
  if (!focusPageVe) { return; }

  const focusPageActualVeid = VeFns.veidFromItems(focusPageVe.displayItem, focusPageVe.actualLinkItemMaybe);
  const selectedVeid = store.perItem.getSelectedListPageItem(focusPageActualVeid);
  if (isEmptyVeid(selectedVeid)) {
    PageFns.setDefaultListPageSelectedItemMaybe(store, focusPageActualVeid);
  }

  if (shouldSwitchRoot) {
    PageFns.switchToOutermostListPageMaybe(focusPageVe, store);
  }
}

function isListPageVisualElement(visualElement: VisualElement): boolean {
  return isPage(visualElement.displayItem) &&
    (visualElement.linkItemMaybe?.overrideArrangeAlgorithm ?? asPageItem(visualElement.displayItem).arrangeAlgorithm) == ArrangeAlgorithm.List;
}

function popupListRootAncestorMaybe(visualElement: VisualElement): VisualElement | null {
  let currentVe: VisualElement | null = visualElement;
  while (currentVe != null) {
    if ((currentVe.flags & VisualElementFlags.Popup) && isListPageVisualElement(currentVe)) {
      return currentVe;
    }
    currentVe = currentVe.parentPath ? VesCache.current.readNode(currentVe.parentPath) ?? null : null;
  }
  return null;
}

function switchToPopupListRoot(store: StoreContextModel, popupListRoot: VisualElement): void {
  const popupListVeid = VeFns.actualVeidFromVe(popupListRoot);
  const currentVeid = store.history.currentPageVeid();
  if (currentVeid != null &&
    popupListVeid.itemId == currentVeid.itemId &&
    popupListVeid.linkIdMaybe == currentVeid.linkIdMaybe) {
    store.history.popAllPopups();
    arrangeNow(store, "mouse-up-popup-list-background-root");
    return;
  }

  switchToPage(store, popupListVeid, true, false, false);
}

function switchPopupListToRootFromBackgroundClickMaybe(store: StoreContextModel, visualElement: VisualElement): boolean {
  if (store.history.currentPopupSpec() == null) { return false; }
  if (MouseActionState.getHitboxTypeOnMouseDown() != HitboxFlags.None) { return false; }

  const popupListRoot = popupListRootAncestorMaybe(visualElement);
  if (popupListRoot == null) { return false; }

  switchToPopupListRoot(store, popupListRoot);
  return true;
}

function switchPopupListToRootFromNestedListAreaClickMaybe(store: StoreContextModel, visualElement: VisualElement): boolean {
  if (store.history.currentPopupSpec() == null) { return false; }
  if (!(visualElement.flags & VisualElementFlags.LineItem)) { return false; }
  if (!visualElement.parentPath) { return false; }

  const parentVe = VesCache.current.readNode(visualElement.parentPath);
  if (parentVe == null ||
    (parentVe.flags & VisualElementFlags.Popup) ||
    !isListPageVisualElement(parentVe)) {
    return false;
  }

  const popupListRoot = popupListRootAncestorMaybe(parentVe);
  if (popupListRoot == null) { return false; }

  switchToPopupListRoot(store, popupListRoot);
  return true;
}

function maybeEditDocumentPageRowFromBackgroundClick(
  store: StoreContextModel,
  pageVe: VisualElement,
): boolean {
  if (!isPage(pageVe.displayItem) || asPageItem(pageVe.displayItem).arrangeAlgorithm != ArrangeAlgorithm.Document) {
    return false;
  }
  if (!pageVe.viewportBoundsPx || !pageVe.childAreaBoundsPx) { return false; }

  const pagePath = VeFns.veToPath(pageVe);
  const childVes = VesCache.render.getChildren(pagePath)();
  if (childVes.length == 0) {
    const page = itemState.get(pageVe.displayItem.id);
    if (page == null || !isContainer(page) || asContainerItem(page).computed_children.length != 0) { return false; }
    return appendEmptyNoteToDocumentPage(store, pageVe);
  }

  const viewportBoundsPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, pageVe);
  const mouseDesktopPx = CursorEventState.getLatestDesktopPx(store);
  const pageVeid = VeFns.actualVeidFromVe(pageVe);
  const scrollYPx = store.perItem.getPageScrollYProp(pageVeid) *
    Math.max(pageVe.childAreaBoundsPx.h - pageVe.viewportBoundsPx.h, 0);
  const posInDocumentYPx = mouseDesktopPx.y - viewportBoundsPx.y + scrollYPx;

  if (posInDocumentYPx < 0) { return false; }
  if (editLastDocumentRowFromBelowClickMaybe(pageVe, childVes, posInDocumentYPx, store)) { return true; }
  return handleDocumentRowSideClickMaybe(childVes, posInDocumentYPx, store);
}

/**
 * The page selected in a list page is a root of its own, so a background click on it would otherwise only focus it.
 * When it's a document page, the click edits its rows as on a root document page. It's still focused first, so that a
 * click that maps to no editable row (e.g. beside an image) leaves the focus on it, as a plain focusing click would.
 */
function editListPageSelectedDocumentFromBackgroundClickMaybe(
  store: StoreContextModel,
  pageVe: VisualElement,
): boolean {
  if (!(pageVe.flags & VisualElementFlags.ListPageRoot) || !isPage(pageVe.displayItem) ||
    asPageItem(pageVe.displayItem).arrangeAlgorithm != ArrangeAlgorithm.Document) {
    return false;
  }
  store.history.setFocus(VeFns.veToPath(pageVe));
  return maybeEditDocumentPageRowFromBackgroundClick(store, pageVe);
}

/**
 * Whether a click on a popup is on the editable title shown in its document. DocumentPageTitle's own click handler
 * edits that, as on a root page, so the click must not also go to the popup, which makes a focused popup the root.
 */
function isPopupDocumentTitleClick(popupVe: VisualElement): boolean {
  if (!isPage(popupVe.displayItem)) { return false; }
  const page = asPageItem(popupVe.displayItem);
  if (!itemCanEdit(page) || !PageFns.showDocumentTitleInDocument(page)) { return false; }
  const titleElement = document.getElementById(VeFns.veToPath(popupVe) + ":title");
  if (titleElement == null) { return false; }
  const clientPx = CursorEventState.getLatestClientPx();
  const target = document.elementFromPoint(clientPx.x, clientPx.y);
  return target != null && titleElement.contains(target);
}

/**
 * Clicks beside a page in a document page do nothing.
 */
function ignoreDocumentChildPageOutsideBoundsClickMaybe(
  store: StoreContextModel,
  visualElement: VisualElement,
): boolean {
  if (!isPage(visualElement.displayItem) || !isInsideDocumentPageClickContext(visualElement)) {
    return false;
  }
  return !documentPageChildClickIsInsideVisibleBounds(visualElement, store);
}

function focusQueryItemFromResultsBackgroundClickMaybe(
  store: StoreContextModel,
  activeVisualElement: VisualElement,
): boolean {
  if (!isPage(activeVisualElement.displayItem)) {
    return false;
  }
  if (!isQuerySearchResultsPage(activeVisualElement.displayItem)) {
    return false;
  }
  if (MouseActionState.getHitboxTypeOnMouseDown() != HitboxFlags.None) {
    return false;
  }
  if (!activeVisualElement.parentPath) {
    return false;
  }

  const searchVe = VesCache.current.readNode(activeVisualElement.parentPath);
  if (!searchVe || !isQueryItem(searchVe.displayItem)) {
    return false;
  }

  store.perItem.setSearchFocusedResultIndex(searchVe.displayItem.id, -1);
  store.history.setFocus(activeVisualElement.parentPath);
  arrangeNow(store, "mouse-up-focus-search-from-results-background");
  return true;
}

/**
 * A click anywhere in a cell of a search results grid, or a row of the catalog, goes to the result's location, with the
 * result focused. The item's own click behaviour (e.g. an image opening full screen, a page opening in a popup) is not
 * used: in the grid an item that fills its cell leaves no padding to click, so what a click does must not depend on
 * where in the cell it lands, and the catalog does the same so the two layouts agree. A result is opened in a popup from
 * the keyboard instead (space on the focused result).
 */
function navigateToSearchResultClickMaybe(
  store: StoreContextModel,
  activeVisualElement: VisualElement,
): boolean {
  let current: VisualElement | null = activeVisualElement;
  while (current != null && current.parentPath) {
    const parentVe = MouseActionState.readVisualElement(current.parentPath);
    if (parentVe == null) { return false; }
    if (isPage(parentVe.displayItem) && isQuerySearchResultsPage(parentVe.displayItem)) {
      if (current.actualLinkItemMaybe == null || !isLink(current.actualLinkItemMaybe)) { return false; }
      void navigateToContainingPageOfItemAndFocus(store, LinkFns.getLinkToId(asLinkItem(current.actualLinkItemMaybe)));
      return true;
    }
    current = parentVe;
  }
  return false;
}

function focusQueryItemFromChatPageClickMaybe(
  store: StoreContextModel,
  activeVisualElement: VisualElement,
): boolean {
  if (!isPage(activeVisualElement.displayItem) ||
    activeVisualElement.displayItem.clientOnlyKind != ClientOnlyItemKind.QueryChatPage ||
    !activeVisualElement.parentPath) {
    return false;
  }

  const queryVe = VesCache.current.readNode(activeVisualElement.parentPath);
  if (!queryVe || !isQueryItem(queryVe.displayItem)) {
    return false;
  }

  store.history.setFocus(activeVisualElement.parentPath);
  arrangeNow(store, "mouse-up-focus-query-from-chat-page");
  return true;
}

function popupTitleTargetSignalMaybe() {
  const targetPath = MouseActionState.getHitMeta()?.popupTitleTargetPath;
  if (!targetPath) { return null; }
  return VesCache.render.getNode(targetPath) ?? null;
}

const CANT_DROP_HERE_MESSAGE = "Can't drop here";

function showMoveDropRejectedMessage(store: StoreContextModel, text: string, durationMs: number = 5000): void {
  store.overlay.toolbarTransientMessage.set({ text, type: TransientMessageType.Error });
  window.setTimeout(() => {
    const current = store.overlay.toolbarTransientMessage.get();
    if (current?.text == text) {
      store.overlay.toolbarTransientMessage.set(null);
    }
  }, durationMs);
}

function visualElementAcceptsManualChildAdd(visualElement: VisualElement): boolean {
  let currentVe: VisualElement | null = visualElement;
  while (currentVe != null) {
    if (isPage(currentVe.displayItem)) {
      const page = asPageItem(currentVe.displayItem);
      return page.clientOnly !== true && itemCanEditChildren(page) && itemCanAcceptManualChildren(page);
    }
    currentVe = currentVe.parentPath ? MouseActionState.readVisualElement(currentVe.parentPath) : null;
  }
  return true;
}

function containerAcceptsManualChildAdd(container: ContainerItem): boolean {
  let current: Item | null = container;
  while (current != null) {
    if (isPage(current)) {
      const page = asPageItem(current);
      return page.clientOnly !== true && itemCanEditChildren(page) && itemCanAcceptManualChildren(page);
    }
    current = current.parentId != null ? itemState.get(current.parentId) : null;
  }
  return true;
}

function rejectManualDropTargetIfNeeded(store: StoreContextModel, targetVe: VisualElement): boolean {
  if (visualElementAcceptsManualChildAdd(targetVe)) {
    return false;
  }
  rollbackInvalidMove(store);
  showMoveDropRejectedMessage(store, "Can't add items to this page");
  MouseActionState.set(null);
  arrangeNow(store, "mouse-up-reject-manual-child-add-disabled");
  return true;
}

function clearMoveOverState(store: StoreContextModel): void {
  const moveOverContainerPath = MouseActionState.getMoveOverContainerPath();
  if (moveOverContainerPath != null) {
    store.perVe.setMovingItemIsOver(moveOverContainerPath, false);
    store.perVe.setMoveOverRowNumber(moveOverContainerPath, -1);
    store.perVe.setMoveOverColAttachmentNumber(moveOverContainerPath, -1);
    MouseActionState.setMoveOverContainerPath(null);
  }

  const attachPath = MouseActionState.getMoveOverAttachHitboxPath();
  if (attachPath != null) {
    store.perVe.setMovingItemIsOverAttach(attachPath, false);
    store.perVe.setMoveOverAttachmentIndex(attachPath, -1);
    MouseActionState.setMoveOverAttachHitboxPath(null);
  }

  const attachCompositePath = MouseActionState.getMoveOverAttachCompositePath();
  if (attachCompositePath != null) {
    store.perVe.setMovingItemIsOverAttachComposite(attachCompositePath, false);
    MouseActionState.setMoveOverAttachCompositePath(null);
  }
}

function cloneItemSnapshot<T extends Item>(item: T): T {
  return ItemFns.fromObject(ItemFns.toObject(item), item.origin ?? null) as T;
}

function enqueueTextDocumentMaterializationIfPending(
  ops: Array<MovePersistOperation>,
  store: StoreContextModel,
  item: Item,
): Item | undefined {
  const pending = MouseActionState.getTextDocumentMaterializeMove();
  if (pending == null || pending.pendingPageId != item.id || !isPage(item)) {
    return;
  }

  const pageSnapshot = asPageItem(cloneItemSnapshot(item));
  const localItemIds: Array<string> = [];
  const serverAddedIds: Array<string> = [];

  const cleanup = async () => {
    for (let i = localItemIds.length - 1; i >= 0; --i) {
      if (itemState.get(localItemIds[i]) != null) {
        itemState.delete(localItemIds[i]);
      }
    }
    for (let i = serverAddedIds.length - 1; i >= 0; --i) {
      try {
        await server.deleteItem(serverAddedIds[i]);
      } catch (error) {
        console.error("Text document materialization cleanup failed.", error);
      }
    }
  };

  ops.push({
    apply: async () => {
      try {
        await server.addItem(pageSnapshot, null);
        serverAddedIds.push(pageSnapshot.id);

        const generatedItems = await createMaterializedTextDocumentItems(store, pending.sourceTextItem, pageSnapshot);
        for (const item of generatedItems) {
          itemState.add(item);
          localItemIds.push(item.id);
          await server.addItem(item, await clientTextCopyData(item));
          serverAddedIds.push(item.id);
        }
      } catch (error) {
        await cleanup();
        throw error;
      }
    },
    rollback: cleanup,
  });
  return pageSnapshot;
}

/** Return the queued snapshot when the move writes the item itself. An icon drop can resolve its ordering before saving. */
function enqueueUpdateItem(
  ops: Array<MovePersistOperation>,
  store: StoreContextModel,
  item: Item,
  rollbackSnapshot?: Item | null,
  _iconMoveDestinationVe?: VisualElement | null,
): Item | undefined {
  const itemCopyMove = MouseActionState.getItemCopyMove();
  const pendingDescendantIds = itemCopyMove?.pendingDescendantIdsByItemId.get(item.id);
  if (pendingDescendantIds != null) {
    const snapshot = cloneItemSnapshot(item);
    const descendantIds = [...pendingDescendantIds];
    const deleteFromServer = async (ids: Array<string>) => {
      for (const id of [...ids].reverse()) {
        await server.deleteItem(id).catch(e => console.error(`Could not delete copy '${id}':`, e));
      }
    };
    ops.push({
      apply: async () => {
        const added: Array<string> = [];
        try {
          await server.addItem(snapshot, await clientTextCopyData(item));
          added.push(snapshot.id);
          for (const id of descendantIds) {
            const descendant = itemState.get(id);
            if (descendant == null) { continue; }
            const data = await clientTextCopyData(descendant);
            await server.addItem(cloneItemSnapshot(descendant), data);
            added.push(id);
          }
        } catch (e) {
          // Not a completed operation, so it is not rolled back with the others: undo what it added.
          await deleteFromServer(added);
          throw e;
        }
      },
      rollback: () => deleteFromServer([snapshot.id, ...descendantIds]),
    });
    return snapshot;
  }

  const pageSnapshot = enqueueTextDocumentMaterializationIfPending(ops, store, item);
  if (pageSnapshot) { return pageSnapshot; }

  if (enqueueChatPersistIfDropped(ops, store, item)) {
    return;
  }

  if (enqueueChatContinueIfDropped(ops, store, item)) {
    return;
  }

  // The server doesn't have the item yet, e.g. a clipboard text item whose add-item is in flight: the add persists
  // the live item when it completes. A snapshot drops `clientOnly`, so updateItem would not skip it, and would send
  // fields the add may still change (the server detects the mime type).
  if (item.clientOnly === true) {
    return;
  }

  const snapshot = cloneItemSnapshot(item);
  ops.push({
    apply: () => serverOrRemote.updateItem(snapshot),
    rollback: rollbackSnapshot == null
      ? undefined
      : () => serverOrRemote.updateItem(cloneItemSnapshot(rollbackSnapshot)),
  });
  return snapshot;
}

/**
 * An earlier chat dropped outside the Queries page, other than into the trash, is kept there as a `.chat` text item:
 * persist creates it in the chat's place and deletes the chat's query item. If it fails, the move is rolled back and
 * the chat stays in the Queries page.
 */
function enqueueChatPersistIfDropped(ops: Array<MovePersistOperation>, store: StoreContextModel, item: Item): boolean {
  const user = store.user.getUserMaybe();
  if (user == null || !isQueryItem(item)) {
    return false;
  }
  const startParentId = MouseActionState.getMoveRollback()?.find(entry => entry.id == item.id)?.parentId;
  if (startParentId != user.queriesPageId || item.parentId == user.queriesPageId || item.parentId == user.trashPageId) {
    return false;
  }

  const queryItem = asQueryItem(item);
  const chatItem = TextFns.create(item.ownerId, item.parentId, item.relationshipToParent, ".chat", new Uint8Array(item.ordering));
  chatItem.spatialPositionGr = { ...queryItem.spatialPositionGr };
  chatItem.dateTime = item.dateTime;
  chatItem.groupId = item.groupId;
  chatItem.pinnedTo = item.pinnedTo;
  const chatItemObject = ItemFns.toObject(chatItem);
  // Until the server replies, the chat is drawn as this item: the title is the server's unless it generates one now.
  chatItem.title = `${queryItem.title.trim() == "" ? "Chat" : queryItem.title}.chat`;
  chatItem.mimeType = CHAT_TRANSCRIPT_MIME_TYPE;
  setChatPersistPreview(queryItem.id, chatItem);
  setTranscriptMoveInFlight(queryItem.id, true);
  setTranscriptMoveInFlight(chatItem.id, true);
  chatOperationHandlesDraggedItem = true;
  ops.push({
    apply: async () => {
      let response: { item: object };
      try {
        response = await server.persistChat(queryItem.id, chatItemObject);
      } catch (e) {
        throw new MoveRejectedError(e instanceof Error ? e.message : "Couldn't keep the chat");
      } finally {
        setChatPersistPreview(queryItem.id, null);
        setTranscriptMoveInFlight(queryItem.id, false);
        setTranscriptMoveInFlight(chatItem.id, false);
      }
      // The server has persisted the chat, so nothing after this may fail the move: a rollback would undo it locally
      // only. A local error is logged, and syncing corrects the local state.
      try {
        const focusPath = store.history.getFocusPathMaybe();
        if (focusPath != null && focusPath.split("-").some(part => VeFns.veidFromPath(part).itemId == queryItem.id)) {
          store.history.popAllPopups();
          const pagePath = store.history.currentPagePath();
          if (pagePath != null) {
            store.history.setFocus(pagePath);
          }
        }
        clearQueryChat(store, queryItem);
        // Sync may have replaced the moved query item with an older server copy. Remove its id from every loaded
        // parent, including the drop target, before adding the persisted text item there.
        itemState.removeDeletedItems([queryItem.id]);
        itemState.add(ItemFns.fromObject(response.item, null));
        requestArrange(store, "chat-persisted");
      } catch (e) {
        console.error("The chat was persisted, but showing it failed:", e);
      }
    },
  });
  return true;
}

/**
 * A persisted chat dropped onto the Queries page moves back there: it is continued as the current chat, wherever it was
 * dropped in the list, and its `.chat` item goes to the trash. If that fails, the move is rolled back.
 */
function enqueueChatContinueIfDropped(ops: Array<MovePersistOperation>, store: StoreContextModel, item: Item): boolean {
  const user = store.user.getUserMaybe();
  if (user == null || !isText(item) || !isChatTextItem(asTextItem(item)) || item.origin != null) {
    return false;
  }
  const startParentId = MouseActionState.getMoveRollback()?.find(entry => entry.id == item.id)?.parentId;
  if (item.parentId != user.queriesPageId || startParentId == user.queriesPageId) {
    return false;
  }
  chatOperationHandlesDraggedItem = true;
  setTranscriptMoveInFlight(item.id, true);
  ops.push({
    apply: async () => {
      try {
        await continuePersistedChat(store, item.id, true);
      } catch (e) {
        throw new MoveRejectedError(e instanceof Error ? e.message : "Couldn't continue the chat");
      } finally {
        setTranscriptMoveInFlight(item.id, false);
      }
    },
  });
  return true;
}

function enqueueAddItem(ops: Array<MovePersistOperation>, store: StoreContextModel, item: Item): void {
  const snapshot = cloneItemSnapshot(item);
  ops.push({
    apply: () => server.addItem(snapshot, null).then(() => undefined),
    rollback: () => server.deleteItem(snapshot.id),
  });
}

function enqueueDeleteItem(
  ops: Array<MovePersistOperation>,
  store: StoreContextModel,
  id: string,
  rollbackSnapshot?: Item | null,
): void {
  ops.push({
    apply: () => server.deleteItem(id),
    rollback: rollbackSnapshot == null
      ? undefined
      : () => server.addItem(cloneItemSnapshot(rollbackSnapshot), null).then(() => undefined),
  });
}

function enqueuePersistMovedItems(
  ops: Array<MovePersistOperation>,
  store: StoreContextModel,
  defaultIds: string[],
  iconMoveDestinationVe?: VisualElement | null,
): void {
  const group = MouseActionState.getGroupMoveItems();
  const ids = group && group.length > 0
    ? group.map(g => g.veid.linkIdMaybe ? g.veid.linkIdMaybe : g.veid.itemId)
    : defaultIds;

  for (const id of ids) {
    const item = itemState.get(id);
    if (item != null) {
      enqueueUpdateItem(ops, store, item, null, iconMoveDestinationVe);
    }
  }
}

function captureMoveRollbackContext(rollbackExtras: (() => void) | null = null): MoveRollbackContext {
  const activeElementPath = MouseActionState.getActiveElementPath();
  const activeTreeItemServerCleanupHandledByOps =
    MouseActionState.getTextDocumentMaterializeMove() != null ||
    MouseActionState.getItemCopyMove() != null ||
    chatOperationHandlesDraggedItem;
  chatOperationHandlesDraggedItem = false;
  return {
    snapshot: (MouseActionState.getMoveRollback() ?? []).map(entry => ({
      ...entry,
      ordering: new Uint8Array(entry.ordering),
      spatialPositionGr: { ...entry.spatialPositionGr },
    })),
    pendingCopyIds: itemCopyMovePendingIds(MouseActionState.getItemCopyMove()),
    activeTreeItemId: activeElementPath != null
      ? (() => {
        const veid = VeFns.veidFromPath(activeElementPath);
        return veid.linkIdMaybe ?? veid.itemId;
      })()
      : null,
    newPlaceholderItemId: MouseActionState.getNewPlaceholderItem()?.id ?? null,
    rollbackExtras,
    activeTreeItemServerCleanupHandledByOps,
  };
}

function captureMoveFinalizeContext(): MoveFinalizeContext {
  const startCompositeItemIds = new Set<string>();
  const startCompositeItem = MouseActionState.getStartCompositeItem();
  if (startCompositeItem != null) {
    startCompositeItemIds.add(startCompositeItem.id);
  }
  for (const entry of MouseActionState.getMoveRollback() ?? []) {
    if (entry.relationshipToParent != RelationshipToParent.Child) {
      continue;
    }
    const parent = itemState.get(entry.parentId);
    if (parent != null && isComposite(parent)) {
      startCompositeItemIds.add(parent.id);
    }
  }

  return {
    startAttachmentsItemId: MouseActionState.getStartAttachmentsItem()?.id ?? null,
    startCompositeItemIds: [...startCompositeItemIds],
    newPlaceholderItemId: MouseActionState.getNewPlaceholderItem()?.id ?? null,
  };
}

function rollbackMove(store: StoreContextModel, context: MoveRollbackContext, deleteCreatedTreeItemOnServer: boolean = true): void {
  const rollbackIds = new Set(context.snapshot.map(entry => entry.id));
  for (const id of [...context.pendingCopyIds].reverse()) {
    if (itemState.get(id) != null) {
      itemState.delete(id);
    }
  }
  if (context.activeTreeItemId != null && !rollbackIds.has(context.activeTreeItemId) && itemState.get(context.activeTreeItemId) != null) {
    itemState.delete(context.activeTreeItemId);
    if (deleteCreatedTreeItemOnServer) {
      void server.deleteItem(context.activeTreeItemId).catch((error) => {
        console.error("Rollback cleanup failed while deleting dragged item:", error);
      });
    }
  }

  if (context.newPlaceholderItemId != null && itemState.get(context.newPlaceholderItemId) != null) {
    itemState.delete(context.newPlaceholderItemId);
  }

  const parentsToSort = new Set<string>();
  for (const entry of context.snapshot) {
    // A chat whose persist never ran, because the drop or an earlier operation failed, is drawn as a query again.
    setChatPersistPreview(entry.id, null);
    const itemMaybe = itemState.get(entry.id);
    if (!itemMaybe || !isPositionalItem(itemMaybe)) { continue; }
    const item = asPositionalItem(itemMaybe);
    parentsToSort.add(item.parentId);
    parentsToSort.add(entry.parentId);

    item.spatialPositionGr = { ...entry.spatialPositionGr };
    item.dateTime = entry.dateTime;
    item.endDateTime = entry.endDateTime;
    if (entry.rollbackFlags != null && isNote(item)) {
      asNoteItem(item).flags = entry.rollbackFlags;
    } else if (entry.rollbackFlags != null && isFile(item)) {
      asFileItem(item).flags = entry.rollbackFlags;
    } else if (entry.rollbackFlags != null && isText(item)) {
      asTextItem(item).flags = entry.rollbackFlags;
    } else if (entry.rollbackFlags != null && isPassword(item)) {
      asPasswordItem(item).flags = entry.rollbackFlags;
    }

    // Reattaching can immediately sort a table by its fields. It must already see the original name.
    item.field = entry.field;
    if (item.parentId != entry.parentId || item.relationshipToParent != entry.relationshipToParent) {
      itemState.moveToNewParent(item, entry.parentId, entry.relationshipToParent, new Uint8Array(entry.ordering));
    } else {
      item.ordering = new Uint8Array(entry.ordering);
    }
    item.groupId = entry.groupId;
    item.pinnedTo = entry.pinnedTo;
  }

  for (const parentId of parentsToSort) {
    const parent = itemState.get(parentId);
    if (!parent) { continue; }
    if (isContainer(parent)) {
      itemState.sortChildren(parentId);
    }
    if (isAttachmentsItem(parent)) {
      itemState.sortAttachments(parentId);
    }
  }
}

function restorePositionalItemSnapshot(snapshot: PositionalItem): void {
  const itemMaybe = itemState.get(snapshot.id);
  if (itemMaybe == null) {
    itemState.add(cloneItemSnapshot(snapshot));
    return;
  }
  if (!isPositionalItem(itemMaybe)) {
    return;
  }

  const item = asPositionalItem(itemMaybe);
  const currentParentId = item.parentId;
  item.spatialPositionGr = { ...snapshot.spatialPositionGr };
  item.dateTime = snapshot.dateTime;
  item.endDateTime = snapshot.endDateTime;

  if (item.parentId != snapshot.parentId || item.relationshipToParent != snapshot.relationshipToParent) {
    itemState.moveToNewParent(item, snapshot.parentId, snapshot.relationshipToParent, new Uint8Array(snapshot.ordering));
  } else {
    item.ordering = new Uint8Array(snapshot.ordering);
  }
  item.field = snapshot.field;
  item.pinnedTo = snapshot.pinnedTo;

  if (snapshot.relationshipToParent == RelationshipToParent.Child) {
    itemState.sortChildren(snapshot.parentId);
    if (currentParentId != snapshot.parentId) {
      const prevParent = itemState.get(currentParentId);
      if (prevParent != null && isContainer(prevParent)) {
        itemState.sortChildren(currentParentId);
      }
    }
  } else if (snapshot.relationshipToParent == RelationshipToParent.Attachment) {
    itemState.sortAttachments(snapshot.parentId);
    if (currentParentId != snapshot.parentId) {
      const prevParent = itemState.get(currentParentId);
      if (prevParent != null && isAttachmentsItem(prevParent)) {
        itemState.sortAttachments(currentParentId);
      }
    }
  }
}

function restoreDeletedItemSnapshot(snapshot: Item): void {
  if (itemState.get(snapshot.id) != null) {
    return;
  }
  itemState.add(cloneItemSnapshot(snapshot));
}

function deleteCreatedItemIfPresent(id: string): void {
  if (itemState.get(id) != null) {
    itemState.delete(id);
  }
}

function placeholderRollbackSnapshotMaybe(placeholder: Item): Item | null {
  const newPlaceholderId = MouseActionState.getNewPlaceholderItem()?.id ?? null;
  if (placeholder.id == newPlaceholderId) {
    return null;
  }
  return cloneItemSnapshot(placeholder);
}

function rollbackInvalidMove(store: StoreContextModel): void {
  clearMoveOverState(store);
  rollbackMove(
    store,
    captureMoveRollbackContext(),
    MouseActionState.getTextDocumentMaterializeMove() == null && MouseActionState.getItemCopyMove() == null,
  );
  MouseActionState.setNewPlaceholderItem(null);
  MouseActionState.setStartAttachmentsItem(null);
  MouseActionState.setMoveRollback(null);
  MouseActionState.setItemCopyMove(null);
}

function buildCleanupPersistedPlaceholderOperations(
  ops: Array<MovePersistOperation>,
  store: StoreContextModel,
  finalizeContext: MoveFinalizeContext,
): void {
  const parentId = finalizeContext.startAttachmentsItemId;
  if (parentId == null) {
    return;
  }

  const newPlaceholderItem = finalizeContext.newPlaceholderItemId != null
    ? itemState.get(finalizeContext.newPlaceholderItemId)
    : null;
  if (newPlaceholderItem != null) {
    const snapshot = cloneItemSnapshot(newPlaceholderItem);
    ops.push({
      apply: () => server.addItem(snapshot, null).then(() => undefined),
      rollback: async () => {
        await server.deleteItem(snapshot.id);
      },
    });
  }

  const placeholderParent = itemState.getAsAttachmentsItem(parentId);
  if (placeholderParent == null) {
    return;
  }

  const placeholderSnapshotsToDelete: Array<Item> = [];
  for (let i = placeholderParent.computed_attachments.length - 1; i >= 0; --i) {
    const attachmentId = placeholderParent.computed_attachments[i];
    const attachment = itemState.get(attachmentId);
    if (attachment == null) { panic("buildCleanupPersistedPlaceholderOperations: no attachment."); }
    if (attachment.field) { continue; }
    if (!isPlaceholder(attachment)) {
      break;
    }
    placeholderSnapshotsToDelete.push(cloneItemSnapshot(attachment));
  }

  for (const placeholderSnapshot of placeholderSnapshotsToDelete) {
    ops.push({
      apply: async () => {
        await server.deleteItem(placeholderSnapshot.id);
        if (itemState.get(placeholderSnapshot.id) != null) {
          itemState.delete(placeholderSnapshot.id);
        }
      },
      rollback: async () => {
        restoreDeletedItemSnapshot(placeholderSnapshot);
        await server.addItem(cloneItemSnapshot(placeholderSnapshot), null).then(() => undefined);
      },
    });
  }
}

function buildCleanupCollapsedCompositeOperations(
  ops: Array<MovePersistOperation>,
  store: StoreContextModel,
  finalizeContext: MoveFinalizeContext,
): void {
  for (const compositeId of finalizeContext.startCompositeItemIds) {
    buildCleanupCollapsedCompositeOperation(ops, store, compositeId);
  }
}

function buildCleanupCollapsedCompositeOperation(
  ops: Array<MovePersistOperation>,
  store: StoreContextModel,
  compositeId: string,
): void {
  const compositeItemMaybe = itemState.get(compositeId);
  if (compositeItemMaybe == null || !isComposite(compositeItemMaybe)) {
    return;
  }

  const compositeItem = asCompositeItem(compositeItemMaybe);
  const compositeItemParent = itemState.getAsContainerItem(compositeItem.parentId);
  if (compositeItemParent == null) {
    return;
  }

  if (compositeItem.computed_children.length == 0) {
    const compositeSnapshot = cloneItemSnapshot(compositeItem);
    ops.push({
      apply: async () => {
        const deletedLocally = itemState.get(compositeItem.id) != null;
        if (deletedLocally) {
          itemState.delete(compositeItem.id);
          requestArrange(store, "mouse-up-cleanup-empty-composite-local");
        }
        try {
          await server.deleteItem(compositeItem.id);
        } catch (error) {
          if (deletedLocally && itemState.get(compositeSnapshot.id) == null) {
            const compositeRestore = asCompositeItem(cloneItemSnapshot(compositeSnapshot));
            compositeRestore.computed_children = [];
            itemState.add(compositeRestore);
          }
          throw error;
        }
      },
      rollback: async () => {
        if (itemState.get(compositeSnapshot.id) == null) {
          const compositeRestore = asCompositeItem(cloneItemSnapshot(compositeSnapshot));
          compositeRestore.computed_children = [];
          itemState.add(compositeRestore);
        }
        await server.addItem(cloneItemSnapshot(compositeSnapshot), null).then(() => undefined);
      },
    });
    return;
  }

  if (CompositeFns.showTitle(compositeItem)) {
    return;
  }

  if (compositeItem.computed_children.length != 1) {
    return;
  }

  const child = itemState.get(compositeItem.computed_children[0]);
  if (child == null || !isPositionalItem(child)) {
    return;
  }

  const compositeSnapshot = cloneItemSnapshot(compositeItem);
  const childOriginalSnapshot = asPositionalItem(cloneItemSnapshot(child));
  const childSnapshot = asPositionalItem(cloneItemSnapshot(child));
  childSnapshot.parentId = compositeItem.parentId;
  childSnapshot.spatialPositionGr = { ...compositeItem.spatialPositionGr };
  childSnapshot.ordering = new Uint8Array(compositeItem.ordering);
  childSnapshot.pinnedTo = compositeItem.pinnedTo;
  ops.push({
    apply: async () => {
      await serverOrRemote.updateItem(childSnapshot);
      await server.deleteItem(compositeItem.id);
      asPositionalItem(child).spatialPositionGr = { ...compositeItem.spatialPositionGr };
      if (child.parentId != compositeItem.parentId || child.relationshipToParent != RelationshipToParent.Child) {
        itemState.moveToNewParent(child, compositeItem.parentId, RelationshipToParent.Child, new Uint8Array(compositeItem.ordering));
        child.pinnedTo = compositeItem.pinnedTo;
        itemState.sortChildren(compositeItemParent.id);
      } else {
        child.ordering = new Uint8Array(compositeItem.ordering);
        child.pinnedTo = compositeItem.pinnedTo;
        if (!compositeItemParent.computed_children.includes(child.id)) {
          compositeItemParent.computed_children.push(child.id);
        }
        itemState.sortChildren(compositeItemParent.id);
      }
      compositeItem.computed_children = compositeItem.computed_children.filter(childId => childId != child.id);
      itemState.delete(compositeItem.id);
    },
    rollback: async () => {
      if (itemState.get(compositeSnapshot.id) == null) {
        const compositeRestore = asCompositeItem(cloneItemSnapshot(compositeSnapshot));
        compositeRestore.computed_children = [];
        itemState.add(compositeRestore);
      }
      restorePositionalItemSnapshot(childOriginalSnapshot);
      await server.addItem(cloneItemSnapshot(compositeSnapshot), null).then(() => undefined);
      await serverOrRemote.updateItem(cloneItemSnapshot(childOriginalSnapshot));
    },
  });
}

function buildFinalizeMoveOperations(
  store: StoreContextModel,
  finalizeContext: MoveFinalizeContext,
): Array<MovePersistOperation> {
  const ops: Array<MovePersistOperation> = [];
  buildCleanupPersistedPlaceholderOperations(ops, store, finalizeContext);
  buildCleanupCollapsedCompositeOperations(ops, store, finalizeContext);
  return ops;
}

function describeRollbackError(error: unknown): string {
  if (error instanceof Error) {
    return error.message;
  }
  if (typeof error == "string") {
    return error;
  }
  return String(error);
}

function panicCatastrophicMoveRollback(
  store: StoreContextModel,
  originalError: unknown,
  rollbackFailures: Array<string>,
): never {
  const firstFailure = rollbackFailures[0] ?? "unknown rollback failure";
  const extraFailureCount = Math.max(rollbackFailures.length - 1, 0);
  const failureSummary = extraFailureCount > 0
    ? `${firstFailure} (+${extraFailureCount} more)`
    : firstFailure;
  const panicMessage = `Move rollback failed after a server mutation partially succeeded. Restart required. ${failureSummary}`;
  console.error("Catastrophic move rollback failure.", { originalError, rollbackFailures });
  store.overlay.toolbarTransientMessage.set(null);
  store.overlay.isPanicked.set(true);
  panic(panicMessage);
}

async function rollbackAppliedOperations(appliedOps: Array<MovePersistOperation>): Promise<Array<string>> {
  const failures: Array<string> = [];
  for (let i = appliedOps.length - 1; i >= 0; --i) {
    const rollback = appliedOps[i].rollback;
    if (!rollback) {
      continue;
    }
    try {
      await rollback();
    } catch (error) {
      console.error("Move rollback operation failed.", error);
      failures.push(`rollback operation ${i + 1}: ${describeRollbackError(error)}`);
    }
  }
  return failures;
}

async function rollbackMoveServerState(
  store: StoreContextModel,
  rollbackContext: MoveRollbackContext,
): Promise<Array<string>> {
  const failures: Array<string> = [];
  if (
    rollbackContext.activeTreeItemId != null &&
    !rollbackContext.activeTreeItemServerCleanupHandledByOps &&
    itemState.get(rollbackContext.activeTreeItemId) == null
  ) {
    try {
      await server.deleteItem(rollbackContext.activeTreeItemId);
    } catch (error) {
      console.error("Rollback failed while deleting created dragged item on server.", error);
      failures.push(`delete created dragged item '${rollbackContext.activeTreeItemId}': ${describeRollbackError(error)}`);
    }
  }

  for (const entry of rollbackContext.snapshot) {
    const item = itemState.get(entry.id);
    // A client-only item was never sent (see enqueueUpdateItem).
    if (item == null || item.clientOnly === true) {
      continue;
    }
    try {
      await serverOrRemote.updateItem(cloneItemSnapshot(item));
    } catch (error) {
      console.error(`Rollback failed while restoring item '${entry.id}' on the server.`, error);
      failures.push(`restore item '${entry.id}' on server: ${describeRollbackError(error)}`);
    }
  }
  return failures;
}

async function commitMoveOperations(
  store: StoreContextModel,
  ops: Array<MovePersistOperation>,
  rollbackContext: MoveRollbackContext,
  postCommitArrangeReason: string,
): Promise<void> {
  const appliedOps: Array<MovePersistOperation> = [];
  try {
    for (const op of ops) {
      await op.apply();
      appliedOps.push(op);
    }
    // Finalize operations can mutate local state asynchronously after the
    // immediate mouse-up arrange has already completed.
    requestArrange(store, postCommitArrangeReason);
  } catch (error) {
    console.error("Move commit failed; rolling back local state.", error);
    const rollbackFailures = await rollbackAppliedOperations(appliedOps);
    try {
      rollbackMove(store, rollbackContext, false);
    } catch (rollbackError) {
      console.error("Local move rollback failed.", rollbackError);
      rollbackFailures.push(`restore local move state: ${describeRollbackError(rollbackError)}`);
    }
    try {
      rollbackContext.rollbackExtras?.();
    } catch (rollbackError) {
      console.error("Local rollback extras failed.", rollbackError);
      rollbackFailures.push(`restore local move side effects: ${describeRollbackError(rollbackError)}`);
    }
    rollbackFailures.push(...await rollbackMoveServerState(store, rollbackContext));
    if (rollbackFailures.length > 0) {
      panicCatastrophicMoveRollback(store, error, rollbackFailures);
    }
    showMoveDropRejectedMessage(
      store,
      error instanceof MoveRejectedError ? error.message : "Couldn't save move. Restored original location.",
    );
    arrangeNow(store, "mouse-up-rollback-server-failure");
    return;
  }
}

// Check the drop view itself. The same page can also be open elsewhere, e.g. in a popup.
function interactiveSelectionTarget(target: VisualElement): boolean {
  return !!(target.flags & VisualElementFlags.ShowChildren) && !(target.flags & VisualElementFlags.Preview) &&
    (veFlagIsRoot(target.flags) || isTable(target.displayItem));
}

// A selection can follow a move only if it stays together in a view where another drag can move it.
function moveSelectionToTarget(
  store: StoreContextModel,
  rollback: MoveRollbackContext,
  target: VisualElement | undefined,
): VisualElementPath | null {
  const selected = store.overlay.selectedVeids.get();
  if (selected.length == 0) { return null; }
  const byId = new Map(selected.map(veid => [veid.linkIdMaybe ?? veid.itemId, veid]));
  const movedToNewParent = rollback.snapshot.some(entry => {
    if (!byId.has(entry.id)) { return false; }
    const item = itemState.get(entry.id);
    return item == null || item.parentId != entry.parentId || item.relationshipToParent != entry.relationshipToParent;
  });
  if (!movedToNewParent) { return null; }
  if (!target || !interactiveSelectionTarget(target)) {
    store.overlay.selectedVeids.set([]);
    return null;
  }

  // An insertion into an expanded list or table can land in a nested container. Its rows are still
  // drawn in the outer view, but the next drag takes its items from their actual parent.
  const first = VeFns.treeItemFromVeid(selected[0]);
  const parent = first?.relationshipToParent == RelationshipToParent.Child ? itemState.getAsContainerItem(first.parentId) : null;
  const together = parent && selected.every(veid => {
    const item = VeFns.treeItemFromVeid(veid);
    return item?.parentId == parent.id && item.relationshipToParent == RelationshipToParent.Child;
  });
  if (!together || !canDragSelectionFrom(parent)) {
    store.overlay.selectedVeids.set([]);
    return null;
  }

  // Row drags use selection order. Follow the destination order, even if the source was a spatial
  // marquee or the destination sorts its rows. A fresh array also resets the old shift-click anchor.
  const previousRoot = store.overlay.selectionRootPath.get();
  const path = VeFns.veToPath(target);
  const next = isTableView(target) || isListPageVisualElement(target)
    ? parent.computed_children.filter(id => byId.has(id)).map(id => byId.get(id)!)
    : [...selected];
  if (next.length != selected.length) {
    store.overlay.selectedVeids.set([]);
    return null;
  }
  store.overlay.selectionRootPath.set(path);
  store.overlay.selectedVeids.set(next);

  const rollbackExtras = rollback.rollbackExtras;
  rollback.rollbackExtras = () => {
    rollbackExtras?.();
    // A later click or drag supersedes this selection while the save is in flight.
    if (store.overlay.selectedVeids.get() !== next) { return; }
    store.overlay.selectionRootPath.set(previousRoot);
    store.overlay.selectedVeids.set(selected);
  };
  return path;
}

// The destination can disappear or hide rows (e.g. a date filter on a list). Only check after
// arranging without the drag, since moving items may have been drawn in a separate stack.
function selectionShownAtTarget(store: StoreContextModel, path: VisualElementPath): boolean {
  const selected = store.overlay.selectedVeids.get();
  if (selected.length == 0) { return true; }
  const view = VesCache.current.readNode(path);
  if (!view || !interactiveSelectionTarget(view)) { return false; }
  if (isTableView(view)) {
    // Tables only arrange rows in the viewport. Offscreen rows in an expanded container still count.
    if (VeFns.treeItemFromVeid(selected[0])?.parentId == view.displayItem.id) { return true; }
    const rows = new Set(TableFns.tableVisibleRows(store, view).map(row => row.item.id));
    return selected.every(veid => rows.has(veid.linkIdMaybe ?? veid.itemId));
  }
  return selected.every(veid => VesCache.current.readNode(VeFns.addVeidToPath(veid, path)) != null);
}

function scheduleMoveCommit(
  store: StoreContextModel,
  ops: Array<MovePersistOperation>,
  arrangeReason: string,
  options?: MoveCommitOptions,
): void {
  const rollbackContext = captureMoveRollbackContext(options?.rollbackExtras ?? null);
  const finalizeContext = captureMoveFinalizeContext();
  const finalOps = [...ops, ...buildFinalizeMoveOperations(store, finalizeContext)];
  const selectionPath = moveSelectionToTarget(store, rollbackContext, options?.selectionTarget);
  MouseActionState.set(null);
  arrangeNow(store, arrangeReason);
  if (selectionPath != null && !selectionShownAtTarget(store, selectionPath)) {
    store.overlay.selectedVeids.set([]);
    arrangeNow(store, "mouse-up-clear-hidden-selection");
  }
  // A group drop saves one item at a time. A recipe usage check must wait through the gaps
  // between those writes and through any rollback of a partially saved move.
  void trackLocalMutationGroup(commitMoveOperations(store, finalOps, rollbackContext, `${arrangeReason}-post-commit`));
}

function movingIgnoreIds(activeVisualElement: VisualElement): Array<string> {
  return movingHitIgnoreIds(activeVisualElement, MouseActionState.getGroupMoveItems());
}

/**
 * Returns a message explaining why the current drop target is rejected, or null if the drop is allowed.
 */
function currentDropTargetRejectionMessage(store: StoreContextModel): string | null {
  const activeVisualElement = MouseActionState.getActiveVisualElement();
  if (!activeVisualElement) {
    return null;
  }

  const textDocumentMaterializeMove = MouseActionState.getTextDocumentMaterializeMove() != null;
  const itemCopyMove = MouseActionState.getItemCopyMove() != null;
  if (textDocumentMaterializeMove &&
    (MouseActionState.getMoveOverAttachHitboxPath() != null || MouseActionState.getMoveOverAttachCompositePath() != null)) {
    return CANT_DROP_HERE_MESSAGE;
  }

  if (itemCopyMove) {
    const attachmentTarget =
      MouseActionState.readMoveOverAttachHitbox() ??
      MouseActionState.readMoveOverAttachComposite();
    if (attachmentTarget != null) {
      return attachmentTarget.displayItem.origin != null || !itemCanEdit(VeFns.treeItem(attachmentTarget))
        ? CANT_DROP_HERE_MESSAGE
        : null;
    }
  }

  const ignoreIds = movingIgnoreIds(activeVisualElement);
  const hitInfo = HitInfoFns.hitForDrop(
    store,
    CursorEventState.getLatestDesktopPx(store),
    ignoreIds,
    MouseActionState.usesEmbeddedInteractiveHitTesting(),
    false,
    true,
  );
  const resolvedTarget = resolveInternalMoveTarget(hitInfo, ignoreIds);
  if (moveTargetWouldCreateRelationshipCycle(hitInfo, resolvedTarget, activeVisualElement, MouseActionState.getGroupMoveItems())) {
    return "Can't drop an item inside itself";
  }
  if (resolvedTarget.validity != "valid" ||
    (resolvedTarget.onRowIcon && !itemCanEditChildren(resolvedTarget.hoverContainerVe.displayItem))) {
    return CANT_DROP_HERE_MESSAGE;
  }
  const chatRejection = chatDropRejectionMessage(store, resolvedTarget.hoverContainerVe);
  if (chatRejection != null) {
    return chatRejection;
  }

  if (textDocumentMaterializeMove || itemCopyMove) {
    return resolvedTarget.hoverContainerVe.displayItem.origin != null ||
      !isContainer(resolvedTarget.hoverContainerVe.displayItem) ||
      !itemCanEditChildren(resolvedTarget.hoverContainerVe.displayItem)
      ? CANT_DROP_HERE_MESSAGE
      : null;
  }

  return null;
}

/**
 * An earlier chat can't be reordered in the Queries page, attached to an item or dropped on another server's page.
 * Dropped into the trash it is deleted; dropped anywhere else it is persisted (`enqueueChatPersistIfDropped`). A
 * chat in the trash can only go back to the Queries page.
 */
function chatDropRejectionMessage(store: StoreContextModel, targetVe: VisualElement): string | null {
  const user = store.user.getUserMaybe();
  if (user == null) {
    return null;
  }
  const attaching = MouseActionState.getMoveOverAttachHitboxPath() != null ||
    MouseActionState.getMoveOverAttachCompositePath() != null;
  const targetId = targetVe.displayItem.id;
  // The drag reparents items as it goes, so where each item started is in the rollback snapshot.
  for (const entry of MouseActionState.getMoveRollback() ?? []) {
    const item = itemState.get(entry.id);
    if (item == null || !isQueryItem(item)) {
      continue;
    }
    if (entry.parentId == user.queriesPageId) {
      if (attaching) {
        return "A chat can't be attached to an item";
      }
      if (targetId == user.queriesPageId) {
        return "Earlier chats are kept newest first, so a chat can't be reordered";
      }
      if (targetVe.displayItem.origin != null) {
        return "A chat can't be kept on another server";
      }
    }
    if (entry.parentId == user.trashPageId &&
      (attaching || (targetId != user.queriesPageId && targetId != user.trashPageId))) {
      return "A chat can only be restored to the Queries page";
    }
  }
  return null;
}

function calendarDropDateTime(store: StoreContextModel, calendarPageVe: VisualElement, activeItem: PositionalItem): number {
  const path = VeFns.veToPath(calendarPageVe);
  const targetInfo = store.movingItemTargetCalendarInfo.get();
  if (targetInfo != null && targetInfo.pageItemId == calendarPageVe.displayItem.id) {
    const position = decodeCalendarCombinedIndex(targetInfo.combinedIndex);
    return calculateCalendarDateTimeForPosition(
      { ...position, year: targetInfo.year },
      calendarPageVe,
      store,
      activeItem.dateTime,
    );
  }

  const combinedIndex = store.perVe.getMoveOverIndex(path);
  const position = combinedIndex >= 0
    ? decodeCalendarCombinedIndex(combinedIndex)
    : calculateCalendarPosition(CursorEventState.getLatestDesktopPx(store), calendarPageVe, store);
  return calculateCalendarDateTimeForPosition(position, calendarPageVe, store, activeItem.dateTime);
}

function moveCalendarSelectionToDate(
  activeItem: PositionalItem,
  targetDateTime: number,
): { changed: boolean, items: Array<PositionalItem> } {
  const dayOffset = calendarDayDifference(
    calendarDateFromDateTime(activeItem.dateTime),
    calendarDateFromDateTime(targetDateTime),
  );
  const group = MouseActionState.getGroupMoveItems() ?? [];
  const activeIsInGroup = group.some(entry =>
    (entry.veid.linkIdMaybe ?? entry.veid.itemId) == activeItem.id);
  const items = activeIsInGroup
    ? group
      .map(entry => itemState.get(entry.veid.linkIdMaybe ?? entry.veid.itemId))
      .filter((item): item is PositionalItem =>
        item != null && isPositionalItem(item) && item.parentId == activeItem.parentId)
    : [activeItem];

  let changed = false;
  const seen = new Set<string>();
  for (const item of items) {
    if (seen.has(item.id)) { continue; }
    seen.add(item.id);
    const itemTargetDateTime = item.id == activeItem.id
      ? targetDateTime
      : shiftCalendarDateTimeByDays(item.dateTime, dayOffset);
    const movedRange = moveCalendarDateTimeRangeToStart(
      item.dateTime,
      item.endDateTime,
      itemTargetDateTime,
    );
    if (item.dateTime == movedRange.dateTime && item.endDateTime == movedRange.endDateTime) { continue; }
    item.dateTime = movedRange.dateTime;
    item.endDateTime = movedRange.endDateTime;
    changed = true;
  }
  return { changed, items };
}


/**
 * A click (not a drag, which copies) on the drag handle of a row in a read-only document. As a click on the handle of
 * an editable row enters editing, it puts the caret in the row's text, nearest the click, though the text can't be
 * edited. A row without text (a divider, table or image) is focused, as on an editable page.
 */
function clickReadOnlyDocumentHandleMaybe(store: StoreContextModel, activeVisualElement: VisualElement): boolean {
  if (ReadOnlyDocumentHandlePress.get() != VeFns.veToPath(activeVisualElement)) { return false; }
  const treeItem = VeFns.treeItem(activeVisualElement);
  if (!itemCanCopy(treeItem) || itemCanMove(treeItem) || !isInsideReadOnlyDocumentPage(activeVisualElement)) {
    return false;
  }
  const path = VeFns.veToPath(activeVisualElement);
  const title = isNote(activeVisualElement.displayItem) ? document.getElementById(path + ":title") : null;
  const container = title?.closest("[data-infumap-read-only-document]");
  if (title == null || !(container instanceof HTMLElement)) {
    store.history.setFocus(path);
    arrangeNow(store, "mouse-up-focus-read-only-document-handle");
    return true;
  }
  const offset = closestCaretPositionToClientPx(title, CursorEventState.getLatestClientPx());
  container.focus({ preventScroll: true });
  setCaretPosition(title, offset);
  return true;
}


/**
 * Opens the link a read-only document text selection started on, unless the press became a drag or selected text.
 */
function openReadOnlyDocumentLinkMaybe(store: StoreContextModel, linkPress: ReadOnlyDocumentLinkPress): void {
  const clientPx = CursorEventState.getLatestClientPx();
  if (Math.abs(clientPx.x - linkPress.clientPx.x) > MOUSE_MOVE_AMBIGUOUS_PX ||
      Math.abs(clientPx.y - linkPress.clientPx.y) > MOUSE_MOVE_AMBIGUOUS_PX) {
    return;
  }
  const selection = window.getSelection();
  if (selection != null && !selection.isCollapsed) { return; }
  const noteVe = VesCache.current.readNode(linkPress.notePath);
  if (noteVe == null) { return; }
  ClickState.setLinkWasClicked(linkPress.url);
  NoteFns.handleLinkClick(noteVe, store);
  ClickState.setLinkWasClicked(false);
}


export function mouseUpHandler(store: StoreContextModel): MouseEventActionFlags {
  clearFieldHint(store);
  MouseActionState.setMoveBlockedCursor(false);
  const readOnlyDocumentLinkPress = NativeTextSelectionState.readOnlyDocumentLinkPress();
  NativeTextSelectionState.clear();
  if (readOnlyDocumentLinkPress != null) {
    openReadOnlyDocumentLinkMaybe(store, readOnlyDocumentLinkPress);
  }

  if (document.activeElement!.id.includes("toolbarTitleDiv")) {
    let titleBounds = boundingBoxFromDOMRect(document.activeElement!.getBoundingClientRect())!;
    if (isInside(CursorEventState.getLatestClientPx(), titleBounds)) {
      return MouseEventActionFlags.None;
    }
  }

  store.anItemIsResizing.set(false);
  store.anItemIsMoving.set(false);
  UserSettingsMoveState.set(null);

  // Note: There is no right mouse up handler. Program control flow will exit here in right mouse case.
  // Note: right mouse is handled in mouse_down.ts/mouseRightDownHandler.
  if (MouseActionState.empty()) {
    ReadOnlyDocumentHandlePress.set(null);
    // Allow native controls (sliders, form inputs, etc.) to handle mouseup normally when nothing is being dragged.
    return MouseEventActionFlags.None;
  }

  const activeVisualElementSignal = MouseActionState.getActiveVisualElementSignal();
  if (!activeVisualElementSignal) {
    store.anItemIsResizing.set(false);
    store.anItemIsMoving.set(false);
    return MouseEventActionFlags.PreventDefault;
  }
  const activeVisualElement = activeVisualElementSignal.get();
  const activeItem = asPositionalItem(VeFns.treeItem(activeVisualElement));

  switch (MouseActionState.getAction()) {
    case MouseAction.Moving:
      DoubleClickState.preventDoubleClick();
      mouseUpHandler_moving_groupAware(store, activeItem);
      break;

    case MouseAction.MovingPopup: {
      if (MouseActionState.hitboxTypeIncludes(HitboxFlags.AnchorChild)) {
        DoubleClickState.preventDoubleClick();
        if (isPage(activeVisualElement.displayItem)) {
          PageFns.handleAnchorChildClick(activeVisualElement, store);
        } else if (isImage(activeVisualElement.displayItem)) {
          const imageItem = asImageItem(activeVisualElement.displayItem);
          const parentVe = MouseActionState.readVisualElement(activeVisualElement.parentPath)!;
          const parentPage = asPageItem(parentVe.displayItem);
          ImageFns.handleAnchorChildClick(imageItem, parentPage, store);
          serverOrRemote.updateItem(imageItem);
        }
        break;
      }
      if (MouseActionState.hitboxTypeIncludes(HitboxFlags.AnchorDefault)) {
        DoubleClickState.preventDoubleClick();
        if (isPage(activeVisualElement.displayItem)) {
          PageFns.handleAnchorDefaultClick(activeVisualElement, store);
        } else if (isImage(activeVisualElement.displayItem)) {
          const imageItem = asImageItem(activeVisualElement.displayItem);
          const parentVe = MouseActionState.readVisualElement(activeVisualElement.parentPath)!;
          const parentPage = asPageItem(parentVe.displayItem);
          ImageFns.handleHomeClick(imageItem, parentPage, store, serverOrRemote);
        }
        break;
      }
      DoubleClickState.preventDoubleClick();
      break;
    }

    case MouseAction.Resizing: {
      DoubleClickState.preventDoubleClick();
      const resizeActiveItem = resolveActiveTreeItemForResize(activeVisualElement);
      const xsized = isLink(resizeActiveItem)
        ? MouseActionState.getStartWidthBl()! * GRID_SIZE != asLinkItem(resizeActiveItem).spatialWidthGr
        : MouseActionState.getStartWidthBl()! * GRID_SIZE != asXSizableItem(resizeActiveItem).spatialWidthGr;
      const ysized = isYSizableItem(resizeActiveItem) && MouseActionState.getStartHeightBl()! * GRID_SIZE != asYSizableItem(resizeActiveItem).spatialHeightGr;
      const noteExplicitHeightSized = isNote(resizeActiveItem) && (asNoteItem(resizeActiveItem).flags & NoteFlags.ExplicitHeight) && MouseActionState.getStartHeightBl()! * GRID_SIZE != asNoteItem(resizeActiveItem).spatialHeightGr;
      const linkDisplayHeightPersistCase = isStandInType(resizeActiveItem) && (isYSizableItem(activeVisualElement.displayItem) || isNote(activeVisualElement.displayItem));
      if (xsized || ysized || noteExplicitHeightSized || linkDisplayHeightPersistCase) {
        serverOrRemote.updateItem(itemState.get(resizeActiveItem.id)!);
      }
      for (const groupItem of MouseActionState.getGroupResizeItems() ?? []) {
        const item = itemState.get(groupItem.itemId);
        if (item == null) { continue; }
        const widthGr = isLink(item) ? asLinkItem(item).spatialWidthGr : asXSizableItem(item).spatialWidthGr;
        if (widthGr != groupItem.startWidthGr) {
          serverOrRemote.updateItem(item);
        }
      }
      // mouseActionState.activeVisualElement.update(ve => {
      //   ve.resizingFromBoundsPx = null;
      // });
      break;
    }

    case MouseAction.ResizingPopup: {
      if (activeVisualElement.actualLinkItemMaybe) {
        serverOrRemote.updateItem(itemState.get(activeVisualElement.actualLinkItemMaybe.id)!);
      } else {
        serverOrRemote.updateItem(itemState.get(activeVisualElement.displayItem.id)!);
      }
      DoubleClickState.preventDoubleClick();
      break;
    }

    case MouseAction.ResizingColumn:
      DoubleClickState.preventDoubleClick();
      const hitMeta = MouseActionState.getHitMeta()!;
      const widthGr = activeVisualElement.tableBodyViewportBoundsPx != null
        ? asPageItem(activeVisualElement.displayItem).tableColumns[hitMeta.colNum!].widthGr
        : activeVisualElement.linkItemMaybe == null
        ? asTableItem(activeItem).tableColumns[hitMeta.colNum!].widthGr
        : asTableItem(activeVisualElement.displayItem).tableColumns[hitMeta.colNum!].widthGr;
      // Column resize is allowed on read-only tables, but only as a local view change.
      if (MouseActionState.getStartWidthBl()! * GRID_SIZE != widthGr && itemCanEdit(activeVisualElement.displayItem)) {
        serverOrRemote.updateItem(itemState.get(activeVisualElement.displayItem.id)!);
      }
      break;

    case MouseAction.ResizingDock:
      if (store.getCurrentDockWidthPx() == 0) {
        store.dockVisible.set(false);
        store.setDockWidthPx(MouseActionState.getStartWidthBl()! * NATURAL_BLOCK_SIZE_PX.w);
      } else {
        store.dockVisible.set(true);
      }
      break;

    case MouseAction.ResizingDockItem:
      DoubleClickState.preventDoubleClick();
      if (MouseActionState.getStartViewportBoundsPx()!.h != activeVisualElement.viewportBoundsPx!.h) {
        serverOrRemote.updateItem(itemState.get(activeVisualElement.displayItem.id)!);
      }
      break;

    case MouseAction.ResizingListPageColumn:
      const newWidthGr = asPageItem(activeVisualElement.displayItem).listWidthGr;
      if (MouseActionState.getStartWidthBl()! * GRID_SIZE != newWidthGr) {
        serverOrRemote.updateItem(itemState.get(activeVisualElement.displayItem.id)!);
      }
      break;

    case MouseAction.ResizingCalendarMonth:
      document.body.style.cursor = "";
      mouseMove_handleNoButtonDown(store, store.user.getUserMaybe() != null);
      DoubleClickState.preventDoubleClick();
      break;

    case MouseAction.ResizingCalendarRange: {
      const resizeState = MouseActionState.getCalendarRangeResize();
      const item = resizeState == null ? null : itemState.get(resizeState.itemId);
      if (resizeState != null && item != null && item.endDateTime != resizeState.originalEndDateTime) {
        serverOrRemote.updateItem(item);
      }
      document.body.style.cursor = "";
      mouseMove_handleNoButtonDown(store, store.user.getUserMaybe() != null);
      DoubleClickState.preventDoubleClick();
      break;
    }

    case MouseAction.Selecting:
      handleSelectionMouseUp(store);
      break;

    case MouseAction.Ambiguous:
      {
        const selectionClick = MouseActionState.getSelectionClick();
        const applied = selectionClick != null && (isCollectionClick(selectionClick)
          ? applyCollectionClick(store, activeVisualElement)
          : applySelectionClick(store, activeVisualElement, selectionClick));
        if (applied) {
          DoubleClickState.preventDoubleClick();
          break;
        }
      }

      {
        const sel = store.overlay.selectedVeids.get();
        if (sel && sel.length > 0) {
          const clickedVeid = VeFns.veidFromVe(activeVisualElement);
          const clickedIsSelected = sel.some(v => v.itemId === clickedVeid.itemId && v.linkIdMaybe === clickedVeid.linkIdMaybe);
          if (clickedIsSelected) {
            store.overlay.selectedVeids.set([]);
            arrangeNow(store, "mouse-up-clear-multi-selection");
          }
        }
      }

      if (navigateToSearchResultClickMaybe(store, activeVisualElement)) {
        DoubleClickState.preventDoubleClick();

      } else if (MouseActionState.getHitMeta()?.queryChatTurnMarkdown) {
        DoubleClickState.preventDoubleClick();
        openQueryChatTurnMarkdownPopup(store, activeVisualElement);

      } else if (clickReadOnlyDocumentHandleMaybe(store, activeVisualElement)) {
        DoubleClickState.preventDoubleClick();

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.AnchorChild)) {
        DoubleClickState.preventDoubleClick();
        if (isPage(activeVisualElement.displayItem)) {
          PageFns.handleAnchorChildClick(activeVisualElement, store);
        } else if (isImage(activeVisualElement.displayItem)) {
          const imageItem = asImageItem(activeVisualElement.displayItem);
          const parentVe = MouseActionState.readVisualElement(activeVisualElement.parentPath)!;
          const parentPage = asPageItem(parentVe.displayItem);
          ImageFns.handleAnchorChildClick(imageItem, parentPage, store);
          serverOrRemote.updateItem(imageItem);
        }

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.AnchorDefault)) {
        DoubleClickState.preventDoubleClick();
        if (isPage(activeVisualElement.displayItem)) {
          PageFns.handleAnchorDefaultClick(activeVisualElement, store);
        } else if (isImage(activeVisualElement.displayItem)) {
          const imageItem = asImageItem(activeVisualElement.displayItem);
          const parentVe = MouseActionState.readVisualElement(activeVisualElement.parentPath)!;
          const parentPage = asPageItem(parentVe.displayItem);
          ImageFns.handleHomeClick(imageItem, parentPage, store, serverOrRemote);
        }

      } else if (isLink(activeVisualElement.displayItem) &&
        asLinkItem(activeVisualElement.displayItem).linkRequiresRemoteLogin &&
        !MouseActionState.hitboxTypeIncludes(HitboxFlags.TriangleLinkSettings)) {
        DoubleClickState.preventDoubleClick();
        const linkItem = asLinkItem(activeVisualElement.displayItem);
        const linkFocusPath = VeFns.addVeidToPath(
          { itemId: linkItem.id, linkIdMaybe: null },
          activeVisualElement.parentPath!
        );
        store.overlay.remoteLoginInfo.set({
          host: linkItem.linkRequiresRemoteLogin!,
          linkId: linkItem.id,
          linkPath: linkFocusPath,
        });

      } else if (isLink(activeVisualElement.displayItem) &&
        !MouseActionState.hitboxTypeIncludes(HitboxFlags.TriangleLinkSettings) &&
        ClickState.getLinkWasClicked()) {
        const linkItem = asLinkItem(activeVisualElement.displayItem);
        const linkFocusPath = VeFns.addVeidToPath(
          { itemId: linkItem.id, linkIdMaybe: null },
          activeVisualElement.parentPath!
        );
        store.history.setFocus(linkFocusPath);
        arrangeNow(store, "mouse-up-focus-link");

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.TriangleLinkSettings) &&
        isWork(activeVisualElement.actualLinkItemMaybe ?? activeVisualElement.linkItemMaybe)) {
        // A work item drawn as its answer: there's no visual element of the work item alone to focus, as there is of a
        // link, so focus the one drawn (its toolbar is the work item's) and open the work item's dialog from there.
        DoubleClickState.preventDoubleClick();
        store.history.setFocus(MouseActionState.getActiveElementPath()!);
        arrangeNow(store, "mouse-up-work-triangle");
        setTimeout(() => openWorkItemEditor(store), 0);

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.TriangleLinkSettings)) {
        // The path link id may be synthetic (e.g. POPUP_LINK_UID for popups), which is not in itemState,
        // so prefer the actual link item.
        const linkId = activeVisualElement.actualLinkItemMaybe?.id ??
          VeFns.veidFromPath(MouseActionState.getActiveElementPath()!).linkIdMaybe!;
        const focusPath = VeFns.addVeidToPath(
          { itemId: linkId, linkIdMaybe: null },
          VeFns.parentPath(MouseActionState.getActiveElementPath()!)
        );
        store.history.setFocus(focusPath);
        arrangeNow(store, "mouse-up-focus-link-triangle");

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.Settings) && isWork(activeVisualElement.displayItem)) {
        DoubleClickState.preventDoubleClick();
        // Focus the item even in a list, where clicking its text normally focuses the list instead.
        WorkFns.handleClick(activeVisualElement, store, true);
        openWorkItemEditor(store, CursorEventState.getLatestClientPx().x);

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.OpenPopup)) {
        DoubleClickState.preventDoubleClick();
        ItemFns.handleOpenPopupClick(activeVisualElement, store, false, MouseActionState.getStartPx()!);

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.OpenAttachment)) {
        DoubleClickState.preventDoubleClick();
        ItemFns.handleOpenPopupClick(activeVisualElement, store, true, MouseActionState.getStartPx()!);

      } else if (ClickState.getLinkWasClicked()) {
        if (isPage(activeVisualElement.displayItem) ||
          isNote(activeVisualElement.displayItem) ||
          isImage(activeVisualElement.displayItem) ||
          isFile(activeVisualElement.displayItem) ||
          isText(activeVisualElement.displayItem)) {
          ItemFns.handleLinkClick(activeVisualElement, store);
        } else {
          ItemFns.handleClick(activeVisualElementSignal, MouseActionState.getHitMeta(), MouseActionState.getHitboxTypeOnMouseDown(), store);
        }

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.TableColumnContextMenu)) {
        if (itemCanEdit(activeVisualElement.displayItem) && itemCanEdit(VeFns.treeItem(activeVisualElement))) {
          const hitMeta = MouseActionState.getHitMeta();
          store.overlay.tableColumnContextMenuInfo.set({
            posPx: CursorEventState.getLatestDesktopPx(store),
            tablePath: MouseActionState.getActiveElementPath()!,
            colNum: hitMeta?.colNum ? hitMeta.colNum : 0,
          });
        }

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.TableFieldHeading)) {
        // Don't let a field label fall through to the surrounding page's click action.
        DoubleClickState.preventDoubleClick();

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.Expand)) {
        if (MouseActionState.getHitMeta()?.compositeContentCollapse && isComposite(activeVisualElement.displayItem)) {
          const compositeVeid = VeFns.veidFromVe(activeVisualElement);
          store.perItem.setCompositeIsCollapsed(
            compositeVeid,
            !store.perItem.getCompositeIsCollapsed(compositeVeid)
          );
          arrangeNow(store, "mouse-up-toggle-composite-collapse");
        } else {
          store.perVe.setIsExpanded(
            MouseActionState.getActiveElementPath()!,
            !store.perVe.getIsExpanded(MouseActionState.getActiveElementPath()!)
          );
          arrangeNow(store, "mouse-up-toggle-expand");
        }

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.Click) &&
        MouseActionState.getHitMeta()?.popupTitleEdit && isPage(activeVisualElement.displayItem)) {
        DoubleClickState.preventDoubleClick();
        PageFns.handleEditTitleClick(activeVisualElement, store);

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.Click)) {
        DoubleClickState.preventDoubleClick();
        if (!switchPopupListToRootFromNestedListAreaClickMaybe(store, activeVisualElement) &&
          !focusQueryItemFromChatPageClickMaybe(store, activeVisualElement)) {
          const popupTitleTargetSignal = popupTitleTargetSignalMaybe();
          ItemFns.handleClick(popupTitleTargetSignal ?? activeVisualElementSignal, MouseActionState.getHitMeta(), MouseActionState.getHitboxTypeOnMouseDown(), store);
          if (popupTitleTargetSignal != null) {
            arrangeNow(store, "mouse-up-popup-list-title-click");
          }
        }

      } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.ShiftLeft)) {
        DoubleClickState.preventDoubleClick();
        PageFns.handleShiftLeftClick(activeVisualElement, store);

      } else {
        const activeRootVe = MouseActionState.readActiveRoot()!;

        if (switchPopupListToRootFromBackgroundClickMaybe(store, activeVisualElement)) {
          DoubleClickState.preventDoubleClick();

        } else if (focusQueryItemFromResultsBackgroundClickMaybe(store, activeVisualElement)) {
          DoubleClickState.preventDoubleClick();

        } else if (focusQueryItemFromChatPageClickMaybe(store, activeVisualElement)) {
          DoubleClickState.preventDoubleClick();

        } else if (ignoreDocumentChildPageOutsideBoundsClickMaybe(store, activeVisualElement)) {
          DoubleClickState.preventDoubleClick();

        } else if (veFlagIsRoot(activeRootVe.flags & VisualElementFlags.EmbeddedInteractiveRoot) &&
        !MouseActionState.hitboxTypeIncludes(HitboxFlags.Move)) {
          DoubleClickState.preventDoubleClick();
          ItemFns.handleClick(activeVisualElementSignal, MouseActionState.getHitMeta(), MouseActionState.getHitboxTypeOnMouseDown(), store);

        } else if (editListPageSelectedDocumentFromBackgroundClickMaybe(store, activeVisualElement)) {
          DoubleClickState.preventDoubleClick();
          arrangeNow(store, "mouse-up-edit-list-selected-document-row-from-background");

        } else if (veFlagIsRoot(activeRootVe.flags) &&
        !(activeRootVe.flags & VisualElementFlags.IsDock) &&
        ((VeFns.veidFromVe(activeRootVe).itemId != store.history.currentPageVeid()!.itemId) ||
          (VeFns.veidFromVe(activeRootVe).linkIdMaybe != store.history.currentPageVeid()!.linkIdMaybe)) &&
        (CursorEventState.getLatestDesktopPx(store).y > 0)) {
          DoubleClickState.preventDoubleClick();
          store.history.setFocus(MouseActionState.getActiveElementPath()!);
          updateFocusPageSelectionAndMaybeSwitchRoot(
            store,
            !(isPage(activeVisualElement.displayItem) && (activeVisualElement.flags & VisualElementFlags.ListPageRoot)),
          );

          // console.log("(1) setting focus to", MouseActionState.get().activeElementPath);
          arrangeNow(store, "mouse-up-focus-noncurrent-root");

        } else if (maybeEditDocumentPageRowFromBackgroundClick(store, activeVisualElement)) {
          DoubleClickState.preventDoubleClick();
          arrangeNow(store, "mouse-up-edit-document-row-from-background");

        } else if ((activeVisualElementSignal.get().flags & VisualElementFlags.Popup) &&
          isPopupDocumentTitleClick(activeVisualElement)) {
          DoubleClickState.preventDoubleClick();

        } else if (activeVisualElementSignal.get().flags & VisualElementFlags.Popup) {
          DoubleClickState.preventDoubleClick();
          ItemFns.handleClick(activeVisualElementSignal, MouseActionState.getHitMeta(), MouseActionState.getHitboxTypeOnMouseDown(), store);
          arrangeNow(store, "mouse-up-click-popup");

        } else if (activeVisualElementSignal.get().flags & VisualElementFlags.IsDock) {
          DoubleClickState.preventDoubleClick();

        } else {
          if (isComposite(activeVisualElement.displayItem) || isPlaceholder(activeVisualElement.displayItem)) {
            // noop.

          } else if (!itemCanEdit(activeVisualElement.displayItem) && isInsideReadOnlyDocumentPage(activeVisualElement)) {
            // e.g. a cell of a table in a text file shown as a document: the click is for reading, not focusing.

          } else {
            store.history.setFocus(MouseActionState.getActiveElementPath()!);
            updateFocusPageSelectionAndMaybeSwitchRoot(store, true);

            // console.log("(2) setting focus to", MouseActionState.get().activeElementPath);
            arrangeNow(store, "mouse-up-focus-item");
          }
        }
      }

      break;

    default:
      panic(`mouseUpHandler: unknown action ${MouseActionState.getAction()}.`);
  }

  ClickState.setLinkWasClicked(false);
  ReadOnlyDocumentHandlePress.set(null);
  MouseActionState.set(null);

  return MouseEventActionFlags.PreventDefault;
}


/**
 * A drop into an answer (a composite's notes, a table's rows or cells, or what's attached to an item in one), which is
 * read-only: the drop waits, held where it was let go, while Detach is offered. Accepted, it's made again there on what
 * replaced the answer, the move worked out again as if the pointer had moved there, so the place in a composite or a
 * table is found as that's now drawn (paths and veids changed: see answer_detach.ts). Declined, the item goes back, as
 * for a drop nowhere.
 */
function offerDetachForDropMaybe(store: StoreContextModel): boolean {
  // In the order mouseUpHandler_moving_groupAware takes them.
  const target = MouseActionState.readMoveOverAttachHitbox() ??
    MouseActionState.readMoveOverAttachComposite() ??
    MouseActionState.readMoveOverContainer();
  const answerVe = target != null ? answerVeMaybe(target) : null;
  if (answerVe == null) { return false; }

  const held = MouseActionState.get();
  const dropClientPx = CursorEventState.getLatestClientPx();
  MouseActionState.set(null);
  const resume = () => {
    MouseActionState.set(held);
    CursorEventState.setFromClientPx(dropClientPx.x, dropClientPx.y);
  };
  const putBack = (reason: string) => {
    rollbackInvalidMove(store);
    MouseActionState.set(null);
    arrangeNow(store, reason);
  };
  // Where it would go stays shown while the offer is, but not once the answer is being replaced: the answer's visual
  // element is drawn until the replacement is arranged, and its drop indicator reads the answer, which goes.
  const clearDropIndicator = () => {
    MouseActionState.set(held);
    clearMoveOverState(store);
    MouseActionState.set(null);
  };
  offerDetach(store, answerVe, "drop", () => {
    resume();
    const desktopPx = CursorEventState.getLatestDesktopPx(store);
    mouseAction_moving(vectorSubtract(desktopPx, MouseActionState.getStartPx()!), desktopPx, store);
    const activeVe = MouseActionState.getActiveVisualElement();
    if (activeVe == null) { putBack("mouse-up-detach-offer-drop-lost"); return; }
    mouseUpHandler_moving_groupAware(store, asPositionalItem(VeFns.treeItem(activeVe)));
    MouseActionState.set(null);
  }, () => {
    resume();
    putBack("mouse-up-detach-offer-declined");
  }, clearDropIndicator);
  return true;
}

/**
 * Recipes that work items use, dropped into the trash (moved there, not copied or attached to something in it): the
 * server allows it, and leaves those work items using a recipe they can't reach, so they fail when run. The drop
 * waits, held where it was let go, while what to do about them first is offered. Detaching is done before the drop,
 * while the recipes can still be read, then the drop is made again as for the Detach offer above. Declined, the
 * recipes go back, as for a drop nowhere.
 */
function offerRecipeTrashForDropMaybe(store: StoreContextModel, activeItem: PositionalItem): boolean {
  const user = store.user.getUserMaybe();
  if (user == null) { return false; }
  if (MouseActionState.readMoveOverAttachHitbox() != null || MouseActionState.readMoveOverAttachComposite() != null) {
    return false;
  }
  if (MouseActionState.readMoveOverContainer()?.displayItem.id != user.trashPageId) { return false; }
  // A copy or link drag keeps the originals in the rollback snapshot. Only check recipes actually moving.
  const moving = new Set(orderedGroupMoveItems(activeItem).map(item => item.id));
  const recipeIds = (MouseActionState.getMoveRollback() ?? [])
    .filter(entry => entry.parentId != user.trashPageId && moving.has(entry.id))
    .map(entry => entry.id)
    .filter(id => {
      const item = itemState.get(id);
      return item != null && isWork(item) && asWorkItem(item).workRecipe;
    });
  if (recipeIds.length == 0) { return false; }

  const held = MouseActionState.get();
  const dropClientPx = CursorEventState.getLatestClientPx();
  MouseActionState.set(null);
  const resume = () => {
    MouseActionState.set(held);
    CursorEventState.setFromClientPx(dropClientPx.x, dropClientPx.y);
  };
  const putBack = (reason: string) => {
    resume();
    rollbackInvalidMove(store);
    MouseActionState.set(null);
    arrangeNow(store, reason);
  };
  const drop = () => {
    resume();
    const desktopPx = CursorEventState.getLatestDesktopPx(store);
    mouseAction_moving(vectorSubtract(desktopPx, MouseActionState.getStartPx()!), desktopPx, store);
    const activeVe = MouseActionState.getActiveVisualElement();
    if (activeVe == null || MouseActionState.readMoveOverContainer()?.displayItem.id != user.trashPageId ||
        MouseActionState.readMoveOverAttachHitbox() || MouseActionState.readMoveOverAttachComposite()) {
      putBack("mouse-up-recipe-trash-drop-lost");
      return;
    }
    try {
      mouseUpHandler_moving_groupAware(store, asPositionalItem(VeFns.treeItem(activeVe)), true);
    } finally {
      MouseActionState.set(null);
    }
  };

  let settled = false;
  const settle = (): boolean => {
    if (settled) { return false; }
    settled = true;
    store.overlay.recipeTrashOfferInfo.set(null);
    return true;
  };
  const cancel = () => { if (settle()) { putBack("mouse-up-recipe-trash-declined"); } };
  const offer = store.overlay.recipeTrashOfferInfo;
  offer.set({ recipeIds, instanceCount: null, atClientPx: dropClientPx, cancel });

  // The displayed count can be stale in either direction after a move. The server excludes
  // work items in Trash, including those inside a trashed container.
  const checkUsage = async () => {
    const inUse: string[] = [];
    let instanceCount = 0;
    try {
      await whenLocalMutationsSettled();
      for (const id of recipeIds) {
        if (settled) { return; }
        const { recipeCounts } = await server.workItemInfo(id);
        if (settled) { return; }
        if (!recipeCounts) { throw new Error("Recipe usage unavailable."); }
        const item = itemState.get(id);
        if (item && isWork(item)) { asWorkItem(item).workRecipeInstances = recipeCounts.instances; }
        if (recipeCounts.instances > 0) {
          inUse.push(id);
          instanceCount += recipeCounts.instances;
        }
      }
    } catch (error) {
      if (!settle()) { return; }
      console.error("Could not check recipe usage:", error);
      putBack("mouse-up-recipe-trash-check-failed");
      showMoveDropRejectedMessage(store, "Couldn't check recipe usage. Nothing was moved to Trash.");
      return;
    }
    if (instanceCount == 0) {
      if (settle()) { drop(); }
      return;
    }
    offer.set({
      recipeIds: inUse, instanceCount, atClientPx: dropClientPx, cancel,
      choose: async choice => {
        if (!settle()) { return; }
        for (const id of inUse) {
          // Work items without answers still need a copy of the recipe after replacing the others.
          const done = (choice != "detach-all" || await detachAllOfRecipe(store, id)) &&
            (choice == "trash" || await detachRecipeFromInstances(store, id));
          if (!done) { putBack("mouse-up-recipe-trash-detach-failed"); return; }
        }
        drop();
      },
    });
  };
  void checkUsage();
  return true;
}

/**
 * The items a drag onto the chat panel attaches: the dragged item, or the selection dragged with it. A link created by
 * the drag attaches what it links to. Null for a copy, whose items the server does not have.
 */
function chatPanelDropItemIds(activeItem: PositionalItem): Array<string> | null {
  if (MouseActionState.getItemCopyMove() != null || MouseActionState.getTextDocumentMaterializeMove() != null) {
    return null;
  }
  const target = (id: string) => {
    const item = itemState.get(id);
    return item != null && isLink(item) ? asLinkItem(item).linkTo : id;
  };
  const group = MouseActionState.getGroupMoveItems();
  if (group != null && group.length > 0) {
    return [...new Set(group.map(entry => target(entry.veid.linkIdMaybe ?? entry.veid.itemId)))];
  }
  return [MouseActionState.getLinkCreatedOnMoveStart() ? target(activeItem.id) : activeItem.id];
}

function mouseUpHandler_moving_groupAware(store: StoreContextModel, activeItem: PositionalItem, recipeTrashChecked = false) {
  clearFieldHint(store);
  // A drop on the chat panel attaches instead of moving: the panel floats over the page, so the page under it must
  // not get the item too. The move is undone first, as for a drop nowhere.
  if (chatPanelContainsClientPoint(CursorEventState.getLatestClientPx())) {
    const itemIds = chatPanelDropItemIds(activeItem);
    rollbackInvalidMove(store);
    MouseActionState.set(null);
    arrangeNow(store, "mouse-up-attach-to-chat-panel");
    if (itemIds == null) {
      showMoveDropRejectedMessage(store, "A copy can't be attached. Drag the item without Shift to attach it.");
    } else {
      attachItemsToChatPanel(store, itemIds);
    }
    return;
  }

  if (offerDetachForDropMaybe(store)) { return; }
  if (!recipeTrashChecked && offerRecipeTrashForDropMaybe(store, activeItem)) { return; }

  const dropRejectionMessage = currentDropTargetRejectionMessage(store);
  if (dropRejectionMessage != null) {
    rollbackInvalidMove(store);
    showMoveDropRejectedMessage(store, dropRejectionMessage);
    MouseActionState.set(null);
    arrangeNow(store, "mouse-up-reject-invalid-drop-target");
    return;
  }

  if (MouseActionState.getMoveOverContainerPath() != null) {
    store.perVe.setMovingItemIsOver(MouseActionState.getMoveOverContainerPath()!, false);
  }

  if (MouseActionState.getMoveOverAttachHitboxPath() != null) {
    const attachHitboxVe = MouseActionState.readMoveOverAttachHitbox();
    if (attachHitboxVe != null && rejectManualDropTargetIfNeeded(store, attachHitboxVe)) {
      return;
    }
    mouseUpHandler_moving_hitboxAttachTo(store, activeItem);
    return;
  }

  if (MouseActionState.getMoveOverAttachCompositePath() != null) {
    const attachCompositeVe = MouseActionState.readMoveOverAttachComposite();
    if (attachCompositeVe != null && rejectManualDropTargetIfNeeded(store, attachCompositeVe)) {
      return;
    }
    mouseUpHandler_moving_hitboxAttachToComposite(store, activeItem);
    return;
  }

  const overContainerVe = MouseActionState.readMoveOverContainer();
  if (overContainerVe == null) {
    rollbackInvalidMove(store);
    MouseActionState.set(null);
    arrangeNow(store, "mouse-up-finish-move-no-target");
    return;
  }
  if (rejectManualDropTargetIfNeeded(store, overContainerVe)) {
    return;
  }
  if (overContainerVe.flags & VisualElementFlags.LineItem) {
    if (isPage(overContainerVe.displayItem)) {
      mouseUpHandler_moving_toOpaquePage(store, activeItem, overContainerVe);
      return;
    }
    if (isTable(overContainerVe.displayItem)) {
      moveToTableIcon(store, activeItem, overContainerVe);
      return;
    }
    // A composite icon uses the usual merge rules, with no insertion index.
  }
  if (isTableView(overContainerVe)) {
    mouseUpHandler_moving_toTable(store, activeItem, overContainerVe);
    return;
  }
  if (isComposite(overContainerVe.displayItem)) {
    mouseUpHandler_moving_toComposite(store, activeItem, overContainerVe);
    return;
  }

  if (overContainerVe.displayItem.id != activeItem.parentId) {
    if (isPage(overContainerVe.displayItem)) {
      const targetPageItem = asPageItem(overContainerVe.displayItem);
      if (targetPageItem.arrangeAlgorithm == ArrangeAlgorithm.Calendar) {
        const newDateTime = calendarDropDateTime(store, overContainerVe, activeItem);
        const calendarMove = moveCalendarSelectionToDate(activeItem, newDateTime);
        const wholeGroupIds = GroupFns.wholeGroupIds(activeItem.parentId, calendarMove.items.map(item => item.id));
        for (const item of calendarMove.items) {
          item.spatialPositionGr = { x: 0.0, y: 0.0 };
          const keepGroupId = item.groupId != null && wholeGroupIds.has(item.groupId);
          itemState.moveToNewParent(item, targetPageItem.id, RelationshipToParent.Child, undefined, keepGroupId);
        }
        const ops: Array<MovePersistOperation> = [];
        enqueuePersistMovedItems(ops, store, [activeItem.id], overContainerVe);
        scheduleMoveCommit(store, ops, "mouse-up-move-to-calendar-page");
        return;
      } else if (targetPageItem.arrangeAlgorithm == ArrangeAlgorithm.Document ||
        targetPageItem.arrangeAlgorithm == ArrangeAlgorithm.Catalog ||
        // e.g. an item moved within the rows of a container expanded in the list.
        (targetPageItem.arrangeAlgorithm == ArrangeAlgorithm.List && !!(overContainerVe.flags & VisualElementFlags.ShowChildren))) {
        mouseUpHandler_moving_toOrderedPage(store, activeItem, overContainerVe);
        return;
      } else {
        mouseUpHandler_moving_toOpaquePage(store, activeItem, overContainerVe);
        return;
      }
    } else if (isContainer(overContainerVe.displayItem)) {
      mouseUpHandler_moving_toOpaquePage(store, activeItem, overContainerVe);
      return;
    }
  }

  // root page

  const ops: Array<MovePersistOperation> = [];
  // Detaching a cell changes its parent even if the pointer hasn't moved since entering the page.
  const detached = MouseActionState.getMoveRollback()?.some(entry =>
    entry.id == activeItem.id && entry.relationshipToParent == RelationshipToParent.Attachment);
  if (isPage(overContainerVe.displayItem)) {
    const pageItem = asPageItem(overContainerVe.displayItem);
    if (overContainerVe.flags & VisualElementFlags.IsDock) {
      const ip = store.perVe.getMoveOverIndexAndPosition(VeFns.veToPath(overContainerVe));
      const movingItems = orderedGroupMoveItems(activeItem);
      const movingIds = new Set(movingItems.map(item => item.id));
      const orderings = pageItem.computed_children
        .filter(id => !movingIds.has(id))
        .map(id => itemState.get(id)!.ordering);
      let insertIndex = Math.max(0, Math.min(ip.index, orderings.length));
      for (const item of movingItems) {
        item.ordering = insertIndex == 0
          ? newOrderingAtBeginning(orderings)
          : insertIndex == orderings.length
            ? newOrderingAtEnd(orderings)
            : newOrderingBetween(orderings[insertIndex - 1], orderings[insertIndex]);
        orderings.splice(insertIndex++, 0, item.ordering);
      }
      itemState.sortChildren(pageItem.id);
      enqueuePersistMovedItems(ops, store, [activeItem.id], overContainerVe);
    }
    else if (pageItem.arrangeAlgorithm == ArrangeAlgorithm.Grid ||
      pageItem.arrangeAlgorithm == ArrangeAlgorithm.Catalog ||
      pageItem.arrangeAlgorithm == ArrangeAlgorithm.List ||
      pageItem.arrangeAlgorithm == ArrangeAlgorithm.Justified ||
      pageItem.arrangeAlgorithm == ArrangeAlgorithm.Document) {
      mouseUpHandler_moving_toOrderedPage(store, activeItem, overContainerVe);
      return;
    } else if (pageItem.arrangeAlgorithm == ArrangeAlgorithm.SpatialStretch) {
      const startPosBl = MouseActionState.getStartPosBl()!;
      if (detached || MouseActionState.getTextDocumentMaterializeMove()?.pendingPageId == activeItem.id ||
        startPosBl.x * GRID_SIZE != activeItem.spatialPositionGr.x ||
        startPosBl.y * GRID_SIZE != activeItem.spatialPositionGr.y) {
        enqueuePersistMovedItems(ops, store, [activeItem.id], overContainerVe);
      }
    } else if (pageItem.arrangeAlgorithm == ArrangeAlgorithm.Calendar) {
      const newDateTime = calendarDropDateTime(store, overContainerVe, activeItem);
      const calendarMove = moveCalendarSelectionToDate(activeItem, newDateTime);
      if (detached || MouseActionState.getTextDocumentMaterializeMove()?.pendingPageId == activeItem.id ||
        calendarMove.changed) {
        enqueuePersistMovedItems(ops, store, [activeItem.id], overContainerVe);
      }
    }
    else {
      console.debug("todo: explicitly consider other page types here.");
      enqueueUpdateItem(ops, store, itemState.get(activeItem.id)!, null, overContainerVe);
    }
  } else {
    // Not over a page; persist moved items (including group) if any
    enqueuePersistMovedItems(ops, store, [activeItem.id], overContainerVe);
  }

  scheduleMoveCommit(store, ops, "mouse-up-finish-move", { selectionTarget: overContainerVe });
}

function moveSelectedGroupToTableMaybe(
  store: StoreContextModel,
  activeItem: PositionalItem,
  tableVe: VisualElement,
): boolean {
  const activeVe = MouseActionState.getActiveVisualElement();
  if (!activeVe) { return false; }

  const movingItems = orderedGroupMoveItems(activeItem).map(item => asPositionalItem(item));
  if (movingItems.length < 2) { return false; }
  const movingIds = new Set(movingItems.map(item => item.id));

  const anchorIndex = Math.max(0, store.perVe.getMoveOverRowNumber(VeFns.veToPath(tableVe)));
  const insertionTarget = TableFns.tableInsertionTarget(store, tableVe, anchorIndex);
  const targetParent = insertionTarget.parentContainer;
  // insertIndex indexes all the children, including any of the group being reordered within their own parent.
  const insertIndexAmongOthers = targetParent.computed_children
    .slice(0, insertionTarget.insertIndex)
    .filter(id => !movingIds.has(id))
    .length;
  // As in a list page, the whole group goes in at the insertion line, in order.
  placeItemsAtChildrenPosition(targetParent, movingItems, insertIndexAmongOthers);
  return true;
}

function mouseUpHandler_moving_toOrderedPage(store: StoreContextModel, activeItem: PositionalItem, overContainerVe: VisualElement) {
  if (!isPage(overContainerVe.displayItem)) {
    panic("mouseUpHandler_moving_toOrderedPage: over container is not a page.");
  }

  const pageItem = asPageItem(overContainerVe.displayItem);
  const path = VeFns.veToPath(overContainerVe);
  const moveOverIndex = store.perVe.getMoveOverIndex(path);
  // For a grid page, the cell under the cursor, and for a catalog page, the row boundary (see updatePageMoveOverIndex).
  const idx = pageItem.arrangeAlgorithm == ArrangeAlgorithm.Grid || pageItem.arrangeAlgorithm == ArrangeAlgorithm.Catalog
    ? insertionIndexFromSlotIndex(moveOverIndex, moveSourceSlotIndices(overContainerVe))
    : moveOverIndex;
  // Ordered pages draw a group move together under the cursor, so a drop inserts the whole group there, in order.
  const movingItems = orderedGroupMoveItems(activeItem).map(item => asPositionalItem(item));
  const movingIds = movingItems.map(item => item.id);
  const acceptsPins = PageFns.listPageAcceptsPins(store, pageItem);
  const band = acceptsPins ? store.perVe.getMoveOverListBand(path) : "middle";
  // In a list page, the insertion point may be inside an expanded container.
  const insertionTarget = pageItem.arrangeAlgorithm == ArrangeAlgorithm.List
    ? PageFns.listPageInsertionTarget(overContainerVe, idx, movingIds, band)
    : { parentContainer: pageItem, insertIndex: idx };
  const moveToParent = insertionTarget.parentContainer;
  if (moveToParent.id != pageItem.id) {
    if (movingItems.some(item => wouldCreateRelationshipCycle(item.id, moveToParent.id))) {
      rollbackInvalidMove(store);
      showMoveDropRejectedMessage(store, "Can't move an item into itself");
      MouseActionState.set(null);
      arrangeNow(store, "mouse-up-reject-list-page-nested-cycle");
      return;
    }
    if (!containerAcceptsManualChildAdd(moveToParent)) {
      rollbackInvalidMove(store);
      showMoveDropRejectedMessage(store, "Can't add items to this page");
      MouseActionState.set(null);
      arrangeNow(store, "mouse-up-reject-list-page-nested-manual-child-add-disabled");
      return;
    }
  }
  if (moveToParent.id == pageItem.id && band != "middle") {
    placeItemsInListPageBand(pageItem, movingItems, band, insertionTarget.insertIndex);
  } else {
    if (acceptsPins && moveToParent.id == pageItem.id) {
      // Dropped in the list, so unpinned if it was pinned.
      for (const item of movingItems) { item.pinnedTo = null; }
    }
    const insertIndex = !itemState.childrenAreInOrderingOrder(moveToParent.id)
      ? 0
      : insertionTarget.insertIndex;
    placeItemsAtChildrenPosition(moveToParent, movingItems, insertIndex);
  }

  if (pageItem.arrangeAlgorithm == ArrangeAlgorithm.List) {
    const activeVe = MouseActionState.getActiveVisualElement();
    if (activeVe) {
      const movingVeid = VeFns.actualVeidFromVe(activeVe);
      const movingChildId = activeVe.actualLinkItemMaybe?.id ?? activeVe.displayItem.id;
      const rollback = MouseActionState.getMoveRollback()?.find(entry => entry.id == movingChildId);
      PageFns.moveListPageSelectionOffChild(
        store,
        pageItem,
        [VeFns.actualVeidFromVe(overContainerVe), VeFns.veidFromVe(overContainerVe), { itemId: pageItem.id, linkIdMaybe: null }],
        movingVeid,
        movingChildId,
        rollback ? new Uint8Array(rollback.ordering) : null,
        false,
        true,
      );
    }
  }

  const ops: Array<MovePersistOperation> = [];
  enqueuePersistMovedItems(ops, store, [activeItem.id], overContainerVe);
  scheduleMoveCommit(
    store,
    ops,
    pageItem.arrangeAlgorithm == ArrangeAlgorithm.Document
      ? "mouse-up-move-to-document-page"
      : "mouse-up-move-to-ordered-page",
    { selectionTarget: overContainerVe },
  );

  if (pageItem.arrangeAlgorithm == ArrangeAlgorithm.List) {
    scrollListPageToIncludeDroppedItem(store, path, activeItem.id);
  }
}

/**
 * Scroll a list page to show the row of an item dropped into it, which in a sorted page need not be where it was
 * dropped. This reads the arranged rows, so must be called after arranging.
 */
function scrollListPageToIncludeDroppedItem(store: StoreContextModel, pagePath: string, itemId: string): void {
  const pageVe = VesCache.current.readNode(pagePath);
  if (pageVe == null) { return; }
  const rowVe = VesCache.current.readStructuralChildren(pagePath).find(ve =>
    !!(ve.flags & VisualElementFlags.LineItem) && (ve.actualLinkItemMaybe?.id ?? ve.displayItem.id) == itemId);
  if (rowVe != null) { PageFns.revealListPageRow(store, pageVe, rowVe); }
}


async function mouseUpHandler_moving_hitboxAttachToComposite(store: StoreContextModel, activeItem: PositionalItem) {
  const prevParentId = activeItem.parentId;
  const ops: Array<MovePersistOperation> = [];

  const attachToVisualElement = MouseActionState.readMoveOverAttachComposite()!;
  const attachToVisualElementPath = VeFns.veToPath(attachToVisualElement);
  store.perVe.setMovingItemIsOverAttachComposite(attachToVisualElementPath, false);
  MouseActionState.setMoveOverAttachCompositePath(null);

  const attachToItem = asPositionalItem(VeFns.treeItem(attachToVisualElement));

  if (attachToVisualElement.displayItem.id == activeItem.id) {
    // TODO (MEDIUM): More rigorous recursive check. also server side.
    panic("mouseUpHandler_moving_hitboxAttachToComposite: Attempt was made to attach an item to itself.");
  }

  const movingItems = orderedGroupMoveItems(activeItem).map(item => asPositionalItem(item));
  if (movingItems.length > 1) {
    attachGroupToComposite(store, movingItems, attachToItem);
    return;
  }

  // case #1: attaching to an item inside an existing composite.
  if (isComposite(itemState.get(attachToItem.parentId)!)) {
    const destinationCompositeItem = itemState.get(attachToItem.parentId)!;

    // case #1.1: the moving item is not a composite.
    if (!isComposite(activeItem)) {
      activeItem.spatialPositionGr = { x: 0.0, y: 0.0 };
      itemState.moveToNewParent(
        activeItem, destinationCompositeItem.id, RelationshipToParent.Child, itemState.newOrderingDirectlyAfterChild(destinationCompositeItem.id, attachToItem.id));
      enqueueUpdateItem(ops, store, activeItem);
      scheduleMoveCommit(store, ops, "mouse-up-attach-to-composite");
      return;
    }

    // case #1.2: the moving item is a composite.
    else {
      const activeItem_composite = asCompositeItem(activeItem);
      if (rejectCompositeIntoCompositeIfNeeded(store, activeItem_composite)) { return; }
      const activeCompositeSnapshot = cloneItemSnapshot(activeItem_composite);
      const childSnapshots = activeItem_composite.computed_children
        .map((childId) => itemState.get(childId))
        .filter((child): child is PositionalItem => child != null && isPositionalItem(child))
        .map((child) => cloneItemSnapshot(child));
      const childSnapshotsById = new Map(childSnapshots.map((snapshot) => [snapshot.id, snapshot]));
      let lastPrevId = attachToItem.id;
      while (activeItem_composite.computed_children.length > 0) {
        const child = itemState.get(activeItem_composite.computed_children[0])!;
        itemState.moveToNewParent(
          child, destinationCompositeItem.id, RelationshipToParent.Child, itemState.newOrderingDirectlyAfterChild(destinationCompositeItem.id, lastPrevId));
        lastPrevId = child.id;
        enqueueUpdateItem(ops, store, child, childSnapshotsById.get(child.id) ?? null);
      }
      itemState.delete(activeItem_composite.id);
      enqueueDeleteItem(ops, store, activeItem_composite.id, activeCompositeSnapshot);
      MouseActionState.setStartCompositeItem(null);
      scheduleMoveCommit(store, ops, "mouse-up-attach-to-composite", {
        rollbackExtras: () => {
          if (itemState.get(activeCompositeSnapshot.id) == null) {
            const compositeRestore = asCompositeItem(cloneItemSnapshot(activeCompositeSnapshot));
            compositeRestore.computed_children = [];
            itemState.add(compositeRestore);
          }
          for (const childSnapshot of childSnapshots) {
            restorePositionalItemSnapshot(childSnapshot);
          }
        },
      });
      return;
    }

    // case #2: attaching to an item that is not inside an existing composite.
  } else {

    // case #2.1: this item is not a composite either.
    if (!isComposite(activeItem)) {
      const attachToItemSnapshot = cloneItemSnapshot(attachToItem);
      const compositeItem = CompositeFns.create(activeItem.ownerId, prevParentId, RelationshipToParent.Child, attachToItem.ordering);
      // The composite takes the place of the item attached to, pin included.
      compositeItem.pinnedTo = attachToItem.pinnedTo;
      compositeItem.spatialPositionGr = { x: attachToItem.spatialPositionGr.x, y: attachToItem.spatialPositionGr.y };
      if (isXSizableItem(attachToItem)) { compositeItem.spatialWidthGr = asXSizableItem(attachToItem).spatialWidthGr; }
      itemState.add(compositeItem);
      enqueueAddItem(ops, store, compositeItem);

      attachToItem.spatialPositionGr = { x: 0.0, y: 0.0 };
      itemState.moveToNewParent(attachToItem, compositeItem.id, RelationshipToParent.Child);
      enqueueUpdateItem(ops, store, attachToItem, attachToItemSnapshot);

      activeItem.spatialPositionGr = { x: 0.0, y: 0.0 };
      itemState.moveToNewParent(activeItem, compositeItem.id, RelationshipToParent.Child);
      enqueueUpdateItem(ops, store, activeItem);
      scheduleMoveCommit(store, ops, "mouse-up-attach-to-composite", {
        rollbackExtras: () => {
          restorePositionalItemSnapshot(attachToItemSnapshot);
          deleteCreatedItemIfPresent(compositeItem.id);
        },
      });
      return;
    }

    // case #2.2: the moving item being attached is a composite. 
    else {
      const activeItem_composite = asCompositeItem(activeItem);
      const attachToItemSnapshot = cloneItemSnapshot(attachToItem);
      const attachToPositionGr = attachToItem.spatialPositionGr;
      activeItem_composite.spatialPositionGr = attachToPositionGr;
      itemState.moveToNewParent(attachToItem, activeItem_composite.id, RelationshipToParent.Child, itemState.newOrderingAtBeginningOfChildren(activeItem_composite.id));
      enqueueUpdateItem(ops, store, attachToItem, attachToItemSnapshot);
      enqueueUpdateItem(ops, store, activeItem_composite);
      scheduleMoveCommit(store, ops, "mouse-up-attach-to-composite", {
        rollbackExtras: () => {
          restorePositionalItemSnapshot(attachToItemSnapshot);
        },
      });
      return;
    }

  }
}


function attachGroupToComposite(store: StoreContextModel, movingItems: Array<PositionalItem>, attachToItem: PositionalItem): void {
  if (rejectFlatteningGroupCompositesIfNeeded(store, movingItems)) { return; }

  const ops: Array<MovePersistOperation> = [];
  const attachToParent = itemState.get(attachToItem.parentId)!;

  // case #1: attaching to an item inside an existing composite.
  if (isComposite(attachToParent)) {
    const destination = asCompositeItem(attachToParent);
    const rollbackExtras = moveGroupIntoComposite(
      store, ops, destination, movingItems, destination.computed_children.indexOf(attachToItem.id) + 1);
    scheduleMoveCommit(store, ops, "mouse-up-attach-group-to-composite", { rollbackExtras });
    return;
  }

  // case #2: attaching to an item that is not inside an existing composite.
  const attachToItemSnapshot = cloneItemSnapshot(attachToItem);
  const compositeItem = CompositeFns.create(attachToItem.ownerId, attachToItem.parentId, RelationshipToParent.Child, attachToItem.ordering);
  // The composite takes the place of the item attached to, pin included.
  compositeItem.pinnedTo = attachToItem.pinnedTo;
  compositeItem.spatialPositionGr = { x: attachToItem.spatialPositionGr.x, y: attachToItem.spatialPositionGr.y };
  if (isXSizableItem(attachToItem)) { compositeItem.spatialWidthGr = asXSizableItem(attachToItem).spatialWidthGr; }
  itemState.add(compositeItem);
  enqueueAddItem(ops, store, compositeItem);

  attachToItem.spatialPositionGr = { x: 0.0, y: 0.0 };
  itemState.moveToNewParent(attachToItem, compositeItem.id, RelationshipToParent.Child);
  enqueueUpdateItem(ops, store, attachToItem, attachToItemSnapshot);

  const restoreFlattenedComposites = moveGroupIntoComposite(store, ops, compositeItem, movingItems, 1);
  scheduleMoveCommit(store, ops, "mouse-up-attach-group-to-composite", {
    rollbackExtras: () => {
      restoreFlattenedComposites();
      restorePositionalItemSnapshot(attachToItemSnapshot);
      deleteCreatedItemIfPresent(compositeItem.id);
    },
  });
}


/** A dragged attachment travels as a page child. Restore its field only on an attachment drop.
 * Reject conflicts before changing any placeholders or rendering a row with duplicate fields.
 * The server checks again at write time. */
function prepareAttachmentDrop(store: StoreContextModel, item: Item, parent: AttachmentsItem): boolean {
  // All cells of a dragged column have the same field. A single holder can only have one value
  // for it, so attach the stack as unnamed items, as for a drop on a row's attachment strip.
  if ((MouseActionState.getGroupMoveItems()?.length ?? 0) > 1) { return true; }
  const field = MouseActionState.getItemCopyMove()?.sourceField ??
    MouseActionState.getMoveRollback()?.find(entry => entry.id == item.id)?.field;
  if (field == null) { return true; }
  if (fieldOccupied(parent.computed_attachments, field, item.id)) {
    rollbackInvalidMove(store);
    showMoveDropRejectedMessage(store, `An attachment already uses the field '${field}'.`);
    MouseActionState.set(null);
    arrangeNow(store, "mouse-up-duplicate-attachment-field");
    return false;
  }
  item.field = field;
  return true;
}

/**
 * Attach the items moving with activeItem to parent, in order, the first of them with ordering firstOrdering and the
 * rest directly after it.
 */
function attachMovingItems(
  ops: Array<MovePersistOperation>,
  store: StoreContextModel,
  activeItem: PositionalItem,
  parent: AttachmentsItem,
  firstOrdering: Uint8Array,
): void {
  let ordering = firstOrdering;
  for (const item of orderedGroupMoveItems(activeItem).map(item => asPositionalItem(item))) {
    item.spatialPositionGr = { x: 0.0, y: 0.0 };
    itemState.moveToNewParent(item, parent.id, RelationshipToParent.Attachment, ordering);
    enqueueUpdateItem(ops, store, item);
    ordering = itemState.newOrderingAtAttachmentsPosition(parent.id, parent.computed_attachments.indexOf(item.id) + 1);
  }
}

function mouseUpHandler_moving_hitboxAttachTo(store: StoreContextModel, activeItem: PositionalItem) {
  const attachToVisualElement = MouseActionState.readMoveOverAttachHitbox()!;
  const attachToPath = VeFns.veToPath(attachToVisualElement);
  const displayedParent = asAttachmentsItem(attachToVisualElement.displayItem);
  const inline = isRowStrip(attachToVisualElement);
  if (inline && !canChangeAttachments(store, displayedParent)) {
    rollbackInvalidMove(store);
    showMoveDropRejectedMessage(store, CANT_DROP_HERE_MESSAGE);
    MouseActionState.set(null);
    arrangeNow(store, "mouse-up-table-strip-unavailable");
    return;
  }
  if (!inline && !prepareAttachmentDrop(store, activeItem, displayedParent)) { return; }
  const ops: Array<MovePersistOperation> = [];

  if (displayedParent.id == activeItem.id) {
    // TODO (MEDIUM): More rigorous recursive check. also server side.
    console.error("activeItem", activeItem);
    console.error("attachToVisualElement", attachToVisualElement);
    panic("mouseUpHandler_moving_hitboxAttachTo: Attempt was made to attach an item to itself.");
  }

  store.perVe.setMovingItemIsOverAttach(attachToPath, false);
  const insertPosition = store.perVe.getMoveOverAttachmentIndex(attachToPath);
  store.perVe.setMoveOverAttachmentIndex(attachToPath, -1);
  MouseActionState.setMoveOverAttachHitboxPath(null);

  if (inline) {
    activeItem.field = null;
    const position = rowStripInsertionPosition(displayedParent, insertPosition);
    attachMovingItems(ops, store, activeItem, displayedParent, itemState.newOrderingAtAttachmentsPosition(displayedParent.id, position));
    scheduleMoveCommit(store, ops, "mouse-up-table-strip");
    return;
  }

  // Named values never consume a positional gap.
  if (activeItem.field) {
    const index = insertPosition < 0 ? displayedParent.computed_attachments.length : insertPosition;
    attachMovingItems(ops, store, activeItem, displayedParent, itemState.newOrderingAtAttachmentsPosition(displayedParent.id, index));
    scheduleMoveCommit(store, ops, "mouse-up-attach-named");
    return;
  }

  // Handle case when no specific position or position is at/past end
  if (insertPosition < 0 || insertPosition >= displayedParent.computed_attachments.length) {
    // Check if there's a placeholder at the previous position (insertPosition - 1)
    // If inserting past end but previous position has a placeholder, replace it
    if (insertPosition > 0 && insertPosition - 1 < displayedParent.computed_attachments.length) {
      const prevAttachmentId = displayedParent.computed_attachments[insertPosition - 1];
      const prevPlaceholderMaybe = itemState.get(prevAttachmentId)!;
      if (isPlaceholder(prevPlaceholderMaybe)) {
        const placeholderRollback = placeholderRollbackSnapshotMaybe(prevPlaceholderMaybe);
        const newOrdering = prevPlaceholderMaybe.ordering;
        itemState.delete(prevPlaceholderMaybe.id);
        if (placeholderRollback != null) {
          enqueueDeleteItem(ops, store, prevPlaceholderMaybe.id, placeholderRollback);
        }
        attachMovingItems(ops, store, activeItem, displayedParent, newOrdering);
        scheduleMoveCommit(store, ops, "mouse-up-attach-end-placeholder", {
          rollbackExtras: placeholderRollback == null
            ? null
            : () => { restoreDeletedItemSnapshot(placeholderRollback); },
        });
        return;
      }
    }
    const newOrdering = itemState.newOrderingAtAttachmentsPosition(displayedParent.id, insertPosition >= 0 ? insertPosition : displayedParent.computed_attachments.length);
    attachMovingItems(ops, store, activeItem, displayedParent, newOrdering);
    scheduleMoveCommit(store, ops, "mouse-up-attach-end");
    return;
  }

  // Check if there's a placeholder at the target position
  const overAttachmentId = displayedParent.computed_attachments[insertPosition];
  const placeholderToReplaceMaybe = itemState.get(overAttachmentId)!;
  if (isPlaceholder(placeholderToReplaceMaybe)) {
    // Replace the placeholder
    const placeholderRollback = placeholderRollbackSnapshotMaybe(placeholderToReplaceMaybe);
    const newOrdering = placeholderToReplaceMaybe.ordering;
    itemState.delete(placeholderToReplaceMaybe.id);
    if (placeholderRollback != null) {
      enqueueDeleteItem(ops, store, placeholderToReplaceMaybe.id, placeholderRollback);
    }
    attachMovingItems(ops, store, activeItem, displayedParent, newOrdering);
    scheduleMoveCommit(store, ops, "mouse-up-attach-replace-placeholder", {
      rollbackExtras: placeholderRollback == null
        ? null
        : () => { restoreDeletedItemSnapshot(placeholderRollback); },
    });
    return;
  }

  // Check if there's a placeholder at the previous position (insertPosition - 1)
  // This handles inserting "after" a placeholder - should replace the placeholder
  if (insertPosition > 0) {
    const prevAttachmentId = displayedParent.computed_attachments[insertPosition - 1];
    const prevPlaceholderMaybe = itemState.get(prevAttachmentId)!;
    if (isPlaceholder(prevPlaceholderMaybe)) {
      const placeholderRollback = placeholderRollbackSnapshotMaybe(prevPlaceholderMaybe);
      const newOrdering = prevPlaceholderMaybe.ordering;
      itemState.delete(prevPlaceholderMaybe.id);
      if (placeholderRollback != null) {
        enqueueDeleteItem(ops, store, prevPlaceholderMaybe.id, placeholderRollback);
      }
      attachMovingItems(ops, store, activeItem, displayedParent, newOrdering);
      scheduleMoveCommit(store, ops, "mouse-up-attach-prev-placeholder", {
        rollbackExtras: placeholderRollback == null
          ? null
          : () => { restoreDeletedItemSnapshot(placeholderRollback); },
      });
      return;
    }
  }

  // Insert at specific position (shifts existing attachments)
  const newOrdering = itemState.newOrderingAtAttachmentsPosition(displayedParent.id, insertPosition);
  attachMovingItems(ops, store, activeItem, displayedParent, newOrdering);
  scheduleMoveCommit(store, ops, "mouse-up-attach-insert");
}

function mouseUpHandler_moving_toOpaquePage(store: StoreContextModel, activeItem: PositionalItem, overContainerVe: VisualElement) {
  if (isTable(overContainerVe.displayItem)) { panic("mouseUpHandler_moving_toOpaquePage: over container is a table."); }

  const moveOverContainerId = overContainerVe.displayItem.id;
  if (moveOverContainerId == activeItem.id) {
    // TODO (HIGH): more rigorous check of entire hierarchy.
    // TODO (HIGH): quite possibly quite hard if only partial hierarchy loaded.
    console.error("activeItem", activeItem);
    console.error("overContainerVe", overContainerVe);
    panic("mouseUpHandler_moving_toOpaquePage: Attempt was made to move an item into itself.");
  }

  // This handler also receives drops on translucent previews and page icons in rows.
  const spatial = isPage(overContainerVe.displayItem) &&
    asPageItem(overContainerVe.displayItem).arrangeAlgorithm == ArrangeAlgorithm.SpatialStretch;
  const opaqueSpatial = spatial &&
    !(overContainerVe.flags & (VisualElementFlags.ShowChildren | VisualElementFlags.LineItem | VisualElementFlags.IsTrash));
  const dropPositionGr = () => calculateMoveToPagePositionGr(
    store, overContainerVe, CursorEventState.getLatestDesktopPx(store), activeItem,
    RelationshipToParent.Child, MouseActionState.getClickOffsetProp(),
  ).activePosGr;
  const group = MouseActionState.getGroupMoveItems();
  const activeVe = MouseActionState.getActiveVisualElement();
  const movedIds = group && activeVe && isContainer(overContainerVe.displayItem)
    ? moveGroupToChildParentPreservingOffsets(
      group, VeFns.veidFromVe(activeVe), activeItem.parentId, moveOverContainerId,
      !isPage(overContainerVe.displayItem) || (opaqueSpatial && group.length > 1) ? "top-left" : dropPositionGr(),
    )
    : [];
  const ops: Array<MovePersistOperation> = [];
  if (movedIds.length > 0) {
    enqueuePersistMovedItems(ops, store, [activeItem.id], overContainerVe);
  } else {
    const shouldUseSpatialDropPosition = spatial &&
      !!(overContainerVe.flags & VisualElementFlags.ShowChildren) &&
      overContainerVe.childAreaBoundsPx != null &&
      overContainerVe.viewportBoundsPx != null;
    activeItem.spatialPositionGr = shouldUseSpatialDropPosition ? dropPositionGr() : { x: 0, y: 0 };
    itemState.moveToNewParent(activeItem, moveOverContainerId, RelationshipToParent.Child);
    enqueueUpdateItem(ops, store, itemState.get(activeItem.id)!, null, overContainerVe);
  }

  const rollbackExtras = opaqueSpatial && movedIds.length > 1
    ? rememberOpaquePageDrop(store, moveOverContainerId, movedIds)
    : null;
  scheduleMoveCommit(store, ops, "mouse-up-move-to-opaque-page", { rollbackExtras });
}

function mouseUpHandler_moving_toComposite(store: StoreContextModel, activeItem: PositionalItem, overContainerVe: VisualElement) {
  if (!isComposite(overContainerVe.displayItem)) { panic("mouseUpHandler_moving_toComposite: over container is not a composite."); }

  const moveOverContainerId = overContainerVe.displayItem.id;
  if (moveOverContainerId == activeItem.id) {
    console.error("activeItem", activeItem);
    console.error("overContainerVe", overContainerVe);
    panic("mouseUpHandler_moving_toComposite: Attempt was made to move an item into itself.");
  }

  const movingItems = orderedGroupMoveItems(activeItem).map(item => asPositionalItem(item));
  if (movingItems.length > 1) {
    if (rejectFlatteningGroupCompositesIfNeeded(store, movingItems)) { return; }
    const destination = asCompositeItem(overContainerVe.displayItem);
    const moveToIndex = store.perVe.getMoveOverIndex(VeFns.veToPath(overContainerVe));
    const ops: Array<MovePersistOperation> = [];
    const rollbackExtras = moveGroupIntoComposite(
      store, ops, destination, movingItems, moveToIndex >= 0 ? moveToIndex : destination.computed_children.length);
    scheduleMoveCommit(store, ops, "mouse-up-move-group-to-composite", { rollbackExtras });
    return;
  }

  if (isComposite(activeItem)) {
    mouseUpHandler_moving_compositeToComposite(store, asCompositeItem(activeItem), overContainerVe);
    return;
  }

  const path = VeFns.veToPath(overContainerVe);
  const moveToIndex = store.perVe.getMoveOverIndex(path);
  const moveToOrdering = itemState.newOrderingAtChildrenPosition(
    moveOverContainerId,
    moveToIndex >= 0 ? moveToIndex : asCompositeItem(overContainerVe.displayItem).computed_children.length,
    activeItem.id,
  );

  activeItem.spatialPositionGr = { x: 0.0, y: 0.0 };
  if (activeItem.parentId != moveOverContainerId) {
    itemState.moveToNewParent(activeItem, moveOverContainerId, RelationshipToParent.Child, moveToOrdering);
  } else {
    activeItem.ordering = moveToOrdering;
    itemState.sortChildren(moveOverContainerId);
  }
  const ops: Array<MovePersistOperation> = [];
  enqueueUpdateItem(ops, store, itemState.get(activeItem.id)!, null, overContainerVe);
  scheduleMoveCommit(store, ops, "mouse-up-move-to-composite");
}

/**
 * Composites don't nest. Dropping a composite into another composite splices its children in at the
 * drop position, then deletes the (now empty) dropped composite.
 */
function mouseUpHandler_moving_compositeToComposite(store: StoreContextModel, activeComposite: CompositeItem, overContainerVe: VisualElement) {
  if (rejectCompositeIntoCompositeIfNeeded(store, activeComposite)) { return; }

  const destinationId = overContainerVe.displayItem.id;
  const moveToIndex = store.perVe.getMoveOverIndex(VeFns.veToPath(overContainerVe));
  const firstOrdering = itemState.newOrderingAtChildrenPosition(
    destinationId,
    moveToIndex >= 0 ? moveToIndex : asCompositeItem(overContainerVe.displayItem).computed_children.length,
    activeComposite.id,
  );

  const ops: Array<MovePersistOperation> = [];
  const activeCompositeSnapshot = cloneItemSnapshot(activeComposite);
  const childSnapshots = activeComposite.computed_children
    .map((childId) => itemState.get(childId))
    .filter((child): child is PositionalItem => child != null && isPositionalItem(child))
    .map((child) => cloneItemSnapshot(child));
  const childSnapshotsById = new Map(childSnapshots.map((snapshot) => [snapshot.id, snapshot]));
  let lastPrevId: string | null = null;
  while (activeComposite.computed_children.length > 0) {
    const child = asPositionalItem(itemState.get(activeComposite.computed_children[0])!);
    const ordering = lastPrevId == null ? firstOrdering : itemState.newOrderingDirectlyAfterChild(destinationId, lastPrevId);
    child.spatialPositionGr = { x: 0.0, y: 0.0 };
    itemState.moveToNewParent(child, destinationId, RelationshipToParent.Child, ordering);
    lastPrevId = child.id;
    enqueueUpdateItem(ops, store, child, childSnapshotsById.get(child.id) ?? null);
  }
  itemState.delete(activeComposite.id);
  enqueueDeleteItem(ops, store, activeComposite.id, activeCompositeSnapshot);
  scheduleMoveCommit(store, ops, "mouse-up-flatten-composite-into-composite", {
    rollbackExtras: () => {
      if (itemState.get(activeCompositeSnapshot.id) == null) {
        const compositeRestore = asCompositeItem(cloneItemSnapshot(activeCompositeSnapshot));
        compositeRestore.computed_children = [];
        itemState.add(compositeRestore);
      }
      for (const childSnapshot of childSnapshots) {
        restorePositionalItemSnapshot(childSnapshot);
      }
    },
  });
}

/**
 * Flattening is only done when nothing is lost. A titled composite would lose its title. A copy-drag's children
 * are only added to the server on drop, as descendants of the copy (enqueueUpdateItem), so they can't be moved into
 * the target composite instead.
 */
function rejectCompositeIntoCompositeIfNeeded(store: StoreContextModel, activeComposite: CompositeItem): boolean {
  let message: string | null = null;
  if (MouseActionState.getItemCopyMove() != null) {
    message = "Can't copy a composite into another composite";
  } else if (CompositeFns.hasOwnTitle(activeComposite)) {
    message = "Can't merge a titled composite into another composite";
  }
  if (message == null) { return false; }
  rollbackInvalidMove(store);
  showMoveDropRejectedMessage(store, message);
  MouseActionState.set(null);
  arrangeNow(store, "mouse-up-reject-composite-into-composite");
  return true;
}


function rejectFlatteningGroupCompositesIfNeeded(store: StoreContextModel, movingItems: Array<PositionalItem>): boolean {
  return movingItems.some(item => isComposite(item) && rejectCompositeIntoCompositeIfNeeded(store, asCompositeItem(item)));
}

/**
 * Put movingItems (a group move, in order) into composite destination, at indexAmongOthers among its other children.
 * Composites don't nest, so any composite among them is flattened: its children take its place and it is deleted.
 * Returns what restores those composites if the move is rolled back.
 */
function moveGroupIntoComposite(
  store: StoreContextModel,
  ops: Array<MovePersistOperation>,
  destination: CompositeItem,
  movingItems: Array<PositionalItem>,
  indexAmongOthers: number,
): () => void {
  const composites = movingItems.filter(item => isComposite(item)).map(item => asCompositeItem(item));
  const moveRollback = MouseActionState.getMoveRollback() ?? [];
  // The drag may have taken an item to another page, and a rollback puts it back where the drag started. The server
  // has to get them back as part of undoing the operations, not after it, because a composite created for the move
  // can't be deleted while they are in it.
  const snapshotAtMoveStart = <T extends PositionalItem>(item: T): T => {
    const snapshot = cloneItemSnapshot(item);
    const start = moveRollback.find(entry => entry.id == item.id);
    if (start != null) {
      snapshot.parentId = start.parentId;
      snapshot.relationshipToParent = start.relationshipToParent;
      snapshot.ordering = new Uint8Array(start.ordering);
      snapshot.spatialPositionGr = { ...start.spatialPositionGr };
      snapshot.groupId = start.groupId;
      snapshot.field = start.field;
      snapshot.pinnedTo = start.pinnedTo;
    }
    return snapshot;
  };
  const compositeSnapshots = composites.map(snapshotAtMoveStart);
  const itemsToPlace = movingItems.flatMap(item => isComposite(item)
    ? asCompositeItem(item).computed_children.map(childId => asPositionalItem(itemState.get(childId)!))
    : [item]);
  const childSnapshots = composites.flatMap(composite =>
    composite.computed_children.map(childId => cloneItemSnapshot(asPositionalItem(itemState.get(childId)!))));
  const rollbackSnapshotsById = new Map([
    ...movingItems.filter(item => !isComposite(item)).map(snapshotAtMoveStart),
    ...childSnapshots,
  ].map(snapshot => [snapshot.id, snapshot]));

  for (const item of itemsToPlace) {
    item.spatialPositionGr = { x: 0.0, y: 0.0 };
  }
  placeItemsAtChildrenPosition(destination, itemsToPlace, indexAmongOthers);
  for (const item of itemsToPlace) {
    enqueueUpdateItem(ops, store, item, rollbackSnapshotsById.get(item.id) ?? null);
  }
  for (let i = 0; i < composites.length; ++i) {
    itemState.delete(composites[i].id);
    enqueueDeleteItem(ops, store, composites[i].id, compositeSnapshots[i]);
  }

  return () => {
    for (const compositeSnapshot of compositeSnapshots) {
      if (itemState.get(compositeSnapshot.id) == null) {
        const compositeRestore = asCompositeItem(cloneItemSnapshot(compositeSnapshot));
        compositeRestore.computed_children = [];
        itemState.add(compositeRestore);
      }
    }
    for (const childSnapshot of childSnapshots) {
      restorePositionalItemSnapshot(childSnapshot);
    }
  };
}


function moveToTableIcon(store: StoreContextModel, activeItem: PositionalItem, target: VisualElement) {
  const table = asTableItem(target.displayItem);
  const items = orderedGroupMoveItems(activeItem).map(item => asPositionalItem(item));
  placeItemsAtChildrenPosition(table, items, table.computed_children.length);
  const ops: Array<MovePersistOperation> = [];
  const snapshots = items.map(item => enqueueUpdateItem(ops, store, item));

  // A collapsed table may never have been opened. Its local end would reuse the first row's ordering.
  // Read the orderings once for the whole drop, without applying a snapshot that excludes the pending move.
  if (!childrenAreKnown(table.id) && table.origin == null && snapshots.some(snapshot => snapshot != null)) {
    ops.unshift({ apply: async () => {
      const { children } = await server.fetchItems(table.id, GET_ITEMS_MODE__CHILDREN_AND_THEIR_ATTACHMENTS_ONLY);
      let ordering = newOrderingAtEnd(children.map(child => ItemFns.fromObject(child, null).ordering));
      for (const snapshot of snapshots) {
        if (!snapshot) { continue; }
        const item = itemState.get(snapshot.id);
        if (item?.parentId == table.id) { item.ordering = ordering; }
        snapshot.ordering = ordering;
        ordering = newOrderingAfter(ordering);
      }
      itemState.sortChildren(table.id);
    } });
  }
  scheduleMoveCommit(store, ops, "mouse-up-move-to-table-icon");
}

function mouseUpHandler_moving_toTable(store: StoreContextModel, activeItem: PositionalItem, overContainerVe: VisualElement) {
  const moveOverContainerId = overContainerVe.displayItem.id;
  const tablePath = VeFns.veToPath(overContainerVe);
  if (moveOverContainerId == activeItem.id) {
    // TODO (HIGH): more rigorous check of entire hierarchy.
    // TODO (HIGH): quite possibly quite hard if only partial hierarchy loaded.
    console.error("activeItem", activeItem);
    console.error("overContainerVe", overContainerVe);
    panic("mouseUpHandler_moving_toTable: Attempt was made to move an item into itself.");
  }

  if (store.perVe.getMoveOverColAttachmentNumber(tablePath) >= 0) {
    mouseUpHandler_moving_toTable_attachmentCell(store, activeItem, overContainerVe);
    return;
  }

  const movedGroup = moveSelectedGroupToTableMaybe(store, activeItem, overContainerVe);
  const ops: Array<MovePersistOperation> = [];
  if (movedGroup) {
    enqueuePersistMovedItems(ops, store, [activeItem.id], overContainerVe);
  } else {
    const insertionTarget = TableFns.tableInsertionTarget(store, overContainerVe, store.perVe.getMoveOverRowNumber(tablePath));
    const moveToParentId = insertionTarget.parentContainer.id;
    // insertIndex indexes the unfiltered children, which may include the moving item itself (a
    // table page row being reordered), so don't ignore it: ordering next to its old self is harmless.
    const moveToOrdering = itemState.newOrderingAtChildrenPosition(moveToParentId, insertionTarget.insertIndex, null);
    if (activeItem.parentId != moveToParentId) {
      itemState.moveToNewParent(activeItem, moveToParentId, RelationshipToParent.Child, moveToOrdering);
    } else {
      activeItem.ordering = moveToOrdering;
      itemState.sortChildren(moveToParentId);
    }
    enqueueUpdateItem(ops, store, itemState.get(activeItem.id)!, null, overContainerVe);
  }

  scheduleMoveCommit(store, ops, "mouse-up-move-to-table", { selectionTarget: overContainerVe });
  scrollTableToIncludeDroppedItem(store, tablePath, activeItem.id);
}

/**
 * Scroll a table to show the row of an item dropped into it, which in a sorted table need not be where it was dropped.
 * The moving item has no row until the move is finished, so this must be called after that.
 */
function scrollTableToIncludeDroppedItem(store: StoreContextModel, tablePath: string, itemId: string): void {
  const tableVe = VesCache.current.readNode(tablePath);
  if (tableVe == null || !isTableView(tableVe)) { return; }
  const rowIdx = TableFns.tableVisibleRows(store, tableVe).findIndex(row => row.item.id == itemId);
  if (rowIdx < 0) { return; }
  const tableVeid = VeFns.veidFromVe(tableVe);
  const scrollYPos = TableFns.scrollYPosToRevealRow(store, tableVe, rowIdx);
  if (scrollYPos != store.perItem.getTableScrollYPos(tableVeid)) {
    store.perItem.setTableScrollYPos(tableVeid, scrollYPos);
    requestArrange(store, "mouse-up-move-to-table-scroll");
  }
}


/** Align the grabbed cell with the pointer. Validate the entire destination before changing any
 * holder, since attaching the first item can re-sort the table or change a second linked row. */
function mouseUpHandler_moving_toTable_attachmentCell(store: StoreContextModel, activeItem: PositionalItem, tableVe: VisualElement) {
  const path = VeFns.veToPath(tableVe);
  const rowNumber = store.perVe.getMoveOverRowNumber(path);
  const column = store.perVe.getMoveOverColAttachmentNumber(path) + 1;
  const items = orderedGroupMoveItems(activeItem);
  const sources = MouseActionState.getMoveRollback() ?? [];
  const sourceByHolder = new Map(sources.filter(entry => entry.field).map(entry => [entry.parentId, entry]));
  const sourceRows = new Map(sources.map(entry => [entry.id, entry.tableRow]));
  const activeRow = sourceRows.get(activeItem.id);
  const activeIndex = items.findIndex(item => item.id == activeItem.id);
  const movingIds = new Set(items.map(item => item.id));
  const rows = TableFns.tableVisibleRows(store, tableVe);
  const table = asTabularItem(tableVe.displayItem);
  const targets = new Set<string>();
  const placements: Array<{ item: Item, holder: AttachmentsItem, field: string, ordering: Uint8Array }> = [];
  const reject = (message: string) => {
    rollbackInvalidMove(store);
    MouseActionState.set(null);
    showMoveDropRejectedMessage(store, message);
    arrangeNow(store, "mouse-up-reject-column-drop");
  };
  const group = MouseActionState.getGroupMoveItems();
  if (group?.length && group.length != items.length) { return reject(CANT_DROP_HERE_MESSAGE); }
  for (const [i, item] of items.entries()) {
    const sourceRow = sourceRows.get(item.id);
    const offset = activeRow != null && sourceRow != null ? sourceRow - activeRow : i - activeIndex;
    const row = rows[rowNumber + offset];
    if (!row || !isAttachmentsItem(row.displayItem) || !canChangeAttachments(store, row.displayItem)) {
      return reject(items.length == 1 ? CANT_DROP_HERE_MESSAGE : "Choose a column with room for every selected item.");
    }
    const holder = asAttachmentsItem(row.displayItem);
    const cell = tabularRow(table, row.item, holder).cells[column];
    if (cell?.kind != "field" || targets.has(holder.id)) {
      return reject(items.length == 1 ? "Choose an empty cell." : "Choose an empty cell for every selected item.");
    }
    if (wouldCreateRelationshipCycle(movingIds, holder.id)) {
      return reject("Can't drop an item inside itself");
    }
    // The server still has the source fields until the individual updates are saved.
    const source = sourceByHolder.get(holder.id);
    if (source && source.id != item.id && fieldKey(fieldName(source.field)) == fieldKey(cell.name)) {
      return reject("Choose cells that don't overlap the original selection.");
    }
    targets.add(holder.id);
    placements.push({ item, holder, ...cellPlacement(holder, cell) });
  }
  const ops: Array<MovePersistOperation> = [];
  for (const { item, holder, field, ordering } of placements) {
    item.field = field;
    itemState.moveToNewParent(item, holder.id, RelationshipToParent.Attachment, ordering);
    enqueueUpdateItem(ops, store, item);
  }
  scheduleMoveCommit(store, ops, "mouse-up-move-to-table-attachment");
}


function finalizeMouseUp(store: StoreContextModel) {
  cleanupAndPersistPlaceholders(store);
  maybeDeleteComposite(store)
}

function handleSelectionMouseUp(store: StoreContextModel) {
  const marqueeShown = store.overlay.selectionMarqueePx.get() != null;
  store.overlay.selectionMarqueePx.set(null);
  if (!marqueeShown) { return; }

  store.overlay.selectionRootPath.set(MouseActionState.getSelectionRootPath()!);
  store.overlay.selectedVeids.set(marqueeSelection(store));
  arrangeNow(store, "mouse-up-finish-selection");
}


async function maybeDeleteComposite(store: StoreContextModel) {
  if (MouseActionState.empty()) { return; }
  if (MouseActionState.getStartCompositeItem() == null) { return; }

  const compositeItem = MouseActionState.getStartCompositeItem()!;
  const compositeItemParent = itemState.getAsContainerItem(compositeItem.parentId);
  if (compositeItemParent == null) {
    MouseActionState.setStartCompositeItem(null);
    return;
  }
  if (compositeItem.computed_children.length == 0) {
    itemState.delete(compositeItem.id);
    server.deleteItem(compositeItem.id);
    MouseActionState.setStartCompositeItem(null);
    return;
  }
  if (CompositeFns.showTitle(compositeItem)) {
    MouseActionState.setStartCompositeItem(null);
    return;
  }
  if (compositeItem.computed_children.length != 1) {
    MouseActionState.setStartCompositeItem(null);
    return;
  }
  const child = itemState.get(compositeItem.computed_children[0])!;
  if (!isPositionalItem(child)) { panic("maybeDeleteComposite: child is not positional."); }
  child.parentId = compositeItem.parentId;
  child.pinnedTo = compositeItem.pinnedTo;
  asPositionalItem(child).spatialPositionGr = compositeItem.spatialPositionGr;
  compositeItem.computed_children = [];
  compositeItemParent.computed_children.push(child.id);
  itemState.delete(compositeItem.id);
  itemState.sortChildren(compositeItemParent.id);

  serverOrRemote.updateItem(child);
  server.deleteItem(compositeItem.id);
}


function cleanupAndPersistPlaceholders(store: StoreContextModel) {
  if (MouseActionState.empty()) { return; }
  if (MouseActionState.getStartAttachmentsItem() == null) { return; }

  if (MouseActionState.getNewPlaceholderItem() != null) {
    server.addItem(MouseActionState.getNewPlaceholderItem()!, null);
  }

  const placeholderParent = MouseActionState.getStartAttachmentsItem()!;

  for (const attachmentId of [...placeholderParent.computed_attachments].reverse()) {
    const attachment = itemState.get(attachmentId)!;
    if (attachment == null) { panic("cleanupAndPersistPlaceholders: no attachment."); }
    if (attachment.field) { continue; }
    if (!isPlaceholder(attachment)) {
      break;
    }
    server.deleteItem(attachment.id);
    itemState.delete(attachment.id);
  }

  MouseActionState.setNewPlaceholderItem(null);
  MouseActionState.setStartAttachmentsItem(null);
}

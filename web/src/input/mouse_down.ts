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

import { AttachmentsItem, asAttachmentsItem } from "../items/base/attachments-item";
import { itemCanEdit } from "../items/base/capabilities-item";
import { ClientOnlyItemKind, Item, ItemType } from "../items/base/item";
import { CompositeFns, CompositeItem, asCompositeItem, isComposite } from "../items/composite-item";
import { isTable, TableFns } from "../items/table-item";
import { arrangeNow } from "../layout/arrange";
import { popupUsesParentBlockCoordinates } from "../layout/arrange/popup";
import { HitboxFlags } from "../layout/hitbox";
import { navigateBack, navigateUp } from "../layout/navigation";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { VesCache } from "../layout/ves-cache";
import { VisualElement, VisualElementFlags, VisualElementPath, VeFns, veFlagIsRoot, isTableView } from "../layout/visual-element";
import { StoreContextModel } from "../store/StoreProvider";
import { itemState } from "../store/ItemState";
import { BoundingBox, boundingBoxFromDOMRect, isInside } from "../util/geometry";
import { UMBRELLA_PAGE_UID } from "../util/uid";
import { HitInfo, HitInfoFns } from "./hit";
import { answerVeMaybe, offerDetachToEditAt } from "./answer_detach";
import { mouseMove_handleNoButtonDown } from "./mouse_move";
import { DoubleClickState, CursorEventState, MouseAction, MouseActionState, UserSettingsMoveState, ClickState } from "./state";
import { canDragFieldHeading, dragFieldHeading } from "./column_drag";
import { selectionClickFromModifiers } from "./click_selection";
import { ArrangeAlgorithm, PageFns, asPageItem, isPage, pageUsesEmbeddedInteractiveMode } from "../items/page-item";
import { GRID_SIZE, NATURAL_BLOCK_SIZE_PX, PAGE_DOCUMENT_LEFT_MARGIN_BL, PAGE_DOCUMENT_RIGHT_MARGIN_BL } from "../constants";
import { toolbarPopupBoxBoundsPx } from "../components/toolbar/Toolbar_Popup";
import { NETWORK_STATUS_INDICATOR_ID } from "../components/toolbar/Toolbar_NetworkStatus";
import { getToolbarFocusItem } from "../components/toolbar/toolbarFocus";
import { serverOrRemote } from "../server";
import { commitActiveTextEdit } from "./edit";
import { isRating } from "../items/rating-item";
import { DividerFns, isDivider } from "../items/divider-item";
import { isAnswerOrInAnswer, isWork, WorkFns } from "../items/work-item";
import { isLink } from "../items/link-item";
import { MouseEventActionFlags } from "./enums";
import { isNote, NoteFns } from "../items/note-item";
import { FileFns, isFile } from "../items/file-item";
import { TextFns, isText } from "../items/text-item";
import { closestCaretPositionToClientPx, EditElementType, getCaretPosition, getEditPathInfoForNode, resolveTextRangePosition, setCaretPosition } from "../util/caret";
import { isPassword, PasswordFns } from "../items/password-item";
import { ImageFns, isImage } from "../items/image-item";
import { commitActiveToolbarTitleEdit } from "./toolbar_title";
import { isInsideDocumentPageClickContext, isReadOnlyDocumentPageOrInsideOne } from "../items/base/item-common-fns";
import { ReadOnlyDocumentHandlePress, readOnlyDocumentHandleVeMaybe } from "./document_move_out";
import { NativeTextSelectionState } from "./native_text_selection";
import { documentNoteBodyClick, isNoteInsideDocumentArrangedPage, noteBodyClick, readOnlyDocumentNoteBodyClick } from "./document_note_hit";
import { isQueryItem, isQuerySearchResultsPage, isTranscriptMoveInFlight } from "../items/query-item";


export const MOUSE_LEFT = 0;
export const MOUSE_RIGHT = 2;


function owningQueryChatPathMaybe(focusPath: string): string | null {
  let path: string | null = focusPath;
  while (path != null && path != "" && path != UMBRELLA_PAGE_UID) {
    const ve = VesCache.current.readNode(path);
    if (ve == null) {
      return null;
    }
    if (ve.displayItem.clientOnlyKind == ClientOnlyItemKind.QueryChatPage) {
      const parentPath = ve.parentPath;
      if (parentPath == null) {
        return null;
      }
      const parentVe = VesCache.current.readNode(parentPath);
      return parentVe != null && isQueryItem(parentVe.displayItem) ? parentPath : null;
    }
    path = ve.parentPath;
  }
  return null;
}


function dragOffsetBoundsRelativeToDesktopPx(store: StoreContextModel, visualElement: VisualElement): BoundingBox {
  if (!isPage(visualElement.displayItem) || !visualElement.viewportBoundsPx) {
    return VeFns.veBoundsRelativeToDesktopPx(store, visualElement);
  }

  const viewportBoundsPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, visualElement);
  const titleHeightPx = visualElement.boundsPx.h - visualElement.viewportBoundsPx.h;
  return {
    x: viewportBoundsPx.x,
    y: viewportBoundsPx.y - titleHeightPx,
    w: visualElement.boundsPx.w,
    h: visualElement.boundsPx.h,
  };
}

function isDirectChildOfDocumentArrangedPage(visualElement: VisualElement): boolean {
  if (visualElement.parentPath == null) {
    return false;
  }

  const parent = VesCache.current.readNode(visualElement.parentPath);
  return parent != null &&
    isPage(parent.displayItem) &&
    asPageItem(parent.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Document;
}

function isChildOfCompositeInDocumentArrangedPage(visualElement: VisualElement): boolean {
  if (visualElement.parentPath == null) {
    return false;
  }

  const parent = VesCache.current.readNode(visualElement.parentPath);
  return parent != null &&
    isComposite(parent.displayItem) &&
    isDirectChildOfDocumentArrangedPage(parent);
}

function shouldAllowReadOnlyDocumentNoteTextSelection(hitVe: VisualElement, hitInfo: ReturnType<typeof HitInfoFns.hit>): boolean {
  return selectionClickFromModifiers() == null && readOnlyDocumentNoteBodyClick(hitVe, hitInfo);
}

/**
 * The path of the read-only document table cell (row or attachment note) whose text is under the pointer, if a press
 * there should start a text selection.
 */
function readOnlyDocumentTableCellPathAtPointer(hitInfo: ReturnType<typeof HitInfoFns.hit>): string | null {
  if (selectionClickFromModifiers() != null) { return null; }
  // Not HorizontalResize: a column's resize zone is centred on its edge, so it overlaps the start of the next column's
  // text. A press on the text itself selects; the zone's blank side still resizes the column.
  const controlHitboxes =
    HitboxFlags.Resize |
    HitboxFlags.OpenPopup |
    HitboxFlags.OpenAttachment |
    HitboxFlags.Expand |
    HitboxFlags.TableColumnContextMenu;
  if (hitInfo.hitboxType & controlHitboxes) { return null; }
  const clientPx = CursorEventState.getLatestClientPx();
  const title = document.elementFromPoint(clientPx.x, clientPx.y)?.closest('[id$=":title"]');
  if (!(title instanceof HTMLElement) || title.closest("[data-infumap-read-only-document]") == null) { return null; }
  const path = title.id.slice(0, -":title".length);
  const ve = VesCache.current.readNode(path);
  if (ve == null || ve.col == null || !(ve.flags & VisualElementFlags.InsideTable) || !isNote(ve.displayItem) ||
      itemCanEdit(ve.displayItem)) {
    return null;
  }
  return path;
}

/** What a long hold on an item does where it isn't dragged: mostly, edit it. Whether it does anything. */
function editOnLongHold(store: StoreContextModel, hitVe: VisualElement, hitInfo: HitInfo): boolean {
  const activeElementPath = VeFns.veToPath(hitVe);
  const overDisplayItem = hitVe.displayItem;
  // A long hold on the row heading edits it. In a narrow column the menu hitbox covers the whole heading,
  // so this is the only way to edit it there. Not from a column resize handle, whose meta has no column extent.
  const columnHeaderMeta = (hitInfo.hitboxType & (HitboxFlags.TableColumnContextMenu | HitboxFlags.ContentEditable)) &&
    !(hitInfo.hitboxType & HitboxFlags.HorizontalResize) &&
    hitInfo.overElementMeta?.colNum != null && hitInfo.overElementMeta.startBl != null
    ? hitInfo.overElementMeta
    : null;
  if (columnHeaderMeta != null && isPage(overDisplayItem) && isTableView(hitVe)) {
    PageFns.handleClick(hitVe, HitboxFlags.ContentEditable, store, columnHeaderMeta);
  } else if (isPage(overDisplayItem) &&
    (hitVe.linkItemMaybe?.overrideArrangeAlgorithm ?? asPageItem(overDisplayItem).arrangeAlgorithm) == ArrangeAlgorithm.Calendar &&
    hitVe.calendarMiniDayLayouts.length > 0 &&
    !!(hitVe.flags & VisualElementFlags.ShowChildren)) {
    // The embedded calendar shows a date range instead of an editable page title.
    store.history.setFocus(activeElementPath);
    arrangeNow(store, "mouse-long-hold-focus-embedded-calendar");
  } else if (isPage(overDisplayItem) && !veFlagIsRoot(hitVe.flags)) {
    PageFns.handleEditTitleClick(hitVe, store);
  } else if (isRating(overDisplayItem)) {
    store.history.setFocus(activeElementPath);
  } else if (isDivider(overDisplayItem)) {
    DividerFns.handleClick(hitVe, store, true);
  } else if (isWork(overDisplayItem)) {
    WorkFns.handleClick(hitVe, store, true);
  } else if (isTable(overDisplayItem)) {
    ClickState.setLinkWasClicked(false);
    TableFns.handleClick(hitVe, columnHeaderMeta, store, true);
  } else if (isComposite(overDisplayItem)) {
    ClickState.setLinkWasClicked(false);
    CompositeFns.handleClick(hitVe, store, true);
  } else if (isNote(overDisplayItem)) {
    ClickState.setLinkWasClicked(false);
    NoteFns.handleClick(hitVe, store, true);
  } else if (isFile(overDisplayItem)) {
    ClickState.setLinkWasClicked(false);
    FileFns.handleClick(hitVe, store, true);
  } else if (isText(overDisplayItem)) {
    ClickState.setLinkWasClicked(false);
    TextFns.handleClick(hitVe, store, true);
  } else if (isPassword(overDisplayItem)) {
    ClickState.setLinkWasClicked(false);
    PasswordFns.handleClick(hitVe, store, true);
  } else if (isImage(overDisplayItem)) {
    ClickState.setLinkWasClicked(false);
    ImageFns.handleEditClick(hitVe, store);
  } else {
    return false;
  }
  return true;
}

function shouldEditDocumentNoteOnMouseDown(hitVe: VisualElement, hitInfo: ReturnType<typeof HitInfoFns.hit>): boolean {
  // Not an answer, which is read-only: a press on one is a click, which focuses it, or offers Detach once it's focused.
  return selectionClickFromModifiers() == null &&
    itemCanEdit(VeFns.treeItem(hitVe)) &&
    !isAnswerOrInAnswer(hitVe.displayItem) &&
    documentNoteBodyClick(hitVe, hitInfo);
}

function startLinearNoteTextSelection(hitVe: VisualElement): MouseEventActionFlags {
  const element = document.getElementById(VeFns.veToPath(hitVe) + ":title");
  if (element == null) { return MouseEventActionFlags.PreventDefault; }
  const clientPx = CursorEventState.getLatestClientPx();
  const target = document.elementFromPoint(clientPx.x, clientPx.y);
  if (target != null && element.contains(target)) {
    return MouseEventActionFlags.None;
  }

  // Guards and inter-paragraph gaps must not put the caret in the page itself.
  // Start an explicit selection drag from the nearest text position instead.
  setCaretPosition(element, closestCaretPositionToClientPx(element, clientPx));
  NativeTextSelectionState.startMarginSelectionDrag(element);
  return MouseEventActionFlags.PreventDefault;
}

function continueCompositeNoteEditingOnMouseDown(store: StoreContextModel): MouseEventActionFlags | null {
  const editingInfo = store.overlay.textEditInfo();
  if (editingInfo?.itemType != ItemType.Note || selectionClickFromModifiers() != null ||
      ClickState.getLinkWasClicked() || store.overlay.contextMenuInfo.get() != null ||
      store.overlay.tableColumnContextMenuInfo.get() != null || store.overlay.editUserSettingsInfo.get() != null) {
    return null;
  }
  const parentPath = VeFns.parentPath(editingInfo.itemPath);
  const parentVe = parentPath == null ? null : VesCache.current.readNode(parentPath);
  if (parentVe == null || !isComposite(parentVe.displayItem)) { return null; }

  const hitInfo = HitInfoFns.hit(store, CursorEventState.getLatestDesktopPx(store), [], false);
  const hitVe = HitInfoFns.getHitVe(hitInfo);
  if (hitVe.parentPath != parentPath || !noteBodyClick(hitVe, hitInfo) ||
      !itemCanEdit(hitVe.displayItem) || !itemCanEdit(VeFns.treeItem(hitVe))) {
    return null;
  }

  ClickState.setLinkWasClicked(false);
  DoubleClickState.preventDoubleClick();
  MouseActionState.set(null);
  store.anItemIsMoving.set(false);
  store.anItemIsResizing.set(false);
  if (store.overlay.selectedVeids.get()?.length) {
    store.overlay.selectedVeids.set([]);
  }
  // Switching the edit target flushes the previous note while keeping the
  // composite in text-edit mode, before its body can start a composite drag.
  NoteFns.handleClick(hitVe, store, true);
  return startLinearNoteTextSelection(hitVe);
}

function extendLinearTextSelectionOnShiftClick(store: StoreContextModel): boolean {
  if (!CursorEventState.get().shiftDown ||
      store.overlay.contextMenuInfo.get() != null ||
      store.overlay.tableColumnContextMenuInfo.get() != null ||
      store.overlay.editUserSettingsInfo.get() != null ||
      isInsideToolbarControlArea(store)) {
    return false;
  }

  const selection = window.getSelection();
  if (selection?.anchorNode == null) { return false; }
  const anchorPath = getEditPathInfoForNode(selection.anchorNode);
  if (anchorPath == null || anchorPath.type != EditElementType.Title) { return false; }
  const anchorVe = VesCache.current.readNode(anchorPath.path);
  if (anchorVe == null || !isNote(anchorVe.displayItem)) { return false; }
  const parentVe = anchorVe.parentPath == null ? null : VesCache.current.readNode(anchorVe.parentPath);
  if (!isNoteInsideDocumentArrangedPage(anchorVe) &&
      (parentVe == null || !isComposite(parentVe.displayItem))) {
    return false;
  }

  const hitInfo = HitInfoFns.hit(store, CursorEventState.getLatestDesktopPx(store), [], false, true, true);
  const hitVe = HitInfoFns.getHitVe(hitInfo);
  if (!noteBodyClick(hitVe, hitInfo) ||
      hitVe.parentPath != anchorVe.parentPath) {
    return false;
  }

  // Keep the existing edit session so cross-paragraph editing still goes through
  // the structural text guards. Never carry a selection into a different editor.
  const editingInfo = store.overlay.textEditInfo();
  if (editingInfo != null &&
      (editingInfo.itemType != ItemType.Note || editingInfo.itemPath != anchorPath.path)) {
    return false;
  }

  const targetElement = document.getElementById(VeFns.veToPath(hitVe) + ":title");
  if (targetElement == null) { return false; }
  const focusOffset = closestCaretPositionToClientPx(targetElement, CursorEventState.getLatestClientPx());
  const focus = resolveTextRangePosition(targetElement, focusOffset);

  // Preserve the anchor (not the ordered range start) for backward selections
  // and repeated Shift-clicks. Do not focus or re-render either paragraph here.
  selection.setBaseAndExtent(selection.anchorNode, selection.anchorOffset, focus.node, focus.offset);
  ClickState.setLinkWasClicked(false);
  DoubleClickState.preventDoubleClick();
  MouseActionState.set(null);
  store.anItemIsMoving.set(false);
  store.anItemIsResizing.set(false);
  return true;
}

function toggleCompositeCollapseOnMouseDownMaybe(store: StoreContextModel, hitInfo: ReturnType<typeof HitInfoFns.hit>): boolean {
  if (!hitInfo.overElementMeta?.compositeContentCollapse) {
    return false;
  }
  if (!(hitInfo.hitboxType & HitboxFlags.Expand) && !(hitInfo.compositeHitboxTypeMaybe & HitboxFlags.Expand)) {
    return false;
  }

  const hitVe = HitInfoFns.getHitVe(hitInfo);
  const compositeVe = isComposite(hitVe.displayItem)
    ? hitVe
    : HitInfoFns.getCompositeContainerVe(hitInfo);
  if (compositeVe == null) {
    return false;
  }

  const compositeVeid = VeFns.veidFromVe(compositeVe);
  store.perItem.setCompositeIsCollapsed(
    compositeVeid,
    !store.perItem.getCompositeIsCollapsed(compositeVeid)
  );
  ClickState.setLinkWasClicked(false);
  DoubleClickState.preventDoubleClick();
  arrangeNow(store, "mouse-down-toggle-composite-collapse");
  return true;
}

function onePxSizeBlForPageChild(parentPage: ReturnType<typeof asPageItem>, parentVe: VisualElement) {
  if (parentPage.arrangeAlgorithm == ArrangeAlgorithm.Document && parentVe.childAreaBoundsPx != null) {
    const totalWidthBl = parentPage.docWidthBl + PAGE_DOCUMENT_LEFT_MARGIN_BL + PAGE_DOCUMENT_RIGHT_MARGIN_BL;
    const scale = parentVe.childAreaBoundsPx.w / (totalWidthBl * NATURAL_BLOCK_SIZE_PX.w);
    return {
      x: 1.0 / (NATURAL_BLOCK_SIZE_PX.w * scale),
      y: 1.0 / (NATURAL_BLOCK_SIZE_PX.h * scale),
    };
  }

  const containerInnerDimBl = PageFns.calcInnerSpatialDimensionsBl(parentPage);
  return {
    x: containerInnerDimBl.w / parentVe.childAreaBoundsPx!.w,
    y: containerInnerDimBl.h / parentVe.childAreaBoundsPx!.h
  };
}


function isInsideElementClientBounds(elementId: string): boolean {
  const element = document.getElementById(elementId);
  if (!element) { return false; }

  const bounds = boundingBoxFromDOMRect(element.getBoundingClientRect());
  return !!bounds && isInside(CursorEventState.getLatestClientPx(), bounds);
}


/**
 * Whether or not the mouse cursor is inside the non-title part of the toolbar.
 */
function isInsideToolbarControlArea(store: StoreContextModel): boolean {
  // Attachments of the pages whose titles are in the toolbar are rendered above it.
  if (HitInfoFns.isOverTopTitledPageAttachment(store, CursorEventState.getLatestDesktopPx(store))) { return false; }
  return isInsideElementClientBounds("toolbarRightSectionDiv") ||
    isInsideElementClientBounds("toolbarItemOptionsDiv");
}

/**
 * A right click while a read-only document (e.g. a text file shown as a document) has the caret or a selection ends
 * it and focuses the page, or the popup, without going back: the same as a right click while editing a document's text
 * (setTextEditInfo). Clicking in such a document's text gives its page body the keyboard focus, which shows the caret.
 */
function endReadOnlyDocumentCaretMaybe(store: StoreContextModel): boolean {
  const active = document.activeElement;
  if (!(active instanceof HTMLElement) || !active.isContentEditable ||
      active.closest("[data-infumap-read-only-document]") == null) {
    return false;
  }
  window.getSelection()?.removeAllRanges();
  active.blur();
  const popupPath = store.history.currentPopupSpec()?.vePath ?? null;
  const focusPath = popupPath ?? store.history.currentPagePath();
  if (focusPath != null) { store.history.setFocus(focusPath); }
  arrangeNow(store, "mouse-right-end-read-only-document-caret");
  return true;
}

function clearNativeTextSelectionMaybe(): boolean {
  const selection = window.getSelection();
  if (selection == null || selection.rangeCount == 0 || selection.isCollapsed) {
    return false;
  }

  selection.removeAllRanges();
  return true;
}


export async function mouseDownHandler(store: StoreContextModel, buttonNumber: number): Promise<MouseEventActionFlags> {
  let defaultResult = MouseEventActionFlags.PreventDefault;
  // Text edit is committed before the desktop handlers run. Move-out handles were hidden, so must not start a drag.
  const wasTextEditing = store.overlay.textEditInfo() != null;

  if (buttonNumber != MOUSE_LEFT && (endReadOnlyDocumentCaretMaybe(store) || clearNativeTextSelectionMaybe())) {
    NativeTextSelectionState.clear();
    return defaultResult;
  }

  NativeTextSelectionState.clear();

  if (store.history.currentPageVeid() == null) { return defaultResult; }

  // The network status dialog stops mouse downs inside it, so one that gets here is outside it. As with the other
  // toolbar popups, it closes, and the mouse down is then handled as usual. One on the indicator is left to the
  // indicator's click handler, which toggles the dialog.
  if (store.overlay.networkOverlayVisible.get()) {
    const indicator = document.getElementById(NETWORK_STATUS_INDICATOR_ID);
    if (indicator == null ||
        !isInside(CursorEventState.getLatestClientPx(), boundingBoxFromDOMRect(indicator.getBoundingClientRect())!)) {
      store.overlay.networkOverlayVisible.set(false);
    }
  }

  // Popups associated with the toolbar.
  if (store.overlay.toolbarPopupInfoMaybe.get() != null) {
    if (isInside(CursorEventState.getLatestClientPx(), toolbarPopupBoxBoundsPx(store))) {
      // if mouse down is inside popup bounds, this is not handled by the global handler.
      return MouseEventActionFlags.None;
    }
    if (ClickState.getButtonClickBoundsPx()! != null &&
      isInside(CursorEventState.getLatestClientPx(), ClickState.getButtonClickBoundsPx()!) &&
      buttonNumber == MOUSE_LEFT) {
      // if mouse down is inside button of opened popup, this is handled in the relevant button click handler.
      ClickState.setButtonClickBoundsPx(null);
      return MouseEventActionFlags.None;
    }
    store.overlay.toolbarPopupInfoMaybe.set(null);
    store.touchToolbar();
    arrangeNow(store, "mouse-down-close-toolbar-popup");
    const toolbarFocusItem = getToolbarFocusItem(store);
    if (itemCanEdit(toolbarFocusItem)) {
      serverOrRemote.updateItem(toolbarFocusItem);
    }
    if (buttonNumber != MOUSE_LEFT) { return defaultResult; } // finished handling in the case of right click.
  }


  // Page Title Edit
  const toolbarTitleDivs = (() => {
    let result: HTMLElement[] = [];
    const TOO_MANY_TITLE_DIVS = 100;
    for (let i = 0; i < TOO_MANY_TITLE_DIVS; ++i) {
      const toolbarTitleDiv = document.getElementById(`toolbarTitleDiv-${i}`)!;
      if (!toolbarTitleDiv) { break; }
      result.push(toolbarTitleDiv);
    }
    return result;
  })();
  const toolbarTrailingTitleEditArea = document.getElementById("toolbarTrailingTitleEditArea");
  const saveActiveTitleDivState = () => {
    if (!(document.activeElement instanceof HTMLElement) || !document.activeElement.isContentEditable) {
      return;
    }
    let selection = window.getSelection();
    if (selection != null) { selection.removeAllRanges(); }
    commitActiveToolbarTitleEdit(store);
  }
  const exitToolbarTitleEdit = (): MouseEventActionFlags => {
    saveActiveTitleDivState();
    arrangeNow(store, "mouse-down-exit-toolbar-title-edit");
    return MouseEventActionFlags.None;
  }
  const focusToolbarTitleAt = (idx: number, caretPosition: number, shouldPlaceCaret: boolean) => {
    let ttpPath = store.topTitledPages.get()[idx];
    setTimeout(() => {
      store.history.setFocus(ttpPath);
      arrangeNow(store, shouldPlaceCaret ? "mouse-down-switch-toolbar-title-focus" : "mouse-down-switch-toolbar-focus");
      const newToolbarTitleDiv = shouldPlaceCaret ? document.getElementById(`toolbarTitleDiv-${idx}`) : null;
      if (newToolbarTitleDiv) {
        setCaretPosition(newToolbarTitleDiv as HTMLElement, caretPosition);
      }
    }, 0);
  }
  // Attachments of the pages whose titles are in the toolbar straddle its bottom edge, and are rendered above it.
  const isOverToolbarAttachment = CursorEventState.getLatestDesktopPx(store).y < 0 &&
    HitInfoFns.isOverTopTitledPageAttachment(store, CursorEventState.getLatestDesktopPx(store));
  // A press elsewhere on the desktop closes the "/" menu in mouseLeftDownHandler, but toolbar presses return before
  // that, so it is closed here for them. The press still goes to the toolbar control.
  if (store.overlay.contextMenuInfo.get() != null &&
      CursorEventState.getLatestDesktopPx(store).y < 0 && !isOverToolbarAttachment) {
    store.overlay.contextMenuInfo.set(null);
  }
  for (let i = 0; i < toolbarTitleDivs.length && !isOverToolbarAttachment; ++i) {
    const toolbarTitleDiv = toolbarTitleDivs[i];
    const canEditToolbarTitle = toolbarTitleDiv.isContentEditable;
    const titleBounds = boundingBoxFromDOMRect(toolbarTitleDiv.getBoundingClientRect())!;
    if (isInside(CursorEventState.getLatestClientPx(), titleBounds)) {
      if (document.activeElement!.id.includes("toolbarTitleDiv")) {
        if (buttonNumber != MOUSE_LEFT) {
          return exitToolbarTitleEdit();
        }
        if (document.activeElement!.id == `toolbarTitleDiv-${i}`) {
          return MouseEventActionFlags.None;
        }
        saveActiveTitleDivState();
      } else if (buttonNumber != MOUSE_LEFT) {
        return defaultResult;
      }
      const caretPosition = canEditToolbarTitle ? getCaretPosition(toolbarTitleDiv) : 0;
      focusToolbarTitleAt(i, caretPosition, canEditToolbarTitle);
      return MouseEventActionFlags.None;
    }
  }
  if (toolbarTrailingTitleEditArea && toolbarTitleDivs.length > 0 && !isOverToolbarAttachment) {
    const trailingBounds = boundingBoxFromDOMRect(toolbarTrailingTitleEditArea.getBoundingClientRect())!;
    if (isInside(CursorEventState.getLatestClientPx(), trailingBounds)) {
      const lastToolbarTitleIdx = toolbarTitleDivs.length - 1;
      const lastToolbarTitleDiv = toolbarTitleDivs[lastToolbarTitleIdx];
      const canEditToolbarTitle = lastToolbarTitleDiv.isContentEditable;
      const caretPosition = lastToolbarTitleDiv.innerText.length;
      if (document.activeElement!.id.includes("toolbarTitleDiv")) {
        if (buttonNumber != MOUSE_LEFT) {
          return exitToolbarTitleEdit();
        }
        if (document.activeElement!.id == `toolbarTitleDiv-${lastToolbarTitleIdx}`) {
          setTimeout(() => { setCaretPosition(lastToolbarTitleDiv, caretPosition); }, 0);
          return MouseEventActionFlags.None;
        }
        saveActiveTitleDivState();
      } else if (buttonNumber != MOUSE_LEFT) {
        return defaultResult;
      }
      focusToolbarTitleAt(lastToolbarTitleIdx, caretPosition, canEditToolbarTitle);
      return MouseEventActionFlags.None;
    }
  }
  // If here, click was NOT inside a toolbar title div. If one is active, update the page item.
  if (document.activeElement!.id.includes("toolbarTitleDiv")) {
    defaultResult = exitToolbarTitleEdit();
    if (buttonNumber != MOUSE_LEFT) { return defaultResult; } // finished handling in the case of right click.
  }

  // Toolbar titles were handled above; remaining toolbar clicks belong to its
  // controls, never to scrolled content or document text selection underneath.
  if (CursorEventState.getLatestDesktopPx(store).y < 0 && !isOverToolbarAttachment) {
    return store.overlay.textEditInfo() ? MouseEventActionFlags.PreventDefault : MouseEventActionFlags.None;
  }


  // Extend from the live anchor before leaving an editor clears its selection.
  if (buttonNumber == MOUSE_LEFT && extendLinearTextSelectionOnShiftClick(store)) {
    return MouseEventActionFlags.PreventDefault;
  }

  // Editing text using a content editable div (variety of item types).
  if (store.overlay.textEditInfo()) {
    if (isInsideToolbarControlArea(store)) { return MouseEventActionFlags.PreventDefault; }

    const editingItemPathForGate = store.overlay.textEditInfo()!.itemPath;
    const editingItemForGate = itemState.get(VeFns.veidFromPath(editingItemPathForGate).itemId);
    if (store.user.getUserMaybe() == null || !itemCanEdit(editingItemForGate)) {
      store.overlay.toolbarPopupInfoMaybe.set(null);
      store.overlay.setTextEditInfo(store.history, null);
      arrangeNow(store, "mouse-down-end-text-edit-readonly");
      if (buttonNumber != MOUSE_LEFT) { return defaultResult; } // finished handling in the case of right click.
      defaultResult = MouseEventActionFlags.None;
    }

    else {
      const editingItemPath = store.overlay.textEditInfo()!.itemPath;
      const editingDomId = store.overlay.textEditInfo()!.colNum != null
        ? editingItemPath + ":col" + store.overlay.textEditInfo()!.colNum
        : editingItemPath + ":title";
      const editingDomEl = document.getElementById(editingDomId);
      // A fixed height note scrolls its editor, which then extends past the visible area. Only the visible
      // part places the caret, and its scrollbar is left to the browser rather than ending the edit.
      const editingClipEl = editingDomEl?.closest("[data-edit-clip]") as HTMLElement | null;
      if (editingClipEl && buttonNumber == MOUSE_LEFT) {
        const clipRect = editingClipEl.getBoundingClientRect();
        const clientPx = CursorEventState.getLatestClientPx();
        if (isInside(clientPx, boundingBoxFromDOMRect(clipRect)!) &&
          clientPx.x >= clipRect.left + editingClipEl.clientLeft + editingClipEl.clientWidth &&
          !(HitInfoFns.hit(store, CursorEventState.getLatestDesktopPx(store), [], false).hitboxType & HitboxFlags.Resize)) {
          MouseActionState.set(null);
          return MouseEventActionFlags.None;
        }
      }
      const editingClickBounds = (() => {
        if (!editingDomEl) { return null; }
        const editorBounds = boundingBoxFromDOMRect(editingDomEl.getBoundingClientRect())!;
        if (!editingClipEl) { return editorBounds; }
        const clipBounds = boundingBoxFromDOMRect(editingClipEl.getBoundingClientRect())!;
        const x = Math.max(editorBounds.x, clipBounds.x);
        const y = Math.max(editorBounds.y, clipBounds.y);
        return {
          x, y,
          w: Math.max(0, Math.min(editorBounds.x + editorBounds.w, clipBounds.x + clipBounds.w) - x),
          h: Math.max(0, Math.min(editorBounds.y + editorBounds.h, clipBounds.y + clipBounds.h) - y),
        };
      })();
      if (editingClickBounds && isInside(CursorEventState.getLatestClientPx(), editingClickBounds) &&
        buttonNumber == MOUSE_LEFT) {
        const hitInfo = HitInfoFns.hit(store, CursorEventState.getLatestDesktopPx(store), [], false);
        // The column menu arrow is rendered inside the heading it belongs to, but clicking it isn't placing a caret.
        if (!(hitInfo.hitboxType & (HitboxFlags.Resize | HitboxFlags.WidthResize | HitboxFlags.TableColumnContextMenu))) {
          store.anItemIsMoving.set(false);
          store.anItemIsResizing.set(false);
          MouseActionState.set(null);
          if (shouldEditDocumentNoteOnMouseDown(HitInfoFns.getHitVe(hitInfo), hitInfo)) {
            return startLinearNoteTextSelection(HitInfoFns.getHitVe(hitInfo));
          }
          return MouseEventActionFlags.None;
        }
      }

      if (buttonNumber == MOUSE_LEFT) {
        const compositeEditResult = continueCompositeNoteEditingOnMouseDown(store);
        if (compositeEditResult != null) { return compositeEditResult; }
      }

      const editingItemType = store.overlay.textEditInfo()!.itemType;
      const editingItem = itemState.get(VeFns.veidFromPath(editingItemPath).itemId);
      const editingPageVe = editingItemType == ItemType.Page ? VesCache.current.readNode(editingItemPath) : null;
      const editingPageIsEmbeddedInteractive =
        editingItemType == ItemType.Page &&
        ((!!editingPageVe && !!(editingPageVe.flags & VisualElementFlags.EmbeddedInteractiveRoot)) ||
          (!!editingItem && isPage(editingItem) && pageUsesEmbeddedInteractiveMode(asPageItem(editingItem))));
      const focusRootPageOnRightClick =
        buttonNumber != MOUSE_LEFT &&
        (editingItemType == ItemType.Note ||
          editingItemType == ItemType.File ||
          editingItemType == ItemType.Text ||
          editingItemType == ItemType.Password ||
          editingItemType == ItemType.Table ||
          editingItemType == ItemType.Composite ||
          editingPageIsEmbeddedInteractive);
      // Ending the edit focuses the current page (or the popup), so this is applied after it. Read before the commit,
      // while the scene still has the edited item.
      const rightClickFocusPagePath = focusRootPageOnRightClick && store.history.currentPopupSpec() == null
        ? titledPagePathContainingItem(store, editingItemPath)
        : null;

      if (!editingDomEl) {
        // The session retains captured input even if rearrangement removed the DOM.
        commitActiveTextEdit(store, false, "mouse-down-end-text-edit-missing-dom", false);

        // For most items, a right-click exits edit mode but leaves the item focused.
        // Notes, files, and passwords now skip that intermediate focus-only state.
        if (buttonNumber != MOUSE_LEFT && !focusRootPageOnRightClick) {
          store.history.setFocus(editingItemPath);
        }
        if (rightClickFocusPagePath != null) { store.history.setFocus(rightClickFocusPagePath); }

        arrangeNow(store, "mouse-down-end-text-edit-missing-dom");
        if (buttonNumber != MOUSE_LEFT) { return defaultResult; }
        defaultResult = MouseEventActionFlags.None;
      } else {
        commitActiveTextEdit(store, false, "mouse-down-end-text-edit", false);

        const keepFocusedOnRightClick =
          editingItemType == ItemType.Search ||
          editingItemType == ItemType.Table ||
          (editingItemType == ItemType.Page && editingPageIsEmbeddedInteractive);

        // Right click should leave these items in focus-only mode after exiting edit.
        if (buttonNumber != MOUSE_LEFT && keepFocusedOnRightClick && !focusRootPageOnRightClick) {
          store.history.setFocus(editingItemPath);
        }
        else if (buttonNumber != MOUSE_LEFT && editingItemType != ItemType.Page && !focusRootPageOnRightClick) {
          store.history.setFocus(editingItemPath);
        }
        if (rightClickFocusPagePath != null) { store.history.setFocus(rightClickFocusPagePath); }
        arrangeNow(store, "mouse-down-end-text-edit");
        if (buttonNumber != MOUSE_LEFT) { return defaultResult; } // finished handling in the case of right click.
        if (leftClickShouldOnlyFocusPopupPageAfterTextEdit()) {
          return MouseEventActionFlags.None;
        }
        defaultResult = MouseEventActionFlags.None;
      }
    }
  }

  function leftClickShouldOnlyFocusPopupPageAfterTextEdit(): boolean {
    if (buttonNumber != MOUSE_LEFT || store.history.currentPopupSpec() == null) {
      return false;
    }

    const hitInfo = HitInfoFns.hit(store, CursorEventState.getLatestDesktopPx(store), [], false);
    const hitVe = HitInfoFns.getHitVe(hitInfo);
    if (!(hitVe.flags & VisualElementFlags.Popup) || !isPage(hitVe.displayItem)) {
      return false;
    }

    return !(hitInfo.hitboxType & (
      HitboxFlags.Resize |
      HitboxFlags.WidthResize |
      HitboxFlags.HorizontalResize |
      HitboxFlags.VerticalResize |
      HitboxFlags.TableColumnContextMenu |
      HitboxFlags.ContentEditable
    ));
  }

  if (isInsideToolbarControlArea(store)) {
    return MouseEventActionFlags.None;
  }

  if (isLink(store.history.getFocusItem()) ||
    isRating(store.history.getFocusItem())) {
    if (buttonNumber != MOUSE_LEFT) {
      store.history.setFocus(focusPathInPopupForBackMaybe(store) ?? store.history.currentPagePath()!);
    }
    defaultResult = MouseEventActionFlags.None;
    if (buttonNumber != MOUSE_LEFT) { return defaultResult; } // finished handling in the case of right click.
  }

  if (buttonNumber != MOUSE_LEFT && !store.history.currentPopupSpec()) {
    if (focusSearchForBackMaybe(store)) { return defaultResult; }
    const focusItem = store.history.getFocusItem();
    const focusPath = store.history.getFocusPath();
    const owningQueryChatPath = owningQueryChatPathMaybe(focusPath);
    if (owningQueryChatPath != null && owningQueryChatPath != focusPath) {
      store.history.setFocus(owningQueryChatPath);
      arrangeNow(store, "mouse-right-focus-query-from-chat");
      return defaultResult;
    }
    const focusPagePath = titledPagePathContainingItem(store, focusPath);
    const focusVe = VesCache.current.readNode(focusPath);
    const shouldClearEmbeddedInteractiveFocus =
      isPage(focusItem) &&
      ((!!focusVe && !!(focusVe.flags & VisualElementFlags.EmbeddedInteractiveRoot)) ||
        pageUsesEmbeddedInteractiveMode(asPageItem(focusItem))) &&
      focusPagePath != null &&
      focusPath !== focusPagePath;

    if (isNote(focusItem) || isFile(focusItem) || isText(focusItem) || isTable(focusItem) || isPassword(focusItem) ||
        shouldClearEmbeddedInteractiveFocus) {
      store.history.setFocus(focusPagePath);
      arrangeNow(store, "mouse-right-clear-item-focus");
      return defaultResult;
    }
  }

  // Desktop handlers.

  switch (buttonNumber) {
    case MOUSE_LEFT:
      defaultResult = mouseLeftDownHandler(store, defaultResult, wasTextEditing);
      return defaultResult;
    case MOUSE_RIGHT:
      await mouseRightDownHandler(store);
      return defaultResult;
    default:
      console.warn("unsupported mouse button: " + buttonNumber);
      return defaultResult;
  }
}


let longHoldTimeoutId: any = null;

export function mouseLeftDownHandler(store: StoreContextModel, defaultResult: MouseEventActionFlags, wasTextEditing: boolean = false): MouseEventActionFlags {
  const desktopPosPx = CursorEventState.getLatestDesktopPx(store);

  if (store.overlay.contextMenuInfo.get() != null) {
    DoubleClickState.preventDoubleClick();
    store.overlay.contextMenuInfo.set(null);
    return defaultResult;
  }

  if (store.overlay.tableColumnContextMenuInfo.get() != null) {
    DoubleClickState.preventDoubleClick();
    store.overlay.tableColumnContextMenuInfo.set(null);
    return defaultResult;
  }

  let userSettingsInfo = store.overlay.editUserSettingsInfo.get();
  if (userSettingsInfo != null) {
    DoubleClickState.preventDoubleClick();
    if (isInside(desktopPosPx, userSettingsInfo!.desktopBoundsPx)) {
      UserSettingsMoveState.set({ lastMousePosPx: desktopPosPx });
      return defaultResult;
    }

    store.overlay.editUserSettingsInfo.set(null);
    return defaultResult;
  }

  const shiftDown = CursorEventState.get().shiftDown;
  const hitInfo = HitInfoFns.hit(store, desktopPosPx, [], false, true, shiftDown, wasTextEditing);

  // The drag handle of a row in a read-only document: a drag from it copies the row (dragModifiers), so its hitbox is
  // kept although the row can't be moved, and a click places the caret in the row's text (mouse_up.ts).
  const readOnlyDocumentHandleVe = readOnlyDocumentHandleVeMaybe(HitInfoFns.getHitVe(hitInfo), hitInfo.hitboxType, shiftDown);
  ReadOnlyDocumentHandlePress.set(readOnlyDocumentHandleVe == null ? null : VeFns.veToPath(readOnlyDocumentHandleVe));
  if (readOnlyDocumentHandleVe != null) { ClickState.setLinkWasClicked(false); }

  const startPosBl = null;
  const startWidthBl = null;
  const startHeightBl = null;
  const startPx = desktopPosPx;
  let hitVe = HitInfoFns.getHitVe(hitInfo);
  // An item being kept or moved back can't be picked up until the server replies (see `isTranscriptMoveInFlight`).
  // The press is dropped whole: a link press it began must not carry over to the next click.
  if (isTranscriptMoveInFlight(hitVe.displayItem.id)) {
    ClickState.setLinkWasClicked(false);
    DoubleClickState.preventDoubleClick();
    return defaultResult;
  }

  if (toggleCompositeCollapseOnMouseDownMaybe(store, hitInfo)) {
    return defaultResult;
  }

  // A field drag takes precedence over moving the containing table. Leave
  // the chevron and column dividers to their usual menu and resize handlers.
  if ((hitInfo.hitboxType & HitboxFlags.TableFieldHeading) &&
      !(hitInfo.hitboxType & (HitboxFlags.TableColumnContextMenu | HitboxFlags.HorizontalResize | HitboxFlags.WidthResize)) &&
      hitInfo.overElementMeta?.colNum != null && selectionClickFromModifiers() == null &&
      canDragFieldHeading(hitVe)) {
    DoubleClickState.preventDoubleClick();
    dragFieldHeading(store, hitVe, hitInfo.overElementMeta.colNum, CursorEventState.getLatestClientPx());
    return MouseEventActionFlags.PreventDefault;
  }

  // A press on a link in a read-only document starts a text selection like a press on any other text: the page body is
  // contenteditable, so the browser selects instead of dragging the link. The link opens on release only if the press
  // didn't become a drag (mouse_up.ts), as browsers do.
  // Table cells are selectable too, but a press on one hits the table, so they're found from the text under the pointer.
  const readOnlyLinkUrl = ClickState.getLinkWasClicked() ? ClickState.getLinkClickUrl() : null;
  const linkAllowsSelection = !ClickState.getLinkWasClicked() || readOnlyLinkUrl != null;
  const readOnlyNoteSelection = linkAllowsSelection && shouldAllowReadOnlyDocumentNoteTextSelection(hitVe, hitInfo);
  const readOnlyCellPath = linkAllowsSelection && !readOnlyNoteSelection
    ? readOnlyDocumentTableCellPathAtPointer(hitInfo)
    : null;
  if (readOnlyNoteSelection || readOnlyCellPath != null) {
    ClickState.setLinkWasClicked(false);
    NativeTextSelectionState.startReadOnlyDocumentTextSelection(readOnlyLinkUrl == null ? null : {
      url: readOnlyLinkUrl,
      notePath: readOnlyCellPath ?? VeFns.veToPath(hitVe),
      clientPx: CursorEventState.getLatestClientPx(),
    });
    // The pointer is on the cell's text, so the browser's own selection can start there.
    return readOnlyCellPath != null ? MouseEventActionFlags.None : startLinearNoteTextSelection(hitVe);
  }

  if (!ClickState.getLinkWasClicked() && shouldEditDocumentNoteOnMouseDown(hitVe, hitInfo)) {
    ClickState.setLinkWasClicked(false);
    if (store.overlay.selectedVeids.get()?.length) {
      store.overlay.selectedVeids.set([]);
    }
    NoteFns.handleClick(hitVe, store, true);
    return startLinearNoteTextSelection(hitVe);
  }

  // In a read-only document, a press that doesn't start a text selection (beside the column, below the last row, on a
  // divider or table) clears the selection, as a click on empty space does in a browser. The press is prevented, so the
  // browser won't do it.
  if (selectionClickFromModifiers() == null && isReadOnlyDocumentPageOrInsideOne(hitVe)) {
    window.getSelection()?.removeAllRanges();
  }

  // If clicking a child inside a composite and that composite is in the current selection,
  // treat this as hitting the composite to preserve selection during drag (tables unchanged).
  // Except for a selection click when the composite alone is selected: that drills in to the member (see
  // selectableVeMaybe in click_selection.ts).
  if ((hitVe.flags & VisualElementFlags.InsideCompositeOrDoc) && !isTable(hitVe.displayItem)) {
    const parentVe = VesCache.current.readNode(hitVe.parentPath!)!;
    if (isComposite(parentVe.displayItem)) {
      const sel = store.overlay.selectedVeids.get();
      if (sel && sel.length > 0) {
        const parentVeid = VeFns.veidFromItems(parentVe.displayItem, parentVe.actualLinkItemMaybe);
        const parentSelected = sel.some(v => v.itemId === parentVeid.itemId && v.linkIdMaybe === parentVeid.linkIdMaybe);
        const drillsIn = sel.length == 1 && selectionClickFromModifiers() != null;
        if (parentSelected && !drillsIn) { hitVe = parentVe; }
      }
    }
  }
  const activeItem = VeFns.treeItem(hitVe);
  let boundsOnTopLevelPagePx = dragOffsetBoundsRelativeToDesktopPx(store, hitVe);

  let onePxSizeBl = { x: 0.0, y: 0.0 };
  if (hitVe.flags & VisualElementFlags.Popup) {
    let parent = VesCache.current.readNode(hitVe.parentPath!)!;
    let parentPage = asPageItem(parent.displayItem);
    if (parentPage.arrangeAlgorithm == ArrangeAlgorithm.Calendar && !isPage(hitVe.displayItem) && !isImage(hitVe.displayItem)) {
      const blockSizePx = hitVe.blockSizePx != null && hitVe.blockSizePx.w > 0 && hitVe.blockSizePx.h > 0
        ? hitVe.blockSizePx
        : NATURAL_BLOCK_SIZE_PX;
      onePxSizeBl = {
        x: 1.0 / blockSizePx.w,
        y: 1.0 / blockSizePx.h
      };
    } else if (popupUsesParentBlockCoordinates(store, parentPage)) {
      const popupBlockSizePx = PageFns.calcNonSpatialPopupBlockSizePxMaybe(parentPage, parent.childAreaBoundsPx!);
      onePxSizeBl = popupBlockSizePx == null
        ? onePxSizeBlForPageChild(parentPage, parent)
        : { x: 1.0 / popupBlockSizePx.w, y: 1.0 / popupBlockSizePx.h };
    } else {
      const desktopBoundsPx = store.desktopMainAreaBoundsPx();
      onePxSizeBl = {
        x: 1.0 / desktopBoundsPx.w,
        y: 1.0 / desktopBoundsPx.h
      };
    }
  } else {
    if (hitInfo.compositeHitboxTypeMaybe) {
      const compositeVe = HitInfoFns.getCompositeContainerVe(hitInfo)!;
      const parentVe = VesCache.current.readNode(compositeVe.parentPath!)!;
      if (isPage(parentVe.displayItem)) {
        let parentPage = asPageItem(parentVe.displayItem);
        onePxSizeBl = onePxSizeBlForPageChild(parentPage, parentVe);
      }
    } else {
      if ((hitInfo.hitboxType & HitboxFlags.HorizontalResize) &&
        isPage(hitVe.displayItem) && asPageItem(hitVe.displayItem).arrangeAlgorithm == ArrangeAlgorithm.List) {
        const squareSize = (asPageItem(hitVe.displayItem).listWidthGr / GRID_SIZE) / hitVe.listViewportBoundsPx!.w;
        onePxSizeBl = { x: squareSize, y: squareSize };
      } else {
        let parent = VesCache.current.readNode(hitVe.parentPath!)!;
        if ((parent.flags & VisualElementFlags.IsDock) && (hitInfo.hitboxType & HitboxFlags.Resize)) {
          // Dock children are laid out to fit the dock width, not in the dock page's spatial coordinates. Resize
          // at natural block size: direct while the item fits, and a steady rate once it is scaled down to fit.
          // Items narrower than the dock are centered horizontally, so the right edge moves half a block per block.
          onePxSizeBl = { x: 2.0 / NATURAL_BLOCK_SIZE_PX.w, y: 1.0 / NATURAL_BLOCK_SIZE_PX.h };
        } else if ((parent.flags & VisualElementFlags.IsDock) && (hitInfo.hitboxType & HitboxFlags.HorizontalResize) &&
          hitVe.blockSizePx != null && hitVe.blockSizePx.w > 0 && hitVe.blockSizePx.h > 0) {
          // Column resize: the item's scale doesn't change during the drag, so its rendered block size is direct.
          onePxSizeBl = { x: 1.0 / hitVe.blockSizePx.w, y: 1.0 / hitVe.blockSizePx.h };
        } else if (isComposite(parent.displayItem) &&
          hitVe.blockSizePx != null && hitVe.blockSizePx.w > 0 && hitVe.blockSizePx.h > 0) {
          // The table handler reports no composite hitbox type, so a table in a composite gets here, not the case above.
          onePxSizeBl = { x: 1.0 / hitVe.blockSizePx.w, y: 1.0 / hitVe.blockSizePx.h };
        } else if (isPage(parent.displayItem) && VeFns.treeItem(hitVe).relationshipToParent == RelationshipToParent.Child) {
          let parentPage = asPageItem(parent.displayItem);
          onePxSizeBl = onePxSizeBlForPageChild(parentPage, parent);
        }
      }
    }
  }

  let clickOffsetProp = {
    x: (startPx.x - boundsOnTopLevelPagePx.x) / boundsOnTopLevelPagePx.w,
    y: (startPx.y - boundsOnTopLevelPagePx.y) / boundsOnTopLevelPagePx.h
  };
  const documentRowMoveOut =
    (isDirectChildOfDocumentArrangedPage(hitVe) || isChildOfCompositeInDocumentArrangedPage(hitVe)) &&
    !!(hitInfo.hitboxType & HitboxFlags.Move) &&
    (!!hitInfo.overElementMeta?.compositeMoveOut || clickOffsetProp.x > 1);
  const pressedMoveHandle = !!hitInfo.overElementMeta?.compositeMoveOut || documentRowMoveOut;
  if (pressedMoveHandle) {
    // Composite move-out can start from a synthetic gutter outside the item's visible bounds.
    const clampOffsetProp = {
      x: Math.max(0, Math.min(1, clickOffsetProp.x)),
      y: Math.max(0, Math.min(1, clickOffsetProp.y)),
    };
    // Document row handles are aligned to the document column, not necessarily the item box.
    // Center the row under the cursor when it is picked up from that synthetic handle.
    clickOffsetProp = documentRowMoveOut
      ? { x: 0.5, y: clampOffsetProp.y }
      : clampOffsetProp;
  }
  const startAttachmentsItem = calcStartTableAttachmentsItemMaybe(activeItem);
  const startCompositeItem = calcStartCompositeItemMaybe(activeItem);

  const canHitEmbeddedInteractive = !!(hitVe.flags & VisualElementFlags.EmbeddedInteractiveRoot);
  const ignoreItems = [hitVe.displayItem.id];
  const hitInfoFiltered = HitInfoFns.hit(store, desktopPosPx, ignoreItems, canHitEmbeddedInteractive);
  const sourceParentVe = hitVe.parentPath ? VesCache.current.readNode(hitVe.parentPath) : null;
  const sourceScaleDefiningElement =
    sourceParentVe != null &&
      isPage(sourceParentVe.displayItem) &&
      activeItem.parentId == sourceParentVe.displayItem.id &&
      activeItem.relationshipToParent == RelationshipToParent.Child
      ? sourceParentVe
      : null;
  const scaleDefiningElement = VeFns.veToPath(sourceScaleDefiningElement ?? hitInfoFiltered.overPositionableVe!);

  const activeElementPath = VeFns.veToPath(hitVe);

  if (longHoldTimeoutId) {
    clearTimeout(longHoldTimeoutId);
  }

  const selectionClick = selectionClickFromModifiers();
  const pressClientPx = CursorEventState.getLatestClientPx();
  longHoldTimeoutId = setTimeout(() => {
    if (MouseActionState.empty()) { return; }
    if (selectionClick != null) { return; }
    if (!MouseActionState.isAction(MouseAction.Ambiguous)) { return; }
    if (MouseActionState.getHitMeta()?.queryChatTurnMarkdown) { return; }
    // A move handle is only a drag affordance. Entering edit mode from it hides the handle, and presses where it was
    // then land in the text being edited, so the item can't be dragged until editing ends.
    if (pressedMoveHandle) { return; }
    // A hold on a field label must not start editing the table title.
    if (hitInfo.hitboxType & HitboxFlags.TableFieldHeading) { return; }
    // An answer is read-only: editing it is offered Detach, then the long hold is made again on what replaces it.
    const answerVe = answerVeMaybe(hitVe);
    if (answerVe != null) {
      MouseActionState.set(null);
      offerDetachToEditAt(store, answerVe, pressClientPx, (replacementVes, replacementHit) => {
        editOnLongHold(store, replacementVes.get(), replacementHit);
      });
      return;
    }
    if (editOnLongHold(store, hitVe, hitInfo)) { MouseActionState.set(null); }
  }, 750);

  MouseActionState.beginFromHit({
    hitInfo,
    hitVe,
    activeElementPath,
    moveOver_scaleDefiningElement: scaleDefiningElement,
    hitboxTypeOnMouseDown: hitInfo.hitboxType,
    compositeHitboxTypeMaybeOnMouseDown: hitInfo.compositeHitboxTypeMaybe,
    startPx,
    startPosBl,
    startWidthBl,
    startHeightBl,
    startDockWidthPx: store.getCurrentDockWidthPx(),
    startViewportBoundsPx: hitVe.viewportBoundsPx,
    startAttachmentsItem,
    startCompositeItem,
    clickOffsetProp,
    onePxSizeBl,
    hitMeta: hitInfo.overElementMeta,
    selectionClick,
  });

  // Clear selection set when clicking away from current selection. With a selection modifier held, the click may add
  // to it, or start a drag that ends up clearing it (see moving_initiate): that isn't known until the mouse moves or
  // is released.
  try {
    const currentSelection = store.overlay.selectedVeids.get();
    if (selectionClick == null && currentSelection && currentSelection.length > 0) {
      const clickedVeid = VeFns.veidFromPath(activeElementPath);
      const clickedIsSelected = currentSelection.some(v => v.itemId === clickedVeid.itemId && v.linkIdMaybe === clickedVeid.linkIdMaybe);
      const clickedIsBackground = veFlagIsRoot(hitVe.flags) && !(hitInfo.hitboxType & HitboxFlags.ContentEditable);
      if (!clickedIsSelected || clickedIsBackground) {
        store.overlay.selectedVeids.set([]);
        arrangeNow(store, "mouse-down-clear-selection");
      }
    }
  } catch { }

  if (hitInfo.hitboxType & HitboxFlags.ContentEditable) {
    // make sure not PreventDefault in the case of clicking on a contenteditable.
    return MouseEventActionFlags.None;
  }

  return defaultResult;
}


function calcStartCompositeItemMaybe(activeItem: Item): CompositeItem | null {
  if (activeItem == null) { return null; }
  if (activeItem.parentId == null) { return null; }
  if (activeItem.relationshipToParent != RelationshipToParent.Child) { return null; }
  const parent = itemState.get(activeItem.parentId);
  if (!parent) { return null; }
  if (parent.parentId == null) { return null; }
  if (!isComposite(parent)) { return null; }
  return asCompositeItem(parent);
}


function calcStartTableAttachmentsItemMaybe(activeItem: Item): AttachmentsItem | null {
  if (activeItem == null) { return null; }
  if (activeItem.parentId == null) { return null; }
  if (activeItem.relationshipToParent != RelationshipToParent.Attachment) { return null; }
  const parent = itemState.get(activeItem.parentId);
  if (!parent) { return null; }
  if (parent.parentId == null) { return null; }
  const parentParent = itemState.get(parent.parentId);
  if (!parentParent) { return null; }
  if (!isTable(parentParent)) { return null; }
  return asAttachmentsItem(parent);
}


/**
 * The page right click moves the focus out to from an item (or its text edit) when no popup is open: the innermost
 * page shown full height, with its title at the top, that contains the item. That's the current page, unless the item
 * is in the page selected in a list page, which is a page of its own: focus then steps out to that, one level, rather
 * than to the list page, two. The pages after it are left one at a time, by the step through topTitledPages below.
 */
function titledPagePathContainingItem(store: StoreContextModel, itemPath: VisualElementPath): VisualElementPath {
  const titledPagePaths = store.topTitledPages.get();
  let ve = VesCache.current.readNode(itemPath);
  while (ve?.parentPath != null) {
    if (titledPagePaths.includes(ve.parentPath)) { return ve.parentPath; }
    ve = VesCache.current.readNode(ve.parentPath);
  }
  return store.history.currentPagePath()!;
}


/**
 * If focus is on an item inside the open popup, the path right click or Escape should move focus to: the innermost page
 * containing the item, which is the popup itself unless pages are nested inside it. Null if focus is not inside a popup.
 */
export function focusPathInPopupForBackMaybe(store: StoreContextModel): VisualElementPath | null {
  const popupSpec = store.history.currentPopupSpec();
  if (popupSpec == null || popupSpec.vePath == null) { return null; }
  const focusPath = store.history.getFocusPathMaybe();
  const focusVe = focusPath ? VesCache.current.readNode(focusPath) : null;
  if (!focusVe || (focusVe.flags & VisualElementFlags.Popup)) { return null; }

  let innermostPageVe: VisualElement | null = null;
  let ve: VisualElement | null = focusVe.parentPath ? VesCache.current.readNode(focusVe.parentPath) ?? null : null;
  while (ve) {
    if (ve.flags & VisualElementFlags.Popup) {
      // Popup focus is held on the popup source item path, as pushPopup sets it.
      return innermostPageVe == null ? popupSpec.vePath : VeFns.veToPath(innermostPageVe);
    }
    if (innermostPageVe == null && isPage(ve.displayItem)) { innermostPageVe = ve; }
    ve = ve.parentPath ? VesCache.current.readNode(ve.parentPath) ?? null : null;
  }
  return null;
}


/**
 * Back from the focus ring in a search's results goes where Escape does: to the search itself. The generic step to the
 * parent would focus the results page, which is not somewhere the focus should rest.
 */
function focusSearchForBackMaybe(store: StoreContextModel): boolean {
  if (store.history.currentPopupSpec()) { return false; }
  const focusPath = store.history.getFocusPathMaybe();
  const focusVe = focusPath ? VesCache.current.readNode(focusPath) : null;
  if (!focusVe) { return false; }

  // The ring on the More button, or on a result whose item is still loading, is recorded on the search, which keeps
  // the focus meanwhile.
  if (isQueryItem(focusVe.displayItem)) {
    // Only the workspace showing the results (not, e.g., the query's row in the list of queries).
    const resultsPageVe = VesCache.render.getChildren(focusPath!)()[0]?.get();
    if (!resultsPageVe || !isPage(resultsPageVe.displayItem) || !isQuerySearchResultsPage(resultsPageVe.displayItem)) {
      return false;
    }
    if (store.perItem.getSearchFocusedResultIndex(focusVe.displayItem.id) == -1) { return false; }
    store.perItem.setSearchFocusedResultIndex(focusVe.displayItem.id, -1);
    arrangeNow(store, "mouse-right-search-clear-focused-result");
    return true;
  }

  const resultsPageVe = focusVe.parentPath ? VesCache.current.readNode(focusVe.parentPath) : null;
  if (!resultsPageVe || !isPage(resultsPageVe.displayItem) || !isQuerySearchResultsPage(resultsPageVe.displayItem)) {
    return false;
  }
  const searchVe = resultsPageVe.parentPath ? VesCache.current.readNode(resultsPageVe.parentPath) : null;
  if (!searchVe || !isQueryItem(searchVe.displayItem)) { return false; }
  store.perItem.setSearchFocusedResultIndex(searchVe.displayItem.id, -1);
  store.history.setFocus(resultsPageVe.parentPath!);
  arrangeNow(store, "mouse-right-search-from-result");
  return true;
}

export async function mouseRightDownHandler(store: StoreContextModel) {
  // Always clear current selection set if present
  if (store.overlay.selectedVeids.get() && store.overlay.selectedVeids.get()!.length > 0) {
    store.overlay.selectedVeids.set([]);
    arrangeNow(store, "mouse-right-clear-selection");
    return;
  }

  if (store.overlay.toolbarTransientMessage.get() != null) {
    store.overlay.toolbarTransientMessage.set(null);
    return;
  }

  if (store.overlay.contextMenuInfo.get()) {
    store.overlay.contextMenuInfo.set(null);
    mouseMove_handleNoButtonDown(store, store.user.getUserMaybe() != null);
    return;
  }

  if (store.overlay.tableColumnContextMenuInfo.get()) {
    store.overlay.tableColumnContextMenuInfo.set(null);
    mouseMove_handleNoButtonDown(store, store.user.getUserMaybe() != null);
    return;
  }

  if (store.overlay.editUserSettingsInfo.get() != null) {
    store.overlay.editUserSettingsInfo.set(null);
    mouseMove_handleNoButtonDown(store, store.user.getUserMaybe() != null);
    return;
  }

  if (store.overlay.toolbarPopupInfoMaybe.get() != null) {
    store.overlay.toolbarPopupInfoMaybe.set(null);
    mouseMove_handleNoButtonDown(store, store.user.getUserMaybe() != null);
    return;
  }

  if (store.currentVisiblePassword.get() != null) {
    store.currentVisiblePassword.set(null);
    return;
  }

  // compact expanded list item.
  let hi = HitInfoFns.hit(store, CursorEventState.getLatestDesktopPx(store), [], false);
  if (hi.hitboxType & HitboxFlags.Expand) {
    const itemPath = VeFns.veToPath(HitInfoFns.getHitVe(hi));
    if (store.perVe.getIsExpanded(itemPath)) {
      store.perVe.setIsExpanded(itemPath, !store.perVe.getIsExpanded(itemPath));
      arrangeNow(store, "mouse-right-collapse-expanded-item");
      return;
    }
  }

  const clearCalendarMonthResizeBeforeBackMaybe = (): boolean => {
    if (store.history.currentPopupSpec() != null) { return false; }
    const currentPageVeid = store.history.currentPageVeid();
    const currentPagePath = store.history.currentPagePath();
    if (!currentPageVeid || !currentPagePath) { return false; }

    const currentPageItem = itemState.get(currentPageVeid.itemId);
    if (!currentPageItem || !isPage(currentPageItem)) { return false; }
    if (asPageItem(currentPageItem).arrangeAlgorithm !== ArrangeAlgorithm.Calendar) { return false; }

    if (store.perVe.getCalendarMonthResize(currentPagePath) == null) { return false; }

    store.perVe.setCalendarMonthResize(currentPagePath, null);
    arrangeNow(store, "mouse-right-reset-calendar-month-width");
    return true;
  };

  const closePopupAndMaybeFocusParent = async (): Promise<boolean> => {
    const changedPages = await navigateBack(store);
    if (!changedPages) {
      return false;
    }

    const restoredFocusPath = store.history.getFocusPathMaybe();
    const restoredFocusVe = restoredFocusPath ? VesCache.current.readNode(restoredFocusPath) : null;
    if (restoredFocusVe && !veFlagIsRoot(restoredFocusVe.flags)) {
      const parentPath = VeFns.parentPath(restoredFocusPath!);
      if (parentPath && parentPath !== UMBRELLA_PAGE_UID && parentPath !== "") {
        const parentVe = VesCache.current.readNode(parentPath);
        if (parentVe) {
          store.history.setFocus(parentPath);
          arrangeNow(store, "mouse-right-close-popup-focus-parent");
        }
      }
    }
    return true;
  };

  const currentRootPageVeid = store.history.currentPageVeid();
  const currentRootPageItem = currentRootPageVeid ? itemState.get(currentRootPageVeid.itemId) : null;

  if (currentRootPageItem &&
    isPage(currentRootPageItem) &&
    pageUsesEmbeddedInteractiveMode(asPageItem(currentRootPageItem)) &&
    store.history.currentPopupSpec() == null &&
    store.history.peekPrevPageVeid() != null) {
    if (clearCalendarMonthResizeBeforeBackMaybe()) { return; }
    await navigateBack(store);
    return;
  }

  // The focus steps below and in mouseDownHandler are skipped while a popup is open, so without this right click on a
  // focused item inside a popup fell through to navigateBack and closed the popup.
  const popupFocusPath = focusPathInPopupForBackMaybe(store);
  if (popupFocusPath != null) {
    store.history.setFocus(popupFocusPath);
    arrangeNow(store, "mouse-right-focus-popup-from-item");
    return;
  }

  // If an item inside a table is focused, right click should return focus to the page containing the table.
  // Otherwise, move focus one level up before navigating.
  const currentFocusPath = store.history.getFocusPath();
  const currentFocusVe = VesCache.current.readNode(currentFocusPath);
  if (currentFocusVe && !store.history.currentPopupSpec()) {
    const focusVe = currentFocusVe;
    if (!veFlagIsRoot(focusVe.flags)) {
      if (VeFns.isInTable(focusVe)) {
        const focusPagePath = titledPagePathContainingItem(store, currentFocusPath);
        if (focusPagePath && focusPagePath !== currentFocusPath) {
          store.history.setFocus(focusPagePath);
          arrangeNow(store, "mouse-right-focus-root-page-from-table-item");
          return;
        }
      }

      // Move focus to parent container first.
      const parentPath = VeFns.parentPath(currentFocusPath);
      if (parentPath && parentPath !== UMBRELLA_PAGE_UID && parentPath !== "") {
        const parentVe = VesCache.current.readNode(parentPath);
        if (parentVe) {
          store.history.setFocus(parentPath);
          arrangeNow(store, "mouse-right-focus-parent-before-nav");
          return;
        }
      }
    }
  }

  const topPagePaths = store.topTitledPages.get();
  const focusPath = store.history.getFocusPath();

  // Find the index of the focus path or its containing page in topTitledPages.
  // If focus is on a non-page item (note, table, etc.), we need to find its
  // parent page that exists in topTitledPages.
  // We compare by item ID because the path might have different link IDs
  // (e.g., list page selection uses synthetic links).
  let focusPageIdx = topPagePaths.indexOf(focusPath);

  if (focusPageIdx === -1) {
    // Focus is not directly on a top page. Walk up the VE hierarchy to find
    // the innermost containing page that is in topTitledPages.
    const focusVe = VesCache.current.readNode(focusPath);
    if (focusVe) {
      let ve: VisualElement | null = focusVe;
      while (ve !== null && ve.parentPath !== null) {
        const parentVe = VesCache.current.readNode(ve.parentPath);
        if (!parentVe) break;
        ve = parentVe;
        if (isPage(ve.displayItem)) {
          // Check if this page's item ID matches any topTitledPage
          const veItemId = ve.displayItem.id;
          for (let i = 0; i < topPagePaths.length; i++) {
            const topPageItemId = VeFns.itemIdFromPath(topPagePaths[i]);
            if (topPageItemId === veItemId) {
              focusPageIdx = i;
              break;
            }
          }
          if (focusPageIdx !== -1) break;
        }
      }
    }
  }

  if (focusPageIdx > 0 && store.history.currentPopupSpec() == null) {
    // Focus moves out one titled page at a time, as it does for items that aren't pages above. Navigating up from the
    // root page here instead was tried: right click then acted on the root rather than the focused page, and skipped
    // the pages between them.
    const newFocusPath = topPagePaths[focusPageIdx] == focusPath
      ? topPagePaths[focusPageIdx - 1]
      : topPagePaths[focusPageIdx];
    store.history.setFocus(newFocusPath);
    arrangeNow(store, "mouse-right-focus-outer-titled-page");
    return;
  }

  if (focusPageIdx > 0) {
    if (clearCalendarMonthResizeBeforeBackMaybe()) { return; }

    // Save the focused page before closing the popup, so it can be restored when clicking back in.
    const currentPageVeid = store.history.currentPageVeid();
    if (currentPageVeid) {
      const focusVe = VesCache.current.readNode(focusPath);
      if (focusVe && isPage(focusVe.displayItem)) {
        const focusedVeid = VeFns.actualVeidFromVe(focusVe);
        store.perItem.setFocusedListPageItem(currentPageVeid, focusedVeid);
      }
    }

    await closePopupAndMaybeFocusParent();
    return;
  }

  const focusVe = VesCache.current.readNode(focusPath);
  if (focusVe) {
    if (focusVe.flags & VisualElementFlags.EmbeddedInteractiveRoot) {
      if (clearCalendarMonthResizeBeforeBackMaybe()) { return; }

      // Once an embedded interactive page has been promoted to root,
      // right click should follow the normal page-history back path.
      const changedPages = await navigateBack(store);
      if (changedPages) { return; }

      store.history.setFocus(focusVe.parentPath!);
      arrangeNow(store, "mouse-right-exit-embedded-interactive");
      return;
    }
  }

  // Save focus before navigating (when focus is on root list page).
  // This needs to happen before navigateBack/navigateUp so the focus is preserved.
  const currentPageVeid = store.history.currentPageVeid();
  if (currentPageVeid) {
    const currentPageItem = itemState.get(currentPageVeid.itemId);
    if (currentPageItem && isPage(currentPageItem) && asPageItem(currentPageItem).arrangeAlgorithm === ArrangeAlgorithm.List) {
      const focusVe = VesCache.current.readNode(focusPath);
      if (focusVe && isPage(focusVe.displayItem)) {
        const focusedVeid = VeFns.actualVeidFromVe(focusVe);
        store.perItem.setFocusedListPageItem(currentPageVeid, focusedVeid);
      }
    }
  }

  if (clearCalendarMonthResizeBeforeBackMaybe()) { return; }

  const changedPages = await navigateBack(
    store,
    store.history.currentPopupSpec() != null && !store.history.hasPopupParent(),
  );
  if (!changedPages) {
    // Replace: see navigateUp for why the no-history fallback must not push.
    await navigateUp(store, "replace");
  }
}

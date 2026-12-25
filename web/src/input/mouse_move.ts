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

import { batch } from "solid-js";
import { NATURAL_BLOCK_SIZE_PX, GRID_SIZE, MOUSE_MOVE_AMBIGUOUS_PX } from "../constants";
import { HitboxFlags } from "../layout/hitbox";
import { allowHalfBlockWidth, asXSizableItem, isXSizableItem } from "../items/base/x-sizeable-item";
import { asYSizableItem, isYSizableItem } from "../items/base/y-sizeable-item";
import { itemCanCopy, itemCanEdit, itemCanMove, itemCanResize } from "../items/base/capabilities-item";
import { RatingFns } from "../items/rating-item";
import { ArrangeAlgorithm, asPageItem, isPage, PageFns, pageUsesEmbeddedInteractiveMode } from "../items/page-item";
import { asTableItem, isTable, tableMinHeightBl } from "../items/table-item";
import { asNoteItem, isNote, NoteItem } from "../items/note-item";
import { NoteFlags } from "../items/base/flags-item";
import { StoreContextModel } from "../store/StoreProvider";
import { vectorAdd, getBoundingBoxTopLeft, desktopPxFromMouseEvent, isInside, vectorSubtract, Vector, boundingBoxFromPosSize, compareVector, BoundingBox } from "../util/geometry";
import { panic } from "../util/lang";
import { VisualElement, VisualElementFlags, VeFns, veFlagIsRoot, isVeTranslucentPage, pageScrollVeid, type VisualElementPath } from "../layout/visual-element";
import { canDragFieldHeading } from "./column_drag";
import { HitInfoFns } from "./hit";
import { asPositionalItem, isPositionalItem, PositionalItem } from "../items/base/positional-item";
import { asLinkItem, isLink, isStandInType, StandInItem } from "../items/link-item";
import { isText } from "../items/text-item";
import { isQueryItem } from "../items/query-item";
import { isVirtualTextDocumentPage } from "../items/text-document";
import { VesCache } from "../layout/ves-cache";
import { MouseAction, MouseActionState, CursorEventState, UserSettingsMoveState, GroupResizeItem } from "./state";
import { arrangeNow } from "../layout/arrange";
import { catalogResultControlsTopInsetPx, hasCatalogResultContext } from "../layout/catalog-display";
import { editUserSettingsSizePx } from "../components/overlay/userSettingsGeometry";
import { dragModifiers, mouseAction_moving, moving_initiate, moving_initiateQueryChatTurnMarkdown } from "./mouse_move_move";
import { LIST_PAGE_MAIN_ITEM_LINK_ITEM } from "../layout/arrange/page_list";
import { asCompositeItem, isComposite } from "../items/composite-item";
import { toolbarPopupBoxBoundsPx } from "../components/toolbar/Toolbar_Popup";
import { itemState } from "../store/ItemState";
import { ImageFns, asImageItem, isImage } from "../items/image-item";
import { calcSpatialPopupGeometry, popupUsesParentBlockCoordinates, shouldArrangeSourceAnchoredPopup, viewportBoundsRelativeToPagePx } from "../layout/arrange/popup";
import { calcJustifiedPagePaddingPx } from "../layout/arrange/justified_metrics";
import { CATALOG_VERTICAL_MARGIN_PX } from "../layout/catalog";
import {
  calculateCalendarPosition,
  calculateCalendarRangeOwnerEndDateTime,
  calculateCalendarWindowForPage,
  calculateCalendarDimensions,
  getCalendarDividerCenterPx,
  solveCalendarMonthWidthForDividerOffset,
} from "../util/calendar-layout";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { ReadOnlyDocumentHandlePress, readOnlyDocumentHandleVeMaybe } from "./document_move_out";
import { NativeTextSelectionState } from "./native_text_selection";
import { readOnlyDocumentNoteBodyClick } from "./document_note_hit";
import { chatPanelContainsClientPoint } from "../items/chat-panel";


let lastMouseOverPath: VisualElementPath | null = null;
let lastMouseOverOpenPopupPath: VisualElementPath | null = null;
let lastMouseOverDocumentRowSidePath: VisualElementPath | null = null;
let lastMouseOverCompositeMoveOutPath: VisualElementPath | null = null;
let lastMouseOverCatalogPagePath: VisualElementPath | null = null;
let lastMouseOverSearchGridPagePath: VisualElementPath | null = null;
let lastSelectionArrangeTimeMs = 0;
let lastSelectionSignature = "";
let pendingSelectionArrangeTimeout: ReturnType<typeof setTimeout> | null = null;
const SELECTION_ARRANGE_THROTTLE_MS = 33;
let selectionStartScrollPx: Vector = { x: 0, y: 0 };
let dragAutoScrollFrame: number | null = null;
let dragAutoScrollLastTimeMs: number | null = null;
let dragAutoScrollRemainderPx: Vector = { x: 0, y: 0 };
const DRAG_AUTO_SCROLL_EDGE_PX = 40;
const DRAG_AUTO_SCROLL_MAX_PX_PER_S = 1200;
const COPY_MOVE_CURSOR_CLASS = "infumap-copy-move-cursor";

/**
 * Whether the mouse action under way copies an item rather than moving it, or will if it becomes a drag: one started on
 * the drag handle of a row in a read-only document. The copy cursor stays for all of it.
 */
function copyDragIsUnderway(): boolean {
  return !MouseActionState.empty() &&
    (MouseActionState.getItemCopyMove() != null || ReadOnlyDocumentHandlePress.get() != null);
}

function setCopyMoveCursorOverride(active: boolean): void {
  document.body.classList.toggle(COPY_MOVE_CURSOR_CLASS, active);
}

function isCopyOnlyMoveHover(store: StoreContextModel, hitInfo: ReturnType<typeof HitInfoFns.hit>): boolean {
  if (!dragModifiers(store, HitInfoFns.getHitVe(hitInfo)).shiftDown || !(hitInfo.hitboxType & HitboxFlags.Move)) {
    return false;
  }
  if (hitInfo.hitboxType & (HitboxFlags.Resize | HitboxFlags.WidthResize | HitboxFlags.HorizontalResize | HitboxFlags.VerticalResize)) {
    return false;
  }

  const treeItem = VeFns.treeItem(HitInfoFns.getHitVe(hitInfo));
  return itemCanCopy(treeItem) && !itemCanMove(treeItem);
}

function isCopyOnlyMoveOutHover(hitInfo: ReturnType<typeof HitInfoFns.hit>): boolean {
  if (!hitInfo.overElementMeta?.compositeMoveOut) {
    return false;
  }

  const treeItem = VeFns.treeItem(HitInfoFns.getHitVe(hitInfo));
  return itemCanCopy(treeItem) && !itemCanMove(treeItem);
}


/**
 * The table that visualElement (a row, a cell, or something in one) is in, if the table has a document move handle: it is
 * a row of a document page or a child of a composite row in one. Null if a page or composite comes first.
 */
function documentTablePathAboveMaybe(visualElement: VisualElement): VisualElementPath | null {
  let currentPath = visualElement.parentPath;
  while (currentPath != null) {
    const currentVe = VesCache.current.readNode(currentPath);
    if (currentVe == null || isPage(currentVe.displayItem) || isComposite(currentVe.displayItem)) { return null; }
    if (isTable(currentVe.displayItem)) {
      return currentVe.hitboxes.some(hitbox => hitbox.meta?.moveOutHandleBoundsPx != null) ? currentPath : null;
    }
    currentPath = currentVe.parentPath;
  }
  return null;
}


export function resolveActiveTreeItemForResize(activeVisualElement: VisualElement) {
  // The selected item of a list page is rendered via a synthetic link that is not in itemState and is
  // recreated on each arrange, so a resize applies to the actual link (if any), else the item itself.
  if (activeVisualElement.linkItemMaybe?.id == LIST_PAGE_MAIN_ITEM_LINK_ITEM) {
    return asPositionalItem(activeVisualElement.actualLinkItemMaybe ?? activeVisualElement.displayItem);
  }
  const activeElementPath = MouseActionState.getActiveElementPath();
  const itemStateTreeItem = activeElementPath ? VeFns.treeItemFromPath(activeElementPath) : null;
  if (itemStateTreeItem && isPositionalItem(itemStateTreeItem)) {
    return asPositionalItem(itemStateTreeItem);
  }
  return asPositionalItem(VeFns.treeItem(activeVisualElement));
}

// Column widths are a viewing affordance, so they stay adjustable on read-only tables
// (e.g. chat responses). Changes to read-only items are not persisted (see mouse_up).
function isTableColumnResize(ve: VisualElement, hitboxType: HitboxFlags): boolean {
  if (!(hitboxType & HitboxFlags.HorizontalResize)) { return false; }
  if (ve.flags & VisualElementFlags.IsDock) { return false; }
  return isTable(ve.displayItem) || (isPage(ve.displayItem) && ve.tableBodyViewportBoundsPx != null);
}

function hitInfoCanEditTableColumns(hitInfo: ReturnType<typeof HitInfoFns.hit>): boolean {
  const hitVe = HitInfoFns.getHitVe(hitInfo);
  return itemCanEdit(hitVe.displayItem) && itemCanEdit(VeFns.treeItem(hitVe));
}

function hitInfoCanResize(hitInfo: ReturnType<typeof HitInfoFns.hit>): boolean {
  const hitVe = HitInfoFns.getHitVe(hitInfo);
  return isTableColumnResize(hitVe, hitInfo.hitboxType) || itemCanResize(VeFns.treeItem(hitVe));
}

function maxInsideCompositeOrDocumentWidthBl(activeVisualElement: VisualElement): number | null {
  if (!(activeVisualElement.flags & VisualElementFlags.InsideCompositeOrDoc)) {
    return null;
  }

  const parentPath = activeVisualElement.parentPath!;
  const parentVe = MouseActionState.readVisualElement(parentPath)!;
  if (isComposite(parentVe.displayItem)) {
    return asCompositeItem(parentVe.displayItem).spatialWidthGr / GRID_SIZE;
  }
  if (isPage(parentVe.displayItem)) {
    return asPageItem(parentVe.displayItem).docWidthBl;
  }
  panic("unexpected item type: " + parentVe.displayItem.itemType);
}

function isTableInComposite(activeVisualElement: VisualElement): boolean {
  if (!(activeVisualElement.flags & VisualElementFlags.InsideCompositeOrDoc) || !isTable(activeVisualElement.displayItem)) {
    return false;
  }
  return isComposite(MouseActionState.readVisualElement(activeVisualElement.parentPath!)!.displayItem);
}

function snapResizedWidthBl(widthBl: number, halfBlockWidth: boolean, maxWidthBl: number | null): number {
  let result = halfBlockWidth ? Math.round(widthBl * 2.0) / 2.0 : Math.round(widthBl);
  if (result < 1) { result = 1.0; }
  if (maxWidthBl != null && result > maxWidthBl) { result = maxWidthBl; }
  return result;
}

/**
 * When the item being resized is part of a selection, the other selected items change width with it. Each changes by
 * the same amount rather than taking on the active item's width, so differences in width within the selection are kept.
 */
function groupResizeItemsFromSelectionMaybe(
  store: StoreContextModel,
  activeVisualElement: VisualElement,
  activeItem: PositionalItem,
): Array<GroupResizeItem> | undefined {
  const selected = store.overlay.selectedVeids.get();
  const activeVeid = VeFns.veidFromVe(activeVisualElement);
  if (selected.length < 2 || !selected.some(v => VeFns.compareVeids(v, activeVeid) == 0)) { return undefined; }

  const result: Array<GroupResizeItem> = [];
  const seen = new Set<string>([activeItem.id]);
  for (const veid of selected) {
    const item = itemState.get(veid.linkIdMaybe ?? veid.itemId);
    if (item == null || seen.has(item.id) || !itemCanResize(item)) { continue; }
    seen.add(item.id);

    let startWidthGr: number;
    let halfBlockWidth: boolean;
    if (isLink(item)) {
      const displayItem = itemState.get(veid.itemId);
      startWidthGr = asLinkItem(item).spatialWidthGr;
      halfBlockWidth = displayItem != null && !isLink(displayItem) && isXSizableItem(displayItem) &&
        allowHalfBlockWidth(asXSizableItem(displayItem));
    } else if (isXSizableItem(item)) {
      startWidthGr = asXSizableItem(item).spatialWidthGr;
      halfBlockWidth = allowHalfBlockWidth(asXSizableItem(item));
    } else {
      continue;
    }

    const ve = VesCache.current.findNodes(veid)[0] ?? null;
    if (ve != null && isTableInComposite(ve)) { continue; }
    result.push({
      itemId: item.id,
      startWidthGr,
      halfBlockWidth,
      maxWidthBl: ve == null ? null : maxInsideCompositeOrDocumentWidthBl(ve),
    });
  }
  return result.length > 0 ? result : undefined;
}


export function mouseMoveHandler(store: StoreContextModel) {
  if (store.history.currentPageVeid() == null) { return; }

  if (document.activeElement!.id.includes("toolbarTitleDiv")) {
    return;
  }

  const hasUser = store.user.getUserMaybe() != null;

  const currentMouseDesktopPx = CursorEventState.getLatestDesktopPx(store);

  if (NativeTextSelectionState.isReadOnlyDocumentTextSelectionActive()) {
    return;
  }

  // It is necessary to handle dialog moving at the global level, because sometimes the mouse position may
  // get outside the dialog area when being moved quickly.
  if (store.overlay.editUserSettingsInfo.get() != null) {
    if (UserSettingsMoveState.get() != null) {
      let changePx = vectorSubtract(currentMouseDesktopPx, UserSettingsMoveState.get()!.lastMousePosPx!);
      store.overlay.editUserSettingsInfo.set(({
        desktopBoundsPx: boundingBoxFromPosSize(vectorAdd(getBoundingBoxTopLeft(store.overlay.editUserSettingsInfo.get()!.desktopBoundsPx), changePx), { ...editUserSettingsSizePx })
      }));
      UserSettingsMoveState.get()!.lastMousePosPx = currentMouseDesktopPx;
      return;
    }
    if (isInside(currentMouseDesktopPx, store.overlay.editUserSettingsInfo.get()!.desktopBoundsPx)) {
      mouseMove_handleNoButtonDown(store, hasUser);
      return;
    }
  }

  if (MouseActionState.empty()) {
    mouseMove_handleNoButtonDown(store, hasUser);
    return;
  }
  setCopyMoveCursorOverride(copyDragIsUnderway());

  let deltaPx = vectorSubtract(currentMouseDesktopPx, MouseActionState.getStartPx()!);

  changeMouseActionStateMaybe(deltaPx, store, currentMouseDesktopPx, hasUser);

  switch (MouseActionState.getAction()) {
    case MouseAction.Ambiguous:
      return;
    case MouseAction.Resizing:
      mouseAction_resizing(deltaPx, store);
      return;
    case MouseAction.ResizingPopup:
      mouseAction_resizingPopup(deltaPx, store);
      return;
    case MouseAction.ResizingColumn:
      mouseAction_resizingColumn(deltaPx, store);
      return;
    case MouseAction.ResizingDockItem:
      mouseAction_resizingDockItem(deltaPx, store);
      return;
    case MouseAction.MovingPopup:
      mouseAction_movingPopup(deltaPx, store);
      return;
    case MouseAction.Moving:
      mouseAction_moving(deltaPx, currentMouseDesktopPx, store);
      dragAutoScroll_maybeStart(store);
      return;
    case MouseAction.ResizingDock:
      mouseAction_resizingDock(deltaPx, store);
      return;
    case MouseAction.ResizingListPageColumn:
      mouseAction_resizingListPageColumn(deltaPx, store);
      return;
    case MouseAction.ResizingCalendarMonth:
      mouseAction_resizingCalendarMonth(store);
      return;
    case MouseAction.ResizingCalendarRange:
      mouseAction_resizingCalendarRange(currentMouseDesktopPx, store);
      return;
    case MouseAction.Selecting:
      mouseAction_selecting(store);
      return;
    default:
      panic("unknown mouse action.");
  }
}


export function clearMouseOverState(store: StoreContextModel) {
  setCopyMoveCursorOverride(false);
  if (store.mouseOverTableHeader.get() != null) {
    store.mouseOverTableHeader.set(null);
  }
  if (lastMouseOverPath) {
    store.perVe.setMouseIsOver(lastMouseOverPath, false);
    lastMouseOverPath = null;
  }
  if (lastMouseOverOpenPopupPath) {
    store.perVe.setMouseIsOverOpenPopup(lastMouseOverOpenPopupPath, false);
    lastMouseOverOpenPopupPath = null;
  }
  if (lastMouseOverDocumentRowSidePath) {
    store.perVe.setMouseIsOverDocumentRowSide(lastMouseOverDocumentRowSidePath, false);
    lastMouseOverDocumentRowSidePath = null;
  }
  if (lastMouseOverCompositeMoveOutPath) {
    store.perVe.setMouseIsOverCompositeMoveOut(lastMouseOverCompositeMoveOutPath, false);
    lastMouseOverCompositeMoveOutPath = null;
  }
  if (lastMouseOverCatalogPagePath) {
    store.perVe.setMoveOverRowNumber(lastMouseOverCatalogPagePath, -1);
    lastMouseOverCatalogPagePath = null;
  }
  if (lastMouseOverSearchGridPagePath) {
    store.perVe.setMoveOverIndex(lastMouseOverSearchGridPagePath, -1);
    lastMouseOverSearchGridPagePath = null;
  }
}

function findAncestorVe(
  ve: VisualElement | null,
  matches: (candidate: VisualElement) => boolean,
): VisualElement | null {
  let current = ve;
  while (current) {
    if (matches(current)) {
      return current;
    }
    if (!current.parentPath) {
      return null;
    }
    current = VesCache.current.readNode(current.parentPath) ?? null;
  }
  return null;
}

function hoveredVeCandidates(hitInfo: ReturnType<typeof HitInfoFns.hit>): Array<VisualElement | null> {
  return [
    hitInfo.overVes?.get() ?? null,
    hitInfo.subSubRootVe ?? null,
    hitInfo.subRootVe ?? null,
    hitInfo.rootVes.get(),
  ];
}

function findAncestorVeAcrossCandidates(
  hitInfo: ReturnType<typeof HitInfoFns.hit>,
  matches: (candidate: VisualElement) => boolean,
): VisualElement | null {
  for (const candidate of hoveredVeCandidates(hitInfo)) {
    const match = findAncestorVe(candidate, matches);
    if (match) {
      return match;
    }
  }
  return null;
}

function isCatalogPageVe(ve: VisualElement): boolean {
  return isPage(ve.displayItem) && asPageItem(ve.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Catalog;
}

function isCatalogResultPageVe(ve: VisualElement): boolean {
  return isCatalogPageVe(ve) && hasCatalogResultContext(asPageItem(ve.displayItem));
}

function isGridResultPageVe(ve: VisualElement): boolean {
  if (!isPage(ve.displayItem)) {
    return false;
  }
  const pageItem = asPageItem(ve.displayItem);
  return pageItem.arrangeAlgorithm == ArrangeAlgorithm.Grid && hasCatalogResultContext(pageItem);
}

function isCatalogChildPageVe(ve: VisualElement | null): boolean {
  if (!ve || !isPage(ve.displayItem) || !ve.parentPath) {
    return false;
  }
  const parentVe = VesCache.current.readNode(ve.parentPath) ?? null;
  return parentVe != null &&
    isPage(parentVe.displayItem) &&
    asPageItem(parentVe.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Catalog;
}

function resolveCatalogRowOwner(ve: VisualElement | null): { pageVe: VisualElement, rowNumber: number } | null {
  let current = ve;
  let result: { pageVe: VisualElement, rowNumber: number } | null = null;
  while (current) {
    if (current.row != null && current.parentPath) {
      const parentVe = VesCache.current.readNode(current.parentPath) ?? null;
      if (parentVe && isCatalogPageVe(parentVe)) {
        result = {
          pageVe: parentVe,
          rowNumber: current.row,
        };
      }
    }
    if (!current.parentPath) {
      return result;
    }
    current = VesCache.current.readNode(current.parentPath) ?? null;
  }
  return result;
}

function resolveCatalogPageVe(
  hitInfo: ReturnType<typeof HitInfoFns.hit>,
  rowOwner: { pageVe: VisualElement, rowNumber: number } | null,
): VisualElement | null {
  return rowOwner?.pageVe ??
    findAncestorVeAcrossCandidates(hitInfo, isCatalogResultPageVe) ??
    findAncestorVeAcrossCandidates(hitInfo, isCatalogPageVe);
}

function catalogRowNumberFromBounds(
  store: StoreContextModel,
  desktopPosPx: Vector,
  catalogPageVe: VisualElement,
): number {
  if (!catalogPageVe.childAreaBoundsPx || !catalogPageVe.viewportBoundsPx) {
    return -1;
  }

  const catalogViewportBoundsPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, catalogPageVe);
  const scrollVeid = VeFns.actualVeidFromVe(catalogPageVe);
  const scrollYPx = Math.max(0, catalogPageVe.childAreaBoundsPx.h - catalogPageVe.viewportBoundsPx.h) *
    store.perItem.getPageScrollYProp(scrollVeid);
  const localY = desktopPosPx.y - catalogViewportBoundsPx.y + scrollYPx;
  const rowHeightPx = catalogPageVe.cellSizePx?.h ?? 0;
  const numRows = catalogPageVe.numRows ?? 0;
  const rowsTopPx = catalogResultControlsTopInsetPx(asPageItem(catalogPageVe.displayItem)) ?? CATALOG_VERTICAL_MARGIN_PX;
  const rowsBottomPx = rowsTopPx + numRows * rowHeightPx;
  if (rowHeightPx <= 0 || localY < rowsTopPx || localY >= rowsBottomPx) {
    return -1;
  }
  return Math.min(Math.floor((localY - rowsTopPx) / rowHeightPx), Math.max(numRows - 1, 0));
}

function rowNumberFromAncestorUntilPage(overVe: VisualElement | null, pageVe: VisualElement): number {
  let current = overVe;
  const pagePath = VeFns.veToPath(pageVe);
  while (current && VeFns.veToPath(current) != pagePath) {
    if (current.row != null) {
      return current.row;
    }
    if (!current.parentPath) {
      return -1;
    }
    current = VesCache.current.readNode(current.parentPath) ?? null;
  }
  return -1;
}

function currentCatalogRowHover(store: StoreContextModel, desktopPosPx: Vector, hitInfo: ReturnType<typeof HitInfoFns.hit>): { pagePath: string | null, rowNumber: number } {
  const overVe = hitInfo.overVes?.get() ?? null;
  const rowOwner = resolveCatalogRowOwner(overVe);
  const catalogPageVe = resolveCatalogPageVe(hitInfo, rowOwner);

  if (!catalogPageVe) {
    return { pagePath: null, rowNumber: -1 };
  }

  if (!isCatalogResultPageVe(catalogPageVe)) {
    return { pagePath: null, rowNumber: -1 };
  }

  let rowNumber = rowOwner?.rowNumber ?? catalogRowNumberFromBounds(store, desktopPosPx, catalogPageVe);

  if (rowNumber < 0 && typeof hitInfo.overElementMeta?.catalogRowNumber != "undefined") {
    rowNumber = hitInfo.overElementMeta.catalogRowNumber;
  }

  if (rowNumber < 0) {
    rowNumber = rowNumberFromAncestorUntilPage(overVe, catalogPageVe);
  }
  return {
    pagePath: VeFns.veToPath(catalogPageVe),
    rowNumber,
  };
}

function gridResultCellIndexFromBounds(
  store: StoreContextModel,
  desktopPosPx: Vector,
  gridPageVe: VisualElement,
  pageItem: ReturnType<typeof asPageItem>,
): number {
  if (!gridPageVe.childAreaBoundsPx || !gridPageVe.viewportBoundsPx || !gridPageVe.cellSizePx) {
    return -1;
  }

  const gridViewportBoundsPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, gridPageVe);
  const scrollVeid = VeFns.actualVeidFromVe(gridPageVe);
  const scrollYPx = Math.max(0, gridPageVe.childAreaBoundsPx.h - gridPageVe.viewportBoundsPx.h) *
    store.perItem.getPageScrollYProp(scrollVeid);
  const pageSidePaddingPx = calcJustifiedPagePaddingPx(gridPageVe.childAreaBoundsPx.w, pageItem.justifiedRowAspect);
  const pageTopPaddingPx = catalogResultControlsTopInsetPx(asPageItem(gridPageVe.displayItem)) ?? pageSidePaddingPx;
  const localX = desktopPosPx.x - gridViewportBoundsPx.x - pageSidePaddingPx;
  const localY = desktopPosPx.y - gridViewportBoundsPx.y + scrollYPx - pageTopPaddingPx;
  const cellW = gridPageVe.cellSizePx.w;
  const cellH = gridPageVe.cellSizePx.h;
  const contentWidthPx = cellW * Math.max(1, pageItem.gridNumberOfColumns);
  const contentHeightPx = cellH * Math.max(0, gridPageVe.numRows ?? 0);
  if (cellW <= 0 || cellH <= 0 || localX < 0 || localX >= contentWidthPx || localY < 0 || localY >= contentHeightPx) {
    return -1;
  }

  const col = Math.floor(localX / cellW);
  const row = Math.floor(localY / cellH);
  const rawIndex = row * Math.max(1, pageItem.gridNumberOfColumns) + col;
  if (rawIndex < 0 || rawIndex >= pageItem.computed_children.length) {
    return -1;
  }
  return rawIndex;
}

function directChildOfPage(overVe: VisualElement | null, pageVe: VisualElement): VisualElement | null {
  let current = overVe;
  let directChild: VisualElement | null = null;
  const pagePath = VeFns.veToPath(pageVe);
  while (current && VeFns.veToPath(current) != pagePath) {
    directChild = current;
    if (!current.parentPath) {
      return null;
    }
    current = VesCache.current.readNode(current.parentPath) ?? null;
  }
  return directChild;
}

function currentSearchGridCellHover(store: StoreContextModel, desktopPosPx: Vector, hitInfo: ReturnType<typeof HitInfoFns.hit>): { pagePath: string | null, resultIndex: number } {
  const overVe = hitInfo.overVes?.get() ?? null;
  const gridPageVe = findAncestorVeAcrossCandidates(hitInfo, isGridResultPageVe);

  if (!gridPageVe) {
    return { pagePath: null, resultIndex: -1 };
  }

  const pageItem = asPageItem(gridPageVe.displayItem);
  let resultIndex = typeof hitInfo.overElementMeta?.searchGridCellIndex != "undefined"
    ? hitInfo.overElementMeta.searchGridCellIndex
    : gridResultCellIndexFromBounds(store, desktopPosPx, gridPageVe, pageItem);

  if (resultIndex < 0 && overVe) {
    const directChildOfGridPage = directChildOfPage(overVe, gridPageVe);
    if (directChildOfGridPage && directChildOfGridPage.row != null && directChildOfGridPage.col != null) {
      resultIndex = directChildOfGridPage.row * Math.max(1, pageItem.gridNumberOfColumns) + directChildOfGridPage.col;
    }
  }
  return {
    pagePath: VeFns.veToPath(gridPageVe),
    resultIndex,
  };
}


function changeMouseActionStateMaybe(
  deltaPx: Vector,
  store: StoreContextModel,
  desktopPosPx: Vector,
  hasUser: boolean) {
  if (!MouseActionState.isAction(MouseAction.Ambiguous)) { return; }
  if (!hasUser) { return; }

  if (!(Math.abs(deltaPx.x) > MOUSE_MOVE_AMBIGUOUS_PX || Math.abs(deltaPx.y) > MOUSE_MOVE_AMBIGUOUS_PX)) {
    return;
  }

  const activeVisualElementSignal = MouseActionState.getActiveVisualElementSignal();
  if (!activeVisualElementSignal) {
    store.anItemIsMoving.set(false);
    return;
  }
  let activeVisualElement = activeVisualElementSignal.get();
  let activeItem = asPositionalItem(VeFns.treeItem(activeVisualElement));

  if (MouseActionState.getHitMeta()?.queryChatTurnMarkdown) {
    moving_initiateQueryChatTurnMarkdown(store, activeVisualElement, desktopPosPx);

  } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.CalendarRangeResize)) {
    const rangeItemId = MouseActionState.getHitMeta()?.calendarRangeItemId ?? null;
    const rangeItem = rangeItemId == null ? null : itemState.get(rangeItemId);
    if (rangeItem == null || !itemCanEdit(rangeItem) ||
      !isPage(activeVisualElement.displayItem) ||
      asPageItem(activeVisualElement.displayItem).arrangeAlgorithm != ArrangeAlgorithm.Calendar) {
      store.anItemIsResizing.set(false);
      return;
    }
    MouseActionState.setCalendarRangeResize({
      itemId: rangeItem.id,
      occurrenceItemId: MouseActionState.getHitMeta()?.calendarRangeOccurrenceItemId ?? rangeItem.id,
      rangeStartDateTime: MouseActionState.getHitMeta()?.calendarRangeStartDateTime ?? rangeItem.dateTime,
      originalEndDateTime: rangeItem.endDateTime,
      edgeDirection: 0,
      edgeEnteredAtMs: 0,
    });
    store.anItemIsResizing.set(true);
    MouseActionState.setAction(MouseAction.ResizingCalendarRange);

  } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.Resize | HitboxFlags.WidthResize)) {
    activeItem = resolveActiveTreeItemForResize(activeVisualElement);
    if (!itemCanResize(activeItem)) {
      store.anItemIsResizing.set(false);
      return;
    }
    MouseActionState.setStartPosBl(null);
    if (activeVisualElement.flags & VisualElementFlags.Popup) {
      const parentVe = MouseActionState.readVisualElement(activeVisualElement.parentPath)!;
      const parentPage = asPageItem(parentVe.displayItem);
      const popupItem = activeVisualElement.displayItem;
      if (popupUsesParentBlockCoordinates(store, parentPage)) {
        MouseActionState.setStartWidthBl(activeVisualElement.linkItemMaybe!.spatialWidthGr / GRID_SIZE);

        if (isNote(popupItem) && (asNoteItem(popupItem).flags & NoteFlags.ExplicitHeight)) {
          if (activeVisualElement.actualLinkItemMaybe != null) {
            MouseActionState.setStartHeightBl(activeVisualElement.actualLinkItemMaybe.spatialHeightGr / GRID_SIZE);
          } else {
            MouseActionState.setStartHeightBl(asNoteItem(popupItem).spatialHeightGr / GRID_SIZE);
          }
        } else if (activeVisualElement.linkItemMaybe!.spatialHeightGr) {
          MouseActionState.setStartHeightBl(activeVisualElement.linkItemMaybe!.spatialHeightGr / GRID_SIZE);
        } else {
          MouseActionState.setStartHeightBl(null);
        }
      } else {
        // Cell-based popup (grid, justified, calendar)
        if (parentPage.arrangeAlgorithm == ArrangeAlgorithm.Calendar && !isPage(popupItem) && !isImage(popupItem)) {
          const actualLinkItemMaybe = activeVisualElement.actualLinkItemMaybe;
          if (actualLinkItemMaybe != null) {
            MouseActionState.setStartWidthBl(actualLinkItemMaybe.spatialWidthGr / GRID_SIZE);
          } else if (isXSizableItem(popupItem)) {
            MouseActionState.setStartWidthBl(asXSizableItem(popupItem).spatialWidthGr / GRID_SIZE);
          } else if (activeVisualElement.blockSizePx != null && activeVisualElement.blockSizePx.w > 0) {
            MouseActionState.setStartWidthBl(activeVisualElement.boundsPx.w / activeVisualElement.blockSizePx.w);
          } else {
            MouseActionState.setStartWidthBl(activeVisualElement.boundsPx.w / NATURAL_BLOCK_SIZE_PX.w);
          }

          if (isNote(popupItem) && (asNoteItem(popupItem).flags & NoteFlags.ExplicitHeight)) {
            MouseActionState.setStartHeightBl((actualLinkItemMaybe?.spatialHeightGr ?? asNoteItem(popupItem).spatialHeightGr) / GRID_SIZE);
          } else if (isYSizableItem(popupItem)) {
            MouseActionState.setStartHeightBl((actualLinkItemMaybe?.spatialHeightGr ?? asYSizableItem(popupItem).spatialHeightGr) / GRID_SIZE);
          } else {
            MouseActionState.setStartHeightBl(null);
          }
        } else if (isPage(popupItem)) {
          MouseActionState.setStartWidthBl(PageFns.getCellPopupWidthNormForParent(parentPage, asPageItem(popupItem)));
          MouseActionState.setStartHeightBl(null);
        } else if (isImage(popupItem)) {
          MouseActionState.setStartWidthBl(ImageFns.getCellPopupWidthNormForParent(asImageItem(popupItem), store.desktopMainAreaBoundsPx()));
          MouseActionState.setStartHeightBl(null);
        } else {
          MouseActionState.setStartWidthBl(parentPage.defaultCellPopupWidthNorm);
          MouseActionState.setStartHeightBl(null);
        }
      }
      MouseActionState.setAction(MouseAction.ResizingPopup);
    } else {
      MouseActionState.setStartWidthBl(isLink(activeItem) ? asLinkItem(activeItem).spatialWidthGr / GRID_SIZE : asXSizableItem(activeItem).spatialWidthGr / GRID_SIZE);

      if (isYSizableItem(activeItem)) {
        MouseActionState.setStartHeightBl(asYSizableItem(activeItem).spatialHeightGr / GRID_SIZE);
      } else if (isStandInType(activeItem) && (isYSizableItem(activeVisualElement.displayItem) || isNote(activeVisualElement.displayItem))) {
        MouseActionState.setStartHeightBl((activeItem as StandInItem).spatialHeightGr / GRID_SIZE);
      } else if (isNote(activeItem) && (asNoteItem(activeItem).flags & NoteFlags.ExplicitHeight)) {
        MouseActionState.setStartHeightBl(asNoteItem(activeItem).spatialHeightGr / GRID_SIZE);
      } else {
        MouseActionState.setStartHeightBl(null);
      }
      MouseActionState.setGroupResizeItems(groupResizeItemsFromSelectionMaybe(store, activeVisualElement, activeItem));
      if (isTable(activeVisualElement.displayItem)) {
        let parent = MouseActionState.readVisualElement(activeVisualElement.parentPath);
        while (parent && isComposite(parent.displayItem)) {
          parent = MouseActionState.readVisualElement(parent.parentPath);
        }
        if (parent && isPage(parent.displayItem) && asPageItem(parent.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Document) {
          MouseActionState.setResizeDocumentScroll(VeFns.veToPath(parent), VeFns.pageScrollOffsetPx(store, parent).y);
        }
      }
      store.anItemIsResizing.set(true);
      MouseActionState.setAction(MouseAction.Resizing);
    }

  } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.HorizontalResize)) {
    if (!isTableColumnResize(activeVisualElement, HitboxFlags.HorizontalResize) &&
      !itemCanResize(VeFns.treeItem(activeVisualElement))) {
      store.anItemIsResizing.set(false);
      return;
    }
    MouseActionState.setStartPosBl(null);
    MouseActionState.setStartHeightBl(null);
    if (activeVisualElement.flags & VisualElementFlags.IsDock) {
      MouseActionState.setAction(MouseAction.ResizingDock);
      MouseActionState.setStartWidthBl(store.getCurrentDockWidthPx() / NATURAL_BLOCK_SIZE_PX.w);
    } else if (isPage(activeVisualElement.displayItem) &&
      asPageItem(activeVisualElement.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Calendar &&
      MouseActionState.getHitMeta()?.calendarDividerMonth != null) {
      const dividerMonth = MouseActionState.getHitMeta()!.calendarDividerMonth!;
      const currentResize = store.perVe.getCalendarMonthResize(VeFns.veToPath(activeVisualElement));
      const startResize = currentResize != null &&
        (currentResize.month == dividerMonth || currentResize.month == dividerMonth + 1)
        ? { ...currentResize }
        : null;
      MouseActionState.setStartCalendarMonthResize(startResize);
      MouseActionState.setAction(MouseAction.ResizingCalendarMonth);
    } else if (isPage(activeVisualElement.displayItem) && activeVisualElement.tableBodyViewportBoundsPx != null) {
      const colNum = MouseActionState.getHitMeta()!.colNum!;
      MouseActionState.setStartWidthBl(asPageItem(activeVisualElement.displayItem).tableColumns[colNum].widthGr / GRID_SIZE);
      MouseActionState.setAction(MouseAction.ResizingColumn);
    } else if (isPage(activeVisualElement.displayItem)) {
      MouseActionState.setStartWidthBl(asPageItem(activeVisualElement.displayItem).listWidthGr / GRID_SIZE);
      MouseActionState.setAction(MouseAction.ResizingListPageColumn);
    } else {
      const colNum = MouseActionState.getHitMeta()!.colNum!;
      if (activeVisualElement.linkItemMaybe != null) {
        MouseActionState.setStartWidthBl(asTableItem(activeVisualElement.displayItem).tableColumns[colNum].widthGr / GRID_SIZE);
      } else {
        MouseActionState.setStartWidthBl(asTableItem(activeItem).tableColumns[colNum].widthGr / GRID_SIZE);
      }
      MouseActionState.setAction(MouseAction.ResizingColumn);
    }

  } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.VerticalResize)) {
    if (!itemCanResize(VeFns.treeItem(activeVisualElement))) {
      store.anItemIsResizing.set(false);
      return;
    }
    MouseActionState.setAction(MouseAction.ResizingDockItem);

  } else if (MouseActionState.hitboxTypeIncludes(HitboxFlags.Move) ||
    MouseActionState.compositeHitboxTypeIncludes(HitboxFlags.Move)) {
    if (!MouseActionState.hitboxTypeIncludes(HitboxFlags.Move) &&
      MouseActionState.compositeHitboxTypeIncludes(HitboxFlags.Move)) {
      // if the composite move hitbox is hit, but not the child, then swap out the active element.
      MouseActionState.setHitboxTypeOnMouseDown(MouseActionState.getCompositeHitboxTypeOnMouseDown());
      if (!MouseActionState.switchActiveElementToComposite()) {
        store.anItemIsMoving.set(false);
        return;
      }
      const newActiveSignal = MouseActionState.getActiveVisualElementSignal();
      if (!newActiveSignal) {
        store.anItemIsMoving.set(false);
        return;
      }
      activeVisualElement = newActiveSignal.get();
      activeItem = asPositionalItem(VeFns.treeItem(activeVisualElement));
    }
    const { shiftDown } = dragModifiers(store, activeVisualElement);
    const shiftTextMaterializeMove = shiftDown && isText(activeVisualElement.displayItem);
    const shiftItemCopyMove = shiftDown && itemCanCopy(VeFns.treeItem(activeVisualElement));
    if (!itemCanMove(VeFns.treeItem(activeVisualElement)) && !shiftTextMaterializeMove && !shiftItemCopyMove) {
      store.anItemIsMoving.set(false);
      return;
    }
    MouseActionState.setStartWidthBl(null);
    MouseActionState.setStartHeightBl(null);
    if (activeVisualElement.flags & VisualElementFlags.Popup) {
      store.anItemIsMoving.set(true);
      MouseActionState.setAction(MouseAction.MovingPopup);
      const popupVe = activeVisualElement;
      const popupItem = popupVe.displayItem;
      const parentVe = MouseActionState.readVisualElement(popupVe.parentPath)!;
      const parentPage = asPageItem(parentVe.displayItem);
      if (popupUsesParentBlockCoordinates(store, parentPage)) {
        let popupPositionGr;

        // Check for attachment popup
        const currentPopupSpec = store.history.currentPopupSpec();
        const isFromAttachment = currentPopupSpec?.isFromAttachment ?? false;
        const isSourceTopLeftAnchored = currentPopupSpec?.sourceTopLeftGr != null && !isPage(popupItem) && !isImage(popupItem);

        if (isFromAttachment || isSourceTopLeftAnchored) {
          const { linkItem, widthGr, heightGr } = calcSpatialPopupGeometry(
            store, parentPage, currentPopupSpec!.actualVeid, parentVe.childAreaBoundsPx!,
            parentVe.viewportBoundsPx == null ? null : viewportBoundsRelativeToPagePx(parentVe.boundsPx, parentVe.viewportBoundsPx));
          const centerX = linkItem.spatialPositionGr.x + (widthGr ?? 0) / 2.0;
          const centerY = linkItem.spatialPositionGr.y + (heightGr ?? 0) / 2.0;
          popupPositionGr = { x: centerX, y: centerY };
        } else if (isPage(popupItem)) {
          popupPositionGr = PageFns.getPopupPositionGrForParent(parentPage, asPageItem(popupItem));
        } else if (isImage(popupItem)) {
          popupPositionGr = ImageFns.getPopupPositionGrForParent(parentPage, asImageItem(popupItem));
        } else {
          popupPositionGr = parentPage.defaultPopupPositionGr;
        }
        MouseActionState.setStartPosBl({ x: popupPositionGr.x / GRID_SIZE, y: popupPositionGr.y / GRID_SIZE });
      } else {
        let popupPositionNorm;
        if (isPage(popupItem)) {
          popupPositionNorm = PageFns.getCellPopupPositionNormForParent(parentPage, asPageItem(popupItem));
        } else if (isImage(popupItem)) {
          popupPositionNorm = ImageFns.getCellPopupPositionNormForParent(asImageItem(popupItem));
        } else {
          popupPositionNorm = parentPage.defaultCellPopupPositionNorm;
        }
        MouseActionState.setStartPosBl({ x: popupPositionNorm.x, y: popupPositionNorm.y });
      }
    } else {
      moving_initiate(store, activeItem, activeVisualElement, desktopPosPx);
    }
  } else if (veFlagIsRoot(activeVisualElement.flags)) {
    if (isPage(activeVisualElement.displayItem)) {
      const arrangeAlgorithm = activeVisualElement.linkItemMaybe?.overrideArrangeAlgorithm ??
        asPageItem(activeVisualElement.displayItem).arrangeAlgorithm;
      const isListTextPreview = !!(activeVisualElement.flags & VisualElementFlags.ListPageRoot) &&
        isVirtualTextDocumentPage(activeVisualElement.displayItem.id);
      // List rows cannot be marquee-selected. The list root also owns the background around a
      // non-page selected item; selected pages have their own root and retain their selection behavior.
      // Text previews have a virtual page root, but still represent a single non-page item.
      if (arrangeAlgorithm == ArrangeAlgorithm.Calendar || arrangeAlgorithm == ArrangeAlgorithm.List || isListTextPreview) {
        store.overlay.selectionMarqueePx.set(null);
        return;
      }
    }
    MouseActionState.setAction(MouseAction.Selecting);
    const startPx = MouseActionState.getStartPx()!;
    selectionStartScrollPx = VeFns.pageScrollOffsetPx(store, MouseActionState.readSelectionRoot()!);
    store.overlay.selectionMarqueePx.set({ x: startPx.x, y: startPx.y, w: 0, h: 0 });
    store.overlay.selectedVeids.set([]);
    // Nothing is highlighted at this point. Keeping the signature of the previous marquee would make a first rect
    // that covers the same items look unchanged, and they would not highlight until the selection changed.
    lastSelectionSignature = "";
    cancelPendingSelectionArrange();
  }
}


/**
 * Where the marquee started, in desktop px. It is held to the content under the mouse down point, so it moves with the
 * page as the page scrolls and may then lie outside the page viewport.
 */
function selectionStartPx(store: StoreContextModel, selectionRootVe: VisualElement): Vector {
  const scrollPx = VeFns.pageScrollOffsetPx(store, selectionRootVe);
  return vectorSubtract(MouseActionState.getStartPx()!, vectorSubtract(scrollPx, selectionStartScrollPx));
}

function selectionRectFromStartAndCurrent(store: StoreContextModel, selectionRootVe: VisualElement, viewportPx: BoundingBox): BoundingBox {
  const start = selectionStartPx(store, selectionRootVe);
  // The end is held inside the viewport. Dragging past an edge scrolls the page instead (dragAutoScrollTick), and
  // the marquee must not take in content that has not been scrolled into view.
  const cursor = CursorEventState.getLatestDesktopPx(store);
  const current = {
    x: Math.min(Math.max(cursor.x, viewportPx.x), viewportPx.x + viewportPx.w),
    y: Math.min(Math.max(cursor.y, viewportPx.y), viewportPx.y + viewportPx.h),
  };
  const x = Math.min(start.x, current.x);
  const y = Math.min(start.y, current.y);
  const w = Math.abs(current.x - start.x);
  const h = Math.abs(current.y - start.y);
  return { x, y, w, h };
}

function selectionSignature(selected: Array<{ itemId: string; linkIdMaybe: string | null }>): string {
  const ids = selected.map(s => s.itemId + (s.linkIdMaybe ? `[${s.linkIdMaybe}]` : ""));
  ids.sort();
  return ids.join(",");
}

function cancelPendingSelectionArrange() {
  if (pendingSelectionArrangeTimeout != null) {
    clearTimeout(pendingSelectionArrangeTimeout);
    pendingSelectionArrangeTimeout = null;
  }
}

function arrangeForSelection(store: StoreContextModel, signature: string) {
  lastSelectionSignature = signature;
  lastSelectionArrangeTimeMs = Date.now();
  arrangeNow(store, "selection-marquee-update");
}

/**
 * Whether the marquee span [selStart, selStart + selLen) overlaps the item span [start, start + len) on one axis. A
 * zero-length marquee span is a line, and overlaps when it lies within the item span.
 */
function overlaps(selStart: number, selLen: number, start: number, len: number): boolean {
  if (selLen <= 0) { return start <= selStart && selStart < start + len; }
  return Math.max(selStart, start) < Math.min(selStart + selLen, start + len);
}

/**
 * The items covered by the marquee, as of the latest cursor position.
 */
export function marqueeSelection(store: StoreContextModel): Array<{ itemId: string; linkIdMaybe: string | null }> {
  const selectionRootVe = MouseActionState.readSelectionRoot()!;
  const viewportPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, selectionRootVe);
  // Not clipped to the viewport: the part scrolled out of view was covered by the marquee as the page scrolled.
  const selectionRect = selectionRectFromStartAndCurrent(store, selectionRootVe, viewportPx);
  // A drag straight along one axis gives a marquee with no width or height, which must still select what it crosses.
  if (selectionRect.w <= 0 && selectionRect.h <= 0) { return []; }

  const selected: Array<{ itemId: string; linkIdMaybe: string | null }> = [];
  const selectedSet = new Set<string>();
  const selectionRootItemId = selectionRootVe.displayItem.id;
  const addVisualElementToSelection = (ve: VisualElement) => {
    const treeItem = ve.actualLinkItemMaybe ?? ve.displayItem;
    if (treeItem.relationshipToParent != RelationshipToParent.Child ||
      treeItem.parentId != selectionRootItemId) {
      return;
    }

    const itemId = ve.displayItem.id;
    const linkIdMaybe = ve.actualLinkItemMaybe ? ve.actualLinkItemMaybe.id : null;
    const key = itemId + (linkIdMaybe ? `[${linkIdMaybe}]` : "");
    if (!selectedSet.has(key)) { selected.push({ itemId, linkIdMaybe }); selectedSet.add(key); }
  };
  const intersectsSelection = (ve: VisualElement) => {
    if (ve.flags & VisualElementFlags.LineItem) { return false; }
    const veBox = VeFns.veViewportBoundsRelativeToDesktopPx(store, ve);
    if (veBox.w <= 0 || veBox.h <= 0) { return false; }
    return overlaps(selectionRect.x, selectionRect.w, veBox.x, veBox.w) &&
      overlaps(selectionRect.y, selectionRect.h, veBox.y, veBox.h);
  };
  const rootPath = MouseActionState.getSelectionRootPath()!;
  const stack: string[] = [rootPath];
  while (stack.length > 0) {
    const path = stack.pop()!;
    const ves = MouseActionState.getVisualElementSignal(path);
    if (!ves) { continue; }
    const ve = ves.get();
    // A marquee that starts outside an embedded interactive page selects that page as a boundary.
    if (path != rootPath && (ve.flags & VisualElementFlags.EmbeddedInteractiveRoot)) {
      if (intersectsSelection(ve)) {
        const parentVe = ve.parentPath ? MouseActionState.readVisualElement(ve.parentPath) : null;
        addVisualElementToSelection(parentVe && isComposite(parentVe.displayItem) ? parentVe : ve);
      }
      continue;
    }
    if (ve.parentPath && !(ve.flags & VisualElementFlags.LineItem)) {
      if (intersectsSelection(ve)) {
        // If inside a composite, select the composite parent instead of the child
        if (ve.flags & VisualElementFlags.InsideCompositeOrDoc) {
          const parentVe = MouseActionState.readVisualElement(ve.parentPath)!;
          if (isComposite(parentVe.displayItem)) {
            addVisualElementToSelection(parentVe);
            continue;
          }
        }

        const isSelectableContainer = isTable(ve.displayItem);
        if ((!(ve.flags & VisualElementFlags.ShowChildren) || isSelectableContainer || isVeTranslucentPage(ve)) && !(ve.flags & VisualElementFlags.Popup)) {
          addVisualElementToSelection(ve);
        }
      }
    }
    for (const child of VesCache.render.getChildren(VeFns.veToPath(ve))()) { stack.push(VeFns.veToPath(child.get())); }
    for (const att of VesCache.render.getAttachments(VeFns.veToPath(ve))()) { stack.push(VeFns.veToPath(att.get())); }
  }
  return selected;
}

/**
 * Scroll the page under a document item drag or a selection marquee. Run per frame so holding the pointer still
 * at an edge keeps scrolling.
 */
function dragAutoScroll_maybeStart(store: StoreContextModel) {
  if (dragAutoScrollFrame != null) { return; }
  dragAutoScrollLastTimeMs = null;
  dragAutoScrollRemainderPx = { x: 0, y: 0 };
  dragAutoScrollFrame = requestAnimationFrame(timeMs => dragAutoScrollTick(store, timeMs));
}

export function stopDragAutoScroll() {
  if (dragAutoScrollFrame == null) { return; }
  cancelAnimationFrame(dragAutoScrollFrame);
  dragAutoScrollFrame = null;
}

function dragAutoScrollSpeedPxPerS(cursorPx: number, viewportStartPx: number, viewportSizePx: number, selectionStartPx?: number): number {
  const edgePx = Math.min(DRAG_AUTO_SCROLL_EDGE_PX, viewportSizePx / 4);
  if (edgePx <= 0) { return 0; }
  // Full speed is reached at the edge itself, not past it: the page edge is often the window edge, where the cursor
  // stops.
  const depthFromEndPx = cursorPx - (viewportStartPx + viewportSizePx - edgePx);
  if (depthFromEndPx > 0 && (selectionStartPx == null || cursorPx > selectionStartPx)) {
    return DRAG_AUTO_SCROLL_MAX_PX_PER_S * Math.min(1, depthFromEndPx / edgePx);
  }
  const depthFromStartPx = viewportStartPx + edgePx - cursorPx;
  if (depthFromStartPx > 0 && (selectionStartPx == null || cursorPx < selectionStartPx)) {
    return -DRAG_AUTO_SCROLL_MAX_PX_PER_S * Math.min(1, depthFromStartPx / edgePx);
  }
  return 0;
}

function documentDragScrollPage(store: StoreContextModel): VisualElement | null {
  if (!MouseActionState.isAction(MouseAction.Moving) || !store.anItemIsMoving.get()) { return null; }
  // The drop target can itself be a table, composite or closed page in the document.
  const pageVe = findAncestorVe(MouseActionState.readMoveOverContainer(),
    ve => isPage(ve.displayItem) && !!(ve.flags & VisualElementFlags.ShowChildren));
  return pageVe && asPageItem(pageVe.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Document ? pageVe : null;
}

function dragAutoScrollTick(store: StoreContextModel, timeMs: number) {
  dragAutoScrollFrame = null;
  const selecting = MouseActionState.isAction(MouseAction.Selecting);
  const pageVe = selecting ? MouseActionState.readSelectionRoot() : documentDragScrollPage(store);
  if (!pageVe || !(pageVe.flags & VisualElementFlags.ShowChildren) ||
    !pageVe.childAreaBoundsPx || pageVe.tableBodyViewportBoundsPx != null) { return; }

  const viewportPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, pageVe);
  const cursorPx = CursorEventState.getLatestDesktopPx(store);
  // A marquee can extend past the viewport. An item can leave the page for another drop target.
  if (!selecting && !isInside(cursorPx, viewportPx)) { return; }
  const startPx = selecting ? selectionStartPx(store, pageVe) : null;
  const speedPxPerS = {
    x: startPx == null ? 0 : dragAutoScrollSpeedPxPerS(cursorPx.x, viewportPx.x, viewportPx.w, startPx.x),
    y: dragAutoScrollSpeedPxPerS(cursorPx.y, viewportPx.y, viewportPx.h, startPx?.y),
  };
  if (speedPxPerS.x == 0 && speedPxPerS.y == 0) { return; }

  const dtS = dragAutoScrollLastTimeMs == null ? 1 / 60 : Math.min(0.1, (timeMs - dragAutoScrollLastTimeMs) / 1000);
  dragAutoScrollLastTimeMs = timeMs;

  // As in pageAncestorScrollOffsetPx, scroll props are relative to the viewport.
  const pageViewportPx = pageVe.viewportBoundsPx ?? pageVe.boundsPx;
  const scrollRangePx = {
    x: Math.max(0, pageVe.childAreaBoundsPx.w - pageViewportPx.w),
    y: Math.max(0, pageVe.childAreaBoundsPx.h - pageViewportPx.h),
  };
  const scrollPx = VeFns.pageScrollOffsetPx(store, pageVe);
  // Whole px only, carrying the remainder: the page's DOM scroll handler writes the scroll position back rounded, which
  // would swallow sub-pixel steps at low speeds.
  const stepPx = (axis: "x" | "y") => {
    const wantPx = speedPxPerS[axis] * dtS + dragAutoScrollRemainderPx[axis];
    const wholePx = Math.trunc(wantPx);
    dragAutoScrollRemainderPx[axis] = wantPx - wholePx;
    return Math.min(Math.max(scrollPx[axis] + wholePx, 0), scrollRangePx[axis]);
  };
  const nextScrollPx = { x: stepPx("x"), y: stepPx("y") };
  const atLimit =
    (speedPxPerS.x == 0 || (speedPxPerS.x < 0 ? scrollPx.x <= 0 : scrollPx.x >= scrollRangePx.x)) &&
    (speedPxPerS.y == 0 || (speedPxPerS.y < 0 ? scrollPx.y <= 0 : scrollPx.y >= scrollRangePx.y));
  if (atLimit) { return; }

  const scrollVeid = pageScrollVeid(store, pageVe);
  if (nextScrollPx.x != scrollPx.x && scrollRangePx.x > 0) {
    store.perItem.setPageScrollXProp(scrollVeid, nextScrollPx.x / scrollRangePx.x);
  }
  if (nextScrollPx.y != scrollPx.y && scrollRangePx.y > 0) {
    store.perItem.setPageScrollYProp(scrollVeid, nextScrollPx.y / scrollRangePx.y);
  }
  if (selecting) {
    updateSelectionMarquee(store);
  } else if (nextScrollPx.y != scrollPx.y) {
    // Scrolling moves rows under the cursor. Refresh both the drop target and the item preview before release.
    mouseAction_moving(vectorSubtract(cursorPx, MouseActionState.getStartPx()!), cursorPx, store);
  }
  dragAutoScrollFrame = requestAnimationFrame(nextTimeMs => dragAutoScrollTick(store, nextTimeMs));
}

function mouseAction_selecting(store: StoreContextModel) {
  updateSelectionMarquee(store);
  dragAutoScroll_maybeStart(store);
}

function updateSelectionMarquee(store: StoreContextModel) {
  const selectionRootVe = MouseActionState.readSelectionRoot()!;
  const viewportPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, selectionRootVe);
  const rect = selectionRectFromStartAndCurrent(store, selectionRootVe, viewportPx);
  // Only the part of the marquee inside the page is drawn: the start may have been scrolled out of view.
  const drawnX = Math.max(rect.x, viewportPx.x);
  const drawnY = Math.max(rect.y, viewportPx.y);
  store.overlay.selectionMarqueePx.set({
    x: drawnX,
    y: drawnY,
    w: Math.max(0, Math.min(rect.x + rect.w, viewportPx.x + viewportPx.w) - drawnX),
    h: Math.max(0, Math.min(rect.y + rect.h, viewportPx.y + viewportPx.h) - drawnY),
  });

  const selected = marqueeSelection(store);
  store.overlay.selectionRootPath.set(MouseActionState.getSelectionRootPath()!);
  store.overlay.selectedVeids.set(selected);

  const signature = selectionSignature(selected);
  if (signature === lastSelectionSignature) {
    cancelPendingSelectionArrange();
    return;
  }
  const remainingThrottleMs = SELECTION_ARRANGE_THROTTLE_MS - (Date.now() - lastSelectionArrangeTimeMs);
  if (remainingThrottleMs <= 0) {
    cancelPendingSelectionArrange();
    arrangeForSelection(store, signature);
  } else if (pendingSelectionArrangeTimeout == null) {
    // There may not be another mouse move to pick up a throttled change: if the mouse stops here, the items most
    // recently covered by the marquee would otherwise stay unhighlighted until it moves again or is released.
    pendingSelectionArrangeTimeout = setTimeout(() => {
      pendingSelectionArrangeTimeout = null;
      if (!MouseActionState.isAction(MouseAction.Selecting)) { return; }
      arrangeForSelection(store, selectionSignature(store.overlay.selectedVeids.get()));
    }, remainingThrottleMs);
  }
}


function mouseAction_resizingDock(deltaPx: Vector, store: StoreContextModel) {
  const startPx = MouseActionState.getStartDockWidthPx()!;
  let newDockWidthPx = Math.round((startPx + deltaPx.x) / NATURAL_BLOCK_SIZE_PX.w) * NATURAL_BLOCK_SIZE_PX.w;
  if (newDockWidthPx > 12 * NATURAL_BLOCK_SIZE_PX.w) { newDockWidthPx = 12 * NATURAL_BLOCK_SIZE_PX.w; }
  if (store.getCurrentDockWidthPx() != newDockWidthPx) {
    store.setDockWidthPx(newDockWidthPx);
    arrangeNow(store, "resize-dock");
  }
}


function mouseAction_resizing(deltaPx: Vector, store: StoreContextModel) {
  let requireArrange = false;

  const activeSignal = MouseActionState.getActiveVisualElementSignal();
  if (!activeSignal) {
    store.anItemIsResizing.set(false);
    return;
  }
  const activeVisualElement = activeSignal.get();
  const activeItem = resolveActiveTreeItemForResize(activeVisualElement);

  const onePxSizeBl = MouseActionState.getOnePxSizeBl()!;
  const widthOnly = !MouseActionState.hitboxTypeIncludes(HitboxFlags.Resize);
  const deltaBl = {
    x: deltaPx.x * onePxSizeBl.x,
    y: widthOnly ? 0 : deltaPx.y * onePxSizeBl.y
  };

  // A table in a composite always fills the composite's width, so a drag can't show a change to its own width, which
  // is the width it returns to when moved out of the composite.
  if (!isTableInComposite(activeVisualElement)) {
    const maxWidthBl = maxInsideCompositeOrDocumentWidthBl(activeVisualElement);
    const startWidthBl = MouseActionState.getStartWidthBl()!;
    const resizeStartWidthBl = maxWidthBl == null ? startWidthBl : Math.min(startWidthBl, maxWidthBl);
    const halfBlockWidth = isLink(activeItem)
      ? !isLink(activeVisualElement.displayItem) && allowHalfBlockWidth(asXSizableItem(activeVisualElement.displayItem))
      : allowHalfBlockWidth(asXSizableItem(activeItem));
    const newWidthBl = snapResizedWidthBl(resizeStartWidthBl + deltaBl.x, halfBlockWidth, maxWidthBl);
    const newWidthGr = newWidthBl * GRID_SIZE;

    if (isLink(activeItem)) {
      if (newWidthGr != asLinkItem(activeItem).spatialWidthGr) {
        asLinkItem(activeItem).spatialWidthGr = newWidthGr;
        requireArrange = true;
      }
    } else {
      if (newWidthGr != asXSizableItem(activeItem).spatialWidthGr) {
        asXSizableItem(activeItem).spatialWidthGr = newWidthGr;
        requireArrange = true;
      }
    }

    for (const groupItem of MouseActionState.getGroupResizeItems() ?? []) {
      const item = itemState.get(groupItem.itemId);
      if (item == null) { continue; }
      const startBl = groupItem.startWidthGr / GRID_SIZE;
      const groupStartWidthBl = groupItem.maxWidthBl == null ? startBl : Math.min(startBl, groupItem.maxWidthBl);
      const groupNewWidthGr = snapResizedWidthBl(groupStartWidthBl + deltaBl.x, groupItem.halfBlockWidth, groupItem.maxWidthBl) * GRID_SIZE;
      const sizable = isLink(item) ? asLinkItem(item) : asXSizableItem(item);
      if (groupNewWidthGr != sizable.spatialWidthGr) {
        sizable.spatialWidthGr = groupNewWidthGr;
        requireArrange = true;
      }
    }
  }

  if (isNote(activeItem) && (asNoteItem(activeItem).flags & NoteFlags.ExplicitHeight)) {
    let newHeightBl = MouseActionState.getStartHeightBl()! + deltaBl.y;
    newHeightBl = Math.round(newHeightBl);

    if (newHeightBl < 1) { newHeightBl = 1.0; }
    const newHeightGr = newHeightBl * GRID_SIZE;

    if (newHeightGr != asNoteItem(activeItem).spatialHeightGr) {
      asNoteItem(activeItem).spatialHeightGr = newHeightGr;
      requireArrange = true;
    }
  }
  else if (isYSizableItem(activeItem) || (isStandInType(activeItem) && (isYSizableItem(activeVisualElement.displayItem) || isNote(activeVisualElement.displayItem)))) {
    let newHeightBl = MouseActionState.getStartHeightBl()! + deltaBl.y;
    newHeightBl = Math.round(newHeightBl);
    const minHeightBl = isTable(activeVisualElement.displayItem) ? tableMinHeightBl(asTableItem(activeVisualElement.displayItem)) : 1.0;
    if (newHeightBl < minHeightBl) { newHeightBl = minHeightBl; }

    const newHeightGr = newHeightBl * GRID_SIZE;
    if (isStandInType(activeItem) && (isYSizableItem(activeVisualElement.displayItem) || isNote(activeVisualElement.displayItem))) {
      if (newHeightGr != (activeItem as StandInItem).spatialHeightGr) {
        (activeItem as StandInItem).spatialHeightGr = newHeightGr;
        requireArrange = true;
      }
    } else {
      if (newHeightGr != asYSizableItem(activeItem).spatialHeightGr) {
        asYSizableItem(activeItem).spatialHeightGr = newHeightGr;
        requireArrange = true;
      }
    }
  }

  if (!requireArrange) { return; }
  const scroll = MouseActionState.getResizeDocumentScroll();
  if (!scroll) {
    arrangeNow(store, "resize-item");
    return;
  }

  // Keeping the scroll fraction would move the table's top as the document grows. Apply the new
  // fraction with the layout, using the original offset even if a shorter document temporarily clamps it.
  batch(() => {
    arrangeNow(store, "resize-item");
    const page = MouseActionState.readVisualElement(scroll.pagePath);
    if (!page?.childAreaBoundsPx || !page.viewportBoundsPx) { return; }
    const maxYPx = page.childAreaBoundsPx.h - page.viewportBoundsPx.h;
    const prop = maxYPx > 0 ? Math.min(1, scroll.startYPx / maxYPx) : 0;
    store.perItem.setPageScrollYProp(pageScrollVeid(store, page), prop);
  });
}


function mouseAction_resizingPopup(deltaPx: Vector, store: StoreContextModel) {
  const activeVeSignal = MouseActionState.getActiveVisualElementSignal();
  if (!activeVeSignal) {
    store.anItemIsResizing.set(false);
    return;
  }
  const activeVe = activeVeSignal.get();

  if (isPage(activeVe.displayItem)) {
    const parentVe = MouseActionState.readVisualElement(activeVe.parentPath)!;
    const parentPage = asPageItem(parentVe.displayItem);
    const popupItem = asPageItem(activeVe.displayItem);

    if (parentPage.arrangeAlgorithm == ArrangeAlgorithm.SpatialStretch) {
      const onePxSizeBl = MouseActionState.getOnePxSizeBl()!;
      const deltaBl = {
        x: deltaPx.x * onePxSizeBl.x * 2.0,
        y: deltaPx.y * onePxSizeBl.y * 2.0
      };
      let newWidthBl = MouseActionState.getStartWidthBl()! + deltaBl.x;
      newWidthBl = Math.round(newWidthBl * 2.0) / 2.0;
      if (newWidthBl < 3.0) { newWidthBl = 3.0; }
      const newWidthGr = newWidthBl * GRID_SIZE;

      if (newWidthGr != popupItem.pendingPopupWidthGr) {
        popupItem.pendingPopupWidthGr = newWidthGr;
        arrangeNow(store, "resize-popup-page-spatial");
      }
    } else {
      const onePxSizeBl = MouseActionState.getOnePxSizeBl()!;
      const deltaNorm = {
        x: deltaPx.x * onePxSizeBl.x * 2.0,
        y: deltaPx.y * onePxSizeBl.y * 2.0
      };
      let newWidthNorm = MouseActionState.getStartWidthBl()! + deltaNorm.x;
      if (newWidthNorm < 0.1) { newWidthNorm = 0.1; }
      if (newWidthNorm > 0.95) { newWidthNorm = 0.95; }

      if (newWidthNorm != popupItem.pendingCellPopupWidthNorm) {
        popupItem.pendingCellPopupWidthNorm = newWidthNorm;
        arrangeNow(store, "resize-popup-page-cell");
      }
    }
    return;
  }

  if (isImage(activeVe.displayItem)) {
    const parentVe = MouseActionState.readVisualElement(activeVe.parentPath)!;
    const parentPage = asPageItem(parentVe.displayItem);
    const popupItem = asImageItem(activeVe.displayItem);

    if (parentPage.arrangeAlgorithm == ArrangeAlgorithm.SpatialStretch) {
      const onePxSizeBl = MouseActionState.getOnePxSizeBl()!;
      const deltaBl = {
        x: deltaPx.x * onePxSizeBl.x * 2.0,
        y: deltaPx.y * onePxSizeBl.y * 2.0
      };
      let newWidthBl = MouseActionState.getStartWidthBl()! + deltaBl.x;
      newWidthBl = Math.round(newWidthBl * 2.0) / 2.0;
      if (newWidthBl < 3.0) { newWidthBl = 3.0; }
      const newWidthGr = newWidthBl * GRID_SIZE;

      if (newWidthGr != popupItem.pendingPopupWidthGr) {
        popupItem.pendingPopupWidthGr = newWidthGr;
        arrangeNow(store, "resize-popup-image-spatial");
      }
    } else {
      const onePxSizeBl = MouseActionState.getOnePxSizeBl()!;
      const deltaNorm = {
        x: deltaPx.x * onePxSizeBl.x * 2.0,
        y: deltaPx.y * onePxSizeBl.y * 2.0
      };
      let newWidthNorm = MouseActionState.getStartWidthBl()! + deltaNorm.x;
      if (newWidthNorm < 0.1) { newWidthNorm = 0.1; }
      if (newWidthNorm > 0.95) { newWidthNorm = 0.95; }

      if (newWidthNorm != popupItem.pendingCellPopupWidthNorm) {
        popupItem.pendingCellPopupWidthNorm = newWidthNorm;
        arrangeNow(store, "resize-popup-image-cell");
      }
    }
    return;
  }

  const popupResizeOnePxSizeBl = MouseActionState.getOnePxSizeBl()!;
  const parentVe = MouseActionState.readVisualElement(activeVe.parentPath)!;
  const parentPage = asPageItem(parentVe.displayItem);
  // Popups are resized about their center, except source-anchored popups that haven't been moved, which keep their
  // top-left fixed (see calcSpatialPopupGeometry).
  const keepsTopLeftFixed = shouldArrangeSourceAnchoredPopup(store) && store.history.currentPopupSpec()?.pendingPositionGr == null;
  const deltaMultiplier = parentPage.arrangeAlgorithm == ArrangeAlgorithm.Calendar || keepsTopLeftFixed ? 1.0 : 2.0;
  const deltaBl = {
    x: deltaPx.x * popupResizeOnePxSizeBl.x * deltaMultiplier,
    y: deltaPx.y * popupResizeOnePxSizeBl.y * deltaMultiplier
  };

  let newWidthBl = MouseActionState.getStartWidthBl()! + deltaBl.x;
  newWidthBl = Math.round(newWidthBl * 2.0) / 2.0;
  if (newWidthBl < 3.0) { newWidthBl = 3.0; }
  const newWidthGr = newWidthBl * GRID_SIZE;

  const activeVeid = VeFns.veidFromItems(activeVe.displayItem, activeVe.actualLinkItemMaybe);
  const popupDisplayItem = itemState.get(activeVeid.itemId)!;

  let requireArrange = false;

  if (isXSizableItem(popupDisplayItem)) {
    if (activeVeid.linkIdMaybe) {
      (itemState.get(activeVeid.linkIdMaybe)! as StandInItem).spatialWidthGr = newWidthGr;
    } else {
      asXSizableItem(popupDisplayItem).spatialWidthGr = newWidthGr;
    }
    requireArrange = true;
  }

  if (isNote(popupDisplayItem) &&
    (asNoteItem(popupDisplayItem).flags & NoteFlags.ExplicitHeight) &&
    MouseActionState.getStartHeightBl() != null) {
    let newHeightBl = MouseActionState.getStartHeightBl()! + deltaBl.y;
    newHeightBl = Math.round(newHeightBl * 2.0) / 2.0;
    if (newHeightBl < 1) { newHeightBl = 1.0; }
    const newHeightGr = newHeightBl * GRID_SIZE;
    if (activeVeid.linkIdMaybe) {
      (itemState.get(activeVeid.linkIdMaybe)! as StandInItem).spatialHeightGr = newHeightGr;
    } else {
      asNoteItem(popupDisplayItem).spatialHeightGr = newHeightGr;
    }
    requireArrange = true;
  } else if (isYSizableItem(popupDisplayItem)) {
    let newHeightBl = MouseActionState.getStartHeightBl()! + deltaBl.y;

    if (isTable(popupDisplayItem)) {
      newHeightBl = Math.round(newHeightBl);
    } else {
      newHeightBl = Math.round(newHeightBl * 2.0) / 2.0;
    }

    const minHeightBl = isTable(popupDisplayItem) ? tableMinHeightBl(asTableItem(popupDisplayItem)) : 3.0;
    if (newHeightBl < minHeightBl) { newHeightBl = minHeightBl; }
    const newHeightGr = newHeightBl * GRID_SIZE;
    if (activeVeid.linkIdMaybe) {
      (itemState.get(activeVeid.linkIdMaybe)! as StandInItem).spatialHeightGr = newHeightGr;
    } else {
      asYSizableItem(popupDisplayItem).spatialHeightGr = newHeightGr;
    }
    requireArrange = true;
  }

  if (requireArrange) {
    arrangeNow(store, "resize-popup-item");
  }
}


function mouseAction_resizingListPageColumn(deltaPx: Vector, store: StoreContextModel) {
  const listPageSignal = MouseActionState.getActiveVisualElementSignal();
  if (!listPageSignal) {
    store.anItemIsResizing.set(false);
    return;
  }
  const activeVisualElement = listPageSignal.get();

  const listPageColumnOnePxSizeBl = MouseActionState.getOnePxSizeBl()!;
  const deltaBl = {
    x: deltaPx.x * listPageColumnOnePxSizeBl.x,
    y: deltaPx.y * listPageColumnOnePxSizeBl.y
  };

  let newWidthBl = Math.round(MouseActionState.getStartWidthBl()! + deltaBl.x);
  if (newWidthBl < 1) { newWidthBl = 1.0; }
  const newWidthGr = newWidthBl * GRID_SIZE;

  asPageItem(activeVisualElement.displayItem).listWidthGr = newWidthGr;
  arrangeNow(store, "resize-list-page-column");
}

function mouseAction_resizingCalendarMonth(store: StoreContextModel) {
  document.body.style.cursor = "ew-resize";
  const calendarPageSignal = MouseActionState.getActiveVisualElementSignal();
  if (!calendarPageSignal) {
    return;
  }
  const activeVisualElement = calendarPageSignal.get();
  if (!activeVisualElement.childAreaBoundsPx || !activeVisualElement.viewportBoundsPx) {
    return;
  }

  const dividerMonth = MouseActionState.getHitMeta()?.calendarDividerMonth;
  if (!dividerMonth) {
    return;
  }

  const veid = VeFns.veidFromVe(activeVisualElement);
  const scrollXPx = store.perItem.getPageScrollXProp(veid) *
    (activeVisualElement.childAreaBoundsPx.w - activeVisualElement.viewportBoundsPx.w);
  const pointerX = CursorEventState.getLatestDesktopPx(store).x -
    activeVisualElement.viewportBoundsPx.x +
    scrollXPx;

  const baselineResize = MouseActionState.getStartCalendarMonthResize();
  const baselineDimensions = calculateCalendarDimensions(activeVisualElement.childAreaBoundsPx, baselineResize);
  const baselineDividerX = getCalendarDividerCenterPx(baselineDimensions, dividerMonth);
  const resizedMonth = baselineResize != null
    ? baselineResize.month
    : (pointerX >= baselineDividerX ? dividerMonth : dividerMonth + 1);
  const widthPx = solveCalendarMonthWidthForDividerOffset(
    activeVisualElement.childAreaBoundsPx,
    dividerMonth,
    resizedMonth,
    pointerX,
  );

  const defaultWidth = calculateCalendarDimensions(activeVisualElement.childAreaBoundsPx).columnWidth;
  const nextResize = Math.abs(widthPx - defaultWidth) < 0.5
    ? null
    : { month: resizedMonth, widthPx };
  const vePath = VeFns.veToPath(activeVisualElement);
  const currentResize = store.perVe.getCalendarMonthResize(vePath);

  const changed =
    (currentResize == null) !== (nextResize == null) ||
    (currentResize != null && nextResize != null && (
      currentResize.month != nextResize.month ||
      Math.abs(currentResize.widthPx - nextResize.widthPx) >= 0.5
    ));
  if (!changed) {
    return;
  }

  store.perVe.setCalendarMonthResize(vePath, nextResize);
  arrangeNow(store, "resize-calendar-page-month");
}

const CALENDAR_RANGE_EDGE_NAVIGATION_ZONE_PX = 18;
const CALENDAR_RANGE_EDGE_NAVIGATION_DELAY_MS = 650;

function navigateCalendarRangeWindowAtEdgeMaybe(
  desktopPosPx: Vector,
  calendarPageVe: VisualElement,
  store: StoreContextModel,
): boolean {
  const resizeState = MouseActionState.getCalendarRangeResize();
  if (resizeState == null || calendarPageVe.calendarMiniDayLayouts.length > 0 ||
    calendarPageVe.viewportBoundsPx == null || calendarPageVe.childAreaBoundsPx == null) {
    return false;
  }

  const viewportBoundsOnDesktop = calendarPageVe.flags & VisualElementFlags.Fixed
    ? calendarPageVe.viewportBoundsPx
    : VeFns.veViewportBoundsRelativeToDesktopPx(store, calendarPageVe);
  const direction: -1 | 0 | 1 = desktopPosPx.x <= viewportBoundsOnDesktop.x + CALENDAR_RANGE_EDGE_NAVIGATION_ZONE_PX
    ? -1
    : desktopPosPx.x >= viewportBoundsOnDesktop.x + viewportBoundsOnDesktop.w - CALENDAR_RANGE_EDGE_NAVIGATION_ZONE_PX
      ? 1
      : 0;
  const now = window.performance.now();
  if (direction == 0) {
    resizeState.edgeDirection = 0;
    resizeState.edgeEnteredAtMs = 0;
    return false;
  }
  if (resizeState.edgeDirection != direction) {
    resizeState.edgeDirection = direction;
    resizeState.edgeEnteredAtMs = now;
    return false;
  }
  if (now - resizeState.edgeEnteredAtMs < CALENDAR_RANGE_EDGE_NAVIGATION_DELAY_MS) {
    return false;
  }

  const pagePath = VeFns.veToPath(calendarPageVe);
  const calendarWindow = calculateCalendarWindowForPage(
    store,
    pagePath,
    calendarPageVe.childAreaBoundsPx.w,
    calendarPageVe.displayItem as any,
  );
  store.perVe.setCalendarMonthIndex(pagePath, calendarWindow.startMonthIndex + direction);
  resizeState.edgeEnteredAtMs = now;
  arrangeNow(store, "resize-calendar-range-window-navigation");
  return true;
}

function mouseAction_resizingCalendarRange(desktopPosPx: Vector, store: StoreContextModel): void {
  document.body.style.cursor = "ns-resize";
  const resizeState = MouseActionState.getCalendarRangeResize();
  const calendarPageSignal = MouseActionState.getActiveVisualElementSignal();
  if (resizeState == null || calendarPageSignal == null) {
    store.anItemIsResizing.set(false);
    return;
  }

  let calendarPageVe = calendarPageSignal.get();
  if (!isPage(calendarPageVe.displayItem) ||
    asPageItem(calendarPageVe.displayItem).arrangeAlgorithm != ArrangeAlgorithm.Calendar) {
    return;
  }
  if (navigateCalendarRangeWindowAtEdgeMaybe(desktopPosPx, calendarPageVe, store)) {
    const updatedPageSignal = MouseActionState.getActiveVisualElementSignal();
    if (updatedPageSignal == null) { return; }
    calendarPageVe = updatedPageSignal.get();
  }

  const item = itemState.get(resizeState.itemId);
  if (item == null || !itemCanEdit(item)) { return; }
  const targetPosition = calculateCalendarPosition(desktopPosPx, calendarPageVe, store);
  let targetYear = targetPosition.year ?? null;
  if (targetYear == null) {
    const calendarWindow = calculateCalendarWindowForPage(
      store,
      VeFns.veToPath(calendarPageVe),
      calendarPageVe.childAreaBoundsPx!.w,
      calendarPageVe.displayItem as any,
    );
    targetYear = calendarWindow.months.find(month => month.month == targetPosition.month)?.year ?? calendarWindow.year;
  }
  const nextEndDateTime = calculateCalendarRangeOwnerEndDateTime(item.dateTime, resizeState.rangeStartDateTime, {
    year: targetYear,
    month: targetPosition.month,
    day: targetPosition.day,
  });
  if (item.endDateTime == nextEndDateTime) { return; }

  item.endDateTime = nextEndDateTime;
  arrangeNow(store, "resize-calendar-range-preview");
}


function mouseAction_resizingDockItem(deltaPx: Vector, store: StoreContextModel) {
  const dockItemSignal = MouseActionState.getActiveVisualElementSignal();
  if (!dockItemSignal) {
    store.anItemIsResizing.set(false);
    return;
  }
  const activeVisualElement = dockItemSignal.get();
  const activePage = asPageItem(activeVisualElement.displayItem);
  let newHeightPx = MouseActionState.getStartViewportBoundsPx()!.h + deltaPx.y;
  if (newHeightPx < 5) { newHeightPx = 5; }
  let newAspect = activeVisualElement.viewportBoundsPx!.w / newHeightPx;
  if (newAspect < 0.125) { newAspect = 0.125; }
  if (newAspect > 8.0) { newAspect = 8.0; }
  activePage.naturalAspect = newAspect;
  arrangeNow(store, "resize-dock-item");
}

function mouseAction_resizingColumn(deltaPx: Vector, store: StoreContextModel) {
  const columnSignal = MouseActionState.getActiveVisualElementSignal();
  if (!columnSignal) {
    store.anItemIsResizing.set(false);
    return;
  }
  const activeVisualElement = columnSignal.get();
  const activeItem = asPositionalItem(VeFns.treeItem(activeVisualElement));

  if (activeVisualElement.tableBodyViewportBoundsPx != null && activeVisualElement.tableRowBlockSizePx != null) {
    const colNum = MouseActionState.getHitMeta()!.colNum!;
    const page = asPageItem(activeVisualElement.displayItem);
    const nextWidthBl = Math.max(1, Math.round((MouseActionState.getStartWidthBl()! + deltaPx.x / activeVisualElement.tableRowBlockSizePx.w) * 2) / 2);
    const nextWidthGr = nextWidthBl * GRID_SIZE;
    if (page.tableColumns[colNum].widthGr != nextWidthGr) {
      page.tableColumns[colNum].widthGr = nextWidthGr;
      arrangeNow(store, "resize-table-page-column");
    }
    return;
  }

  const columnOnePxSizeBl = MouseActionState.getOnePxSizeBl()!;
  const deltaBl = {
    x: deltaPx.x * columnOnePxSizeBl.x,
    y: deltaPx.y * columnOnePxSizeBl.y
  };

  let newWidthBl = MouseActionState.get()!.startWidthBl! + deltaBl.x;
  newWidthBl = allowHalfBlockWidth(asXSizableItem(activeVisualElement.displayItem)) ? Math.round(newWidthBl * 2.0) / 2.0 : Math.round(newWidthBl);
  if (newWidthBl < 1) { newWidthBl = 1.0; }
  const newWidthGr = newWidthBl * GRID_SIZE;
  const colNum = MouseActionState.getHitMeta()!.colNum!;

  if (activeVisualElement.linkItemMaybe != null) {
    if (newWidthGr != asTableItem(activeVisualElement.displayItem).tableColumns[colNum].widthGr) {
      asTableItem(activeVisualElement.displayItem).tableColumns[colNum].widthGr = newWidthGr;
      arrangeNow(store, "resize-table-column-linked");
    }
  } else {
    if (newWidthGr != asTableItem(activeItem).tableColumns[colNum].widthGr) {
      asTableItem(activeItem).tableColumns[colNum].widthGr = newWidthGr;
      arrangeNow(store, "resize-table-column");
    }
  }
}


function mouseAction_movingPopup(deltaPx: Vector, store: StoreContextModel) {
  const popupVe = MouseActionState.getActiveVisualElementSignal()!.get();
  const popupItem = popupVe.displayItem;
  const parentVe = MouseActionState.readVisualElement(popupVe.parentPath)!;
  const parentPage = asPageItem(parentVe.displayItem);

  // Check if this is an attachment popup
  const currentPopupSpec = store.history.currentPopupSpec();
  const isFromAttachment = currentPopupSpec?.isFromAttachment ?? false;
  const isSourceTopLeftAnchored = currentPopupSpec?.sourceTopLeftGr != null && !isPage(popupItem) && !isImage(popupItem);

  if (popupUsesParentBlockCoordinates(store, parentPage)) {
    const onePxSizeBl = MouseActionState.getOnePxSizeBl()!;
    const startPosBl = MouseActionState.getStartPosBl()!;
    // Only spatial pages have a block grid to snap to.
    const quantizeBl = (vBl: number) => PageFns.pageHasNonSpatialPopupContainer(parentPage) ? vBl : Math.round(vBl * 2.0) / 2.0;
    const deltaBl = {
      x: quantizeBl(deltaPx.x * onePxSizeBl.x),
      y: quantizeBl(deltaPx.y * onePxSizeBl.y)
    };
    const newPositionGr = {
      x: (startPosBl.x + deltaBl.x) * GRID_SIZE,
      y: (startPosBl.y + deltaBl.y) * GRID_SIZE
    };

    if (isFromAttachment || isSourceTopLeftAnchored) {
      // For source-anchored popups, update the PopupSpec's pendingPositionGr
      if (currentPopupSpec!.pendingPositionGr == null ||
        compareVector(newPositionGr, currentPopupSpec!.pendingPositionGr!) != 0) {
        currentPopupSpec!.pendingPositionGr = newPositionGr;
        arrangeNow(store, isFromAttachment ? "move-popup-attachment-spatial" : "move-popup-source-anchored-spatial");
      }
    } else if (isPage(popupItem)) {
      const pageItem = asPageItem(popupItem);
      if (pageItem.pendingPopupPositionGr == null ||
        compareVector(newPositionGr, pageItem.pendingPopupPositionGr!) != 0) {
        pageItem.pendingPopupPositionGr = newPositionGr;
        arrangeNow(store, "move-popup-page-spatial");
      }
    } else if (isImage(popupItem)) {
      const imageItem = asImageItem(popupItem);
      if (imageItem.pendingPopupPositionGr == null ||
        compareVector(newPositionGr, imageItem.pendingPopupPositionGr!) != 0) {
        imageItem.pendingPopupPositionGr = newPositionGr;
        arrangeNow(store, "move-popup-image-spatial");
      }
    }
  } else {
    const onePxSizeBl = MouseActionState.getOnePxSizeBl()!;
    const startPosBl = MouseActionState.getStartPosBl()!;
    const deltaNorm = {
      x: deltaPx.x * onePxSizeBl.x,
      y: deltaPx.y * onePxSizeBl.y
    };
    const newPositionNorm = {
      x: startPosBl.x + deltaNorm.x,
      y: startPosBl.y + deltaNorm.y
    };

    if (isPage(popupItem)) {
      const pageItem = asPageItem(popupItem);
      if (pageItem.pendingCellPopupPositionNorm == null ||
        compareVector(newPositionNorm, pageItem.pendingCellPopupPositionNorm!) != 0) {
        pageItem.pendingCellPopupPositionNorm = newPositionNorm;
        arrangeNow(store, "move-popup-page-cell");
      }
    } else if (isImage(popupItem)) {
      const imageItem = asImageItem(popupItem);
      if (imageItem.pendingCellPopupPositionNorm == null ||
        compareVector(newPositionNorm, imageItem.pendingCellPopupPositionNorm!) != 0) {
        imageItem.pendingCellPopupPositionNorm = newPositionNorm;
        arrangeNow(store, "move-popup-image-cell");
      }
    }
  }
}


export function mouseMove_handleNoButtonDown(store: StoreContextModel, hasUser: boolean) {
  if (!MouseActionState.empty()) {
    const copyDrag = copyDragIsUnderway();
    clearMouseOverState(store);
    setCopyMoveCursorOverride(copyDrag);
    return;
  }

  let isInsideToolbarPopup = false;
  if (store.overlay.toolbarPopupInfoMaybe.get() != null) {
    if (isInside(CursorEventState.getLatestClientPx(), toolbarPopupBoxBoundsPx(store))) {
      isInsideToolbarPopup = true;
    }
  }
  // The chat panel floats over the page like a toolbar popup: the items under it get no hover effects or cursor.
  if (chatPanelContainsClientPoint(CursorEventState.getLatestClientPx())) {
    isInsideToolbarPopup = true;
  }

  const userSettingsInfo = store.overlay.editUserSettingsInfo.get();
  const cmi = store.overlay.contextMenuInfo.get();
  const hasModal = cmi != null || userSettingsInfo != null;

  const ev = CursorEventState.get();
  const hitInfo = HitInfoFns.hit(store, desktopPxFromMouseEvent(ev, store), [], true, true, ev.shiftDown);
  const readOnlyDocumentMoveOutVe = CursorEventState.getLatestDesktopPx(store).y >= 0
    ? readOnlyDocumentHandleVeMaybe(HitInfoFns.getHitVe(hitInfo), hitInfo.hitboxType, ev.shiftDown)
    : null;
  const readOnlyDocumentMoveOutPath = readOnlyDocumentMoveOutVe != null
    ? VeFns.veToPath(readOnlyDocumentMoveOutVe)
    : null;
  const copyOnlyMoveHover = isCopyOnlyMoveHover(store, hitInfo);
  const copyOnlyMoveOutHover = isCopyOnlyMoveOutHover(hitInfo);
  // Over a read-only document's drag handle, a drag copies without Shift (dragModifiers in mouse_move_move.ts).
  setCopyMoveCursorOverride((copyOnlyMoveHover || readOnlyDocumentMoveOutVe != null) &&
    hasUser && !hasModal && !isInsideToolbarPopup);
  // Keep the chevrons visible over both the editable row heading and read-only field headings.
  const overTableHeader = hitInfo.overElementMeta?.colNum != null &&
    !!(hitInfo.hitboxType & (HitboxFlags.TableColumnContextMenu | HitboxFlags.TableFieldHeading | HitboxFlags.ContentEditable)) &&
    hitInfoCanEditTableColumns(hitInfo) && !hasModal && !isInsideToolbarPopup;
  const tableHeader = overTableHeader
    ? {
      path: VeFns.veToPath(HitInfoFns.getHitVe(hitInfo)),
      menuColNum: (hitInfo.hitboxType & HitboxFlags.TableColumnContextMenu) ? hitInfo.overElementMeta!.colNum! : null,
    }
    : null;
  const currentTableHeader = store.mouseOverTableHeader.get();
  if (currentTableHeader?.path != tableHeader?.path || currentTableHeader?.menuColNum != tableHeader?.menuColNum) {
    store.mouseOverTableHeader.set(tableHeader);
  }

  const overElementVes = HitInfoFns.getHitVes(hitInfo);
  const suppressGenericMouseOver =
    isCatalogChildPageVe(overElementVes.get()) &&
    !!hitInfo.overElementMeta?.focusOnly &&
    !!hitInfo.overElementMeta?.allowOutsideBounds;
  const overCompositeMoveOutVes =
    (hitInfo.hitboxType & HitboxFlags.Move) &&
      hitInfo.overElementMeta?.compositeMoveOut &&
      ev.shiftDown
      ? overElementVes
      : null;
  const overElementVe = overElementVes.get();
  const overElementPath = VeFns.veToPath(overElementVe);
  RatingFns.sortClickedRatingIfMouseLeft(store, overElementPath);
  const overCompositeMoveOutPath = overCompositeMoveOutVes
    ? VeFns.veToPath(overCompositeMoveOutVes.get())
    : null;
  const catalogRowHover = currentCatalogRowHover(store, CursorEventState.getLatestDesktopPx(store), hitInfo);
  const searchGridCellHover = currentSearchGridCellHover(store, CursorEventState.getLatestDesktopPx(store), hitInfo);

  if (lastMouseOverCatalogPagePath != catalogRowHover.pagePath || (catalogRowHover.pagePath && store.perVe.getMoveOverRowNumber(catalogRowHover.pagePath) != catalogRowHover.rowNumber) || hasModal || isInsideToolbarPopup) {
    if (lastMouseOverCatalogPagePath) {
      store.perVe.setMoveOverRowNumber(lastMouseOverCatalogPagePath, -1);
      lastMouseOverCatalogPagePath = null;
    }
  }

  if (catalogRowHover.pagePath && catalogRowHover.rowNumber > -1 && !hasModal && !isInsideToolbarPopup) {
    store.perVe.getMoveOverRowNumber(catalogRowHover.pagePath);
    store.perVe.setMoveOverRowNumber(catalogRowHover.pagePath, catalogRowHover.rowNumber);
    lastMouseOverCatalogPagePath = catalogRowHover.pagePath;
  }

  if (lastMouseOverSearchGridPagePath != searchGridCellHover.pagePath || (searchGridCellHover.pagePath && store.perVe.getMoveOverIndex(searchGridCellHover.pagePath) != searchGridCellHover.resultIndex) || hasModal || isInsideToolbarPopup) {
    if (lastMouseOverSearchGridPagePath) {
      store.perVe.setMoveOverIndex(lastMouseOverSearchGridPagePath, -1);
      lastMouseOverSearchGridPagePath = null;
    }
  }

  if (searchGridCellHover.pagePath && searchGridCellHover.resultIndex > -1 && !hasModal && !isInsideToolbarPopup && !store.anItemIsMoving.get()) {
    store.perVe.getMoveOverIndex(searchGridCellHover.pagePath);
    store.perVe.setMoveOverIndex(searchGridCellHover.pagePath, searchGridCellHover.resultIndex);
    lastMouseOverSearchGridPagePath = searchGridCellHover.pagePath;
  }

  // Beside an item whose side clicks are inert, only its move handle is shown, not the hover highlight. The same goes
  // for a table in a document while over its rows and cells, which are hit rather than the table.
  const overInertDocumentRowSide = readOnlyDocumentMoveOutPath == null && !!hitInfo.overElementMeta?.inert;
  const documentRowSidePath = hasModal || isInsideToolbarPopup
    ? null
    : overInertDocumentRowSide
      ? overElementPath
      : documentTablePathAboveMaybe(overElementVe);
  if (documentRowSidePath != lastMouseOverDocumentRowSidePath) {
    if (lastMouseOverDocumentRowSidePath != null) {
      store.perVe.setMouseIsOverDocumentRowSide(lastMouseOverDocumentRowSidePath, false);
      lastMouseOverDocumentRowSidePath = null;
    }
    if (documentRowSidePath != null) {
      store.perVe.setMouseIsOverDocumentRowSide(documentRowSidePath, true);
      lastMouseOverDocumentRowSidePath = documentRowSidePath;
    }
  }

  const effectiveMouseOverPath = readOnlyDocumentMoveOutPath ?? overElementPath;
  if (effectiveMouseOverPath != lastMouseOverPath || suppressGenericMouseOver || overInertDocumentRowSide || hasModal || isInsideToolbarPopup) {
    if (lastMouseOverPath != null) {
      store.perVe.setMouseIsOver(lastMouseOverPath, false);
      lastMouseOverPath = null;
    }
  }

  const isOverOpenPopup = !!(hitInfo.hitboxType & HitboxFlags.OpenPopup) && !(hitInfo.hitboxType & HitboxFlags.TriangleLinkSettings);
  if (overElementPath != lastMouseOverOpenPopupPath || !isOverOpenPopup || hasModal || isInsideToolbarPopup) {
    if (lastMouseOverOpenPopupPath != null) {
      store.perVe.setMouseIsOverOpenPopup(lastMouseOverOpenPopupPath, false);
      lastMouseOverOpenPopupPath = null;
    }
  }

  if (readOnlyDocumentMoveOutPath != null &&
    readOnlyDocumentMoveOutVe != null &&
    !hasModal && !isInsideToolbarPopup) {
    if (!store.perVe.getMouseIsOver(readOnlyDocumentMoveOutPath)) {
      store.perVe.setMouseIsOver(readOnlyDocumentMoveOutPath, true);
    }
    lastMouseOverPath = readOnlyDocumentMoveOutPath;
  } else if (!(overElementVe.flags & VisualElementFlags.TopLevelRoot) &&
    !(overElementVe.flags & VisualElementFlags.Popup) &&
    !suppressGenericMouseOver &&
    !overInertDocumentRowSide &&
    !hasModal && !isInsideToolbarPopup) {
    if (!store.perVe.getMouseIsOver(overElementPath)) {
      store.perVe.setMouseIsOver(overElementPath, true);
    }
    lastMouseOverPath = overElementPath;
  }

  if (!(overElementVe.flags & VisualElementFlags.TopLevelRoot) &&
    !(overElementVe.flags & VisualElementFlags.Popup) &&
    !hasModal && !isInsideToolbarPopup) {
    if (isOverOpenPopup) {
      if (!store.perVe.getMouseIsOverOpenPopup(overElementPath)) {
        store.perVe.setMouseIsOverOpenPopup(overElementPath, true);
      }
      lastMouseOverOpenPopupPath = overElementPath;
    } else {
      if (store.perVe.getMouseIsOverOpenPopup(overElementPath)) {
        store.perVe.setMouseIsOverOpenPopup(overElementPath, false);
      }
    }
  }

  if (overCompositeMoveOutPath != lastMouseOverCompositeMoveOutPath || hasModal || isInsideToolbarPopup) {
    if (lastMouseOverCompositeMoveOutPath != null) {
      store.perVe.setMouseIsOverCompositeMoveOut(lastMouseOverCompositeMoveOutPath, false);
      lastMouseOverCompositeMoveOutPath = null;
    }
  }

  if (overCompositeMoveOutVes != null && overCompositeMoveOutPath != null &&
    !(overCompositeMoveOutVes.get().flags & VisualElementFlags.TopLevelRoot) &&
    !(overCompositeMoveOutVes.get().flags & VisualElementFlags.Popup) &&
    !hasModal && !isInsideToolbarPopup) {
    if (!store.perVe.getMouseIsOverCompositeMoveOut(overCompositeMoveOutPath)) {
      store.perVe.setMouseIsOverCompositeMoveOut(overCompositeMoveOutPath, true);
    }
    lastMouseOverCompositeMoveOutPath = overCompositeMoveOutPath;
  }

  if (hasUser && !isInsideToolbarPopup && !hasModal) {
    const calendarRangeItemId = hitInfo.overElementMeta?.calendarRangeItemId ?? null;
    const calendarRangeItem = calendarRangeItemId == null ? null : itemState.get(calendarRangeItemId);
    if ((hitInfo.hitboxType & HitboxFlags.CalendarRangeResize) &&
      calendarRangeItem != null && itemCanEdit(calendarRangeItem)) {
      document.body.style.cursor = "ns-resize";
    } else if ((hitInfo.hitboxType & HitboxFlags.Resize) && hitInfoCanResize(hitInfo)) {
      document.body.style.cursor = "nwse-resize";
    } else if ((hitInfo.hitboxType & (HitboxFlags.WidthResize | HitboxFlags.HorizontalResize)) && hitInfoCanResize(hitInfo)) {
      document.body.style.cursor = "ew-resize";
    } else if ((hitInfo.hitboxType & HitboxFlags.VerticalResize) && hitInfoCanResize(hitInfo)) {
      document.body.style.cursor = "ns-resize";
    } else if (readOnlyDocumentMoveOutVe != null && !ev.shiftDown) {
      document.body.style.cursor = "default";
    } else if (readOnlyDocumentNoteBodyClick(HitInfoFns.getHitVe(hitInfo), hitInfo)) {
      // Also over the margins and gaps beside the text, where a press starts a text selection as on the text itself.
      document.body.style.cursor = "text";
    } else if (copyOnlyMoveHover || searchGridCellHover.resultIndex >= 0) {
      document.body.style.cursor = "pointer";
    } else if ((hitInfo.hitboxType & HitboxFlags.ShowPointer) && !copyOnlyMoveOutHover) {
      document.body.style.cursor = "pointer";
    } else if ((hitInfo.hitboxType & HitboxFlags.AnchorChild) || (hitInfo.hitboxType & HitboxFlags.AnchorDefault)) {
      document.body.style.cursor = "pointer";
    } else if (hitInfo.hitboxType & HitboxFlags.TriangleLinkSettings) {
      document.body.style.cursor = "pointer";
    } else if (hitInfo.overElementMeta?.popupTitleEdit) {
      document.body.style.cursor = "text";
    } else if ((hitInfo.hitboxType & HitboxFlags.Move && isPage(HitInfoFns.getHitVe(hitInfo).displayItem)) &&
      ((HitInfoFns.getHitVe(hitInfo).flags & VisualElementFlags.Popup) ||
        (pageUsesEmbeddedInteractiveMode(asPageItem(HitInfoFns.getHitVe(hitInfo).displayItem)) &&
          !(hitInfo.hitboxType & HitboxFlags.ContentEditable) &&
          !(HitInfoFns.getHitVe(hitInfo).flags & VisualElementFlags.InsideTable) &&
          !(HitInfoFns.getHitVe(hitInfo).flags & VisualElementFlags.LineItem)))) {
      document.body.style.cursor = "move";
    } else if (hitInfo.hitboxType & HitboxFlags.ShiftLeft) {
      document.body.style.cursor = "zoom-in";
    } else if ((overElementVe.flags & VisualElementFlags.Attachment) && overElementVe.col == null) {
      // Field cells have a column number. Inline tiles use the ordinary attachment cursor.
      document.body.style.cursor = "pointer";
    } else if (hitInfo.hitboxType & HitboxFlags.Expand) {
      document.body.style.cursor = "pointer";
    } else if ((hitInfo.hitboxType & HitboxFlags.TableColumnContextMenu) && hitInfoCanEditTableColumns(hitInfo)) {
      document.body.style.cursor = "pointer";
    } else if ((hitInfo.hitboxType & HitboxFlags.TableFieldHeading) && canDragFieldHeading(overElementVe)) {
      document.body.style.cursor = "grab";
    } else if (hitInfo.hitboxType & HitboxFlags.Move &&
      isComposite(HitInfoFns.getOverContainerVe(hitInfo).displayItem)) {
      document.body.style.cursor = "default";
    } else {
      document.body.style.cursor = "default";
    }
  } else if (hasModal) {
    document.body.style.cursor = "default";
  } else if (!hasUser) {
    // Shared chats can be opened without signing in.
    const overChat = !isInsideToolbarPopup && isQueryItem(overElementVe.displayItem) &&
      (hitInfo.hitboxType & HitboxFlags.ShowPointer);
    document.body.style.cursor = overChat ? "pointer" : "";
  }
}

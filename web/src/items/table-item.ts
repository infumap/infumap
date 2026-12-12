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

import { ATTACH_AREA_SIZE_PX, CONTAINER_IN_COMPOSITE_PADDING_PX, COMPOSITE_MOVE_OUT_AREA_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_SIZE_PX, GRID_SIZE, ITEM_BORDER_WIDTH_PX, LIST_PAGE_TOP_PADDING_PX, PADDING_PROP, RESIZE_BOX_SIZE_PX, TABLE_COL_HEADER_HEIGHT_BL, TABLE_TITLE_HEADER_HEIGHT_BL, LINE_HEIGHT_PX, GENERATED_TABLE_MAX_HEIGHT_BL } from "../constants";
import { HitboxFlags, HitboxFns, HitboxMeta } from "../layout/hitbox";
import { compositeMoveOutHitboxBoundsPx } from "../layout/composite-move-out";
import { BoundingBox, cloneBoundingBox, zeroBoundingBoxTopLeft, Dimensions, Vector, isInside } from "../util/geometry";
import { currentUnixTimeSeconds, panic } from "../util/lang";
import { EMPTY_UID, isUid, newUid, Uid } from "../util/uid";
import {
  AttachmentsItem,
  AttachmentsMixin,
  asAttachmentsItem,
  calcGeometryOfAttachmentItemImpl,
  calcSpatialAttachmentHitboxBoundsPx,
  calcSpatialAttachmentStripWidthPx,
  isAttachmentsItem
} from "./base/attachments-item";
import { itemCanEdit, itemCanEditChildren, normalizeItemCapabilities } from "./base/capabilities-item";
import { ContainerItem } from "./base/container-item";
import { itemCanAcceptManualChildren } from "./base/flags-item";
import { Item, ItemTypeMixin, ItemType } from "./base/item";
import { TitledItem } from "./base/titled-item";
import { XSizableItem, XSizableMixin } from "./base/x-sizeable-item";
import { YSizableItem, YSizableMixin } from "./base/y-sizeable-item";
import { ItemGeometry } from "../layout/item-geometry";
import { PositionalMixin } from "./base/positional-item";
import { FlagsMixin, TableFlags } from "./base/flags-item";
import { VeFns, VisualElement, VisualElementFlags, VisualElementPath, isTableView } from "../layout/visual-element";
import { StoreContextModel } from "../store/StoreProvider";
import { calcBoundsInCell, calcBoundsInCellFromSizeBl, handleListPageLineItemClickMaybe, isInsideDocumentPageClickContext, isInsidePopupHierarchy, isInsideReadOnlyDocumentPage } from "./base/item-common-fns";
import { itemState } from "../store/ItemState";
import { PlaceholderFns } from "./placeholder-item";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { server } from "../server";
import { ItemFns } from "./base/item-polymorphism";
import { VesCache } from "../layout/ves-cache";
import { arrangeNow, requestArrange } from "../layout/arrange";
import { closestCaretPositionToClientPx, setCaretPosition } from "../util/caret";
import { CursorEventState } from "../input/state";
import { asCompositeItem, isComposite } from "./composite-item";
import { TableColumn, TabularItem, TabularMixin, asTabularItem, tabularRow, bindingFingerprint } from "./base/tabular-item";
import { initiateLoadItemMaybe, markChildrenLoadAsInitiatedOrComplete } from "../layout/load";
import { TabularContainerItem, TabularInsertionTarget, TabularVisibleRowInfo, tabularColumnAtBl, tabularColumnHitboxes, tabularColumnLayouts, tabularColumnWidthBl, tabularInsertionContainerRowsSpanBl, tabularInsertionLineOffsetBl, tabularInsertionTarget, tabularRowBoundaryNearestOffsetBl, tabularRowIndexAtOffsetBl, tabularRowSpanBl, tabularRowsHeightBl, tabularRowsHeightBlForItems, tabularVisibleRows } from "../layout/tabular";
import { asPageItem, isPage } from "./page-item";
import { SavedPageSettings } from "./base/conversion-settings";
import { asLinkItem, isLink, LinkFns } from "./link-item";


export interface TableItem extends TableMeasurable, TabularItem, XSizableItem, YSizableItem, ContainerItem, AttachmentsItem, TitledItem {
  savedPageSettings: SavedPageSettings | null;
}

export interface TableMeasurable extends ItemTypeMixin, PositionalMixin, XSizableMixin, YSizableMixin, FlagsMixin, TabularMixin, AttachmentsMixin {
}

export type TableVisibleRowInfo = TabularVisibleRowInfo;
export type TableInsertionTarget = TabularInsertionTarget;

/**
 * How a table shows where a row moved over it would be inserted. Where the container it would go in is sorted, a
 * position in it has no meaning, so that container is shaded instead of drawing a line: the whole table, or the rows of
 * an expanded container (its own row and those of its children).
 */
export type TableMoveOverIndicator =
  | { kind: "line" }
  | { kind: "shade-table" }
  | { kind: "shade-rows", offsetBl: number, heightBl: number };

export function tableTitleHeaderHeightBl(table: FlagsMixin): number {
  return table.flags & TableFlags.HideTitle ? 0 : TABLE_TITLE_HEADER_HEIGHT_BL;
}

export function tableColHeaderHeightBl(table: FlagsMixin): number {
  return table.flags & TableFlags.ShowColHeader ? TABLE_COL_HEADER_HEIGHT_BL : 0;
}

export function tableHeaderHeightBl(table: FlagsMixin): number {
  return tableTitleHeaderHeightBl(table) + tableColHeaderHeightBl(table);
}

/** The smallest height in blocks a table can be resized to: its headers and one row. */
export function tableMinHeightBl(table: FlagsMixin): number {
  return tableHeaderHeightBl(table) + 1;
}

/**
 * The height in blocks that keeps the number of rows a table heightBl high shows when its flags change from oldFlags to
 * newFlags, so showing or hiding a header grows or shrinks the table rather than its rows. At least one row is kept.
 */
export function tableHeightBlKeepingRows(heightBl: number, oldFlags: number, newFlags: number): number {
  const rowsBl = Math.max(1, heightBl - tableHeaderHeightBl({ flags: oldFlags }));
  return tableHeaderHeightBl({ flags: newFlags }) + rowsBl;
}


function tableVisibleRows(store: StoreContextModel, tableVe: VisualElement): Array<TableVisibleRowInfo> {
  const widthBl = tableVe.tableWidthBl ?? tableVisualDimensionsBl(tableVe).w;
  return tabularVisibleRows(store, tabularViewItem(tableVe), VeFns.veToPath(tableVe), widthBl);
}

/**
 * The row at a vertical position in blocks from the top of the first row. Inserting a row (attachmentPos == -1) targets
 * the nearest row boundary, inserting into an attachment cell targets the row under the position.
 */
function tableRowAtOffsetBl(store: StoreContextModel, tableVe: VisualElement, offsetBl: number, attachmentPos: number): number {
  const rows = tableVisibleRows(store, tableVe);
  return attachmentPos == -1
    ? tabularRowBoundaryNearestOffsetBl(rows, offsetBl)
    : tabularRowIndexAtOffsetBl(rows, offsetBl);
}

/**
 * The height of the scrolled body of a table in blocks, which can be fractional, and the furthest it can be scrolled:
 * to where the browser stops, with the last row at the bottom.
 */
function tableScrollViewportBl(store: StoreContextModel, tableVe: VisualElement): { rows: Array<TableVisibleRowInfo>, heightBl: number, maxScrollYPos: number } | null {
  const block = tableVe.tableRowBlockSizePx ?? tableVe.blockSizePx;
  if (!block || block.h <= 0) { return null; }
  const viewportPx = tableVe.tableBodyViewportBoundsPx ?? tableVe.viewportBoundsPx;
  const heightBl = Math.max(1, viewportPx != null
    ? viewportPx.h / block.h
    : tableVe.boundsPx.h / block.h - tableHeaderHeightBl(asTableItem(tableVe.displayItem)));
  const rows = tableVisibleRows(store, tableVe);
  return { rows, heightBl, maxScrollYPos: Math.max(0, tabularRowsHeightBl(rows) - heightBl) };
}

function tabularViewItem(ve: VisualElement): TabularContainerItem {
  if (isTable(ve.displayItem)) { return asTableItem(ve.displayItem); }
  if (isTableView(ve) && isPage(ve.displayItem)) { return asPageItem(ve.displayItem); }
  panic("expected a table item or Table-arranged page");
}

function positionalIndex(parent: AttachmentsItem, slot: number): number {
  for (const [index, id] of parent.computed_attachments.entries()) {
    if (itemState.get(id)?.field) { continue; }
    if (slot == 0) { return index; }
    --slot;
  }
  return -1;
}

/** Resolve and validate all affected rows before changing any cells. */
async function columnAttachmentParents(
  table: TabularContainerItem,
  colPos: number,
  store: StoreContextModel,
): Promise<Array<AttachmentsItem> | null> {
  const parents = new Map<Uid, AttachmentsItem>();
  for (const childId of [...table.computed_children]) {
    const child = itemState.get(childId);
    if (child == null) { return null; }
    let displayedChild = child;
    if (isLink(child)) {
      const targetId = LinkFns.getLinkToId(asLinkItem(child));
      if (itemState.get(targetId) == null && isUid(targetId) && targetId != EMPTY_UID) {
        await initiateLoadItemMaybe(store, targetId);
      }
      const target = itemState.get(targetId);
      if (target == null || isLink(target)) { return null; }
      displayedChild = target;
    }
    if (!isAttachmentsItem(displayedChild)) { continue; }
    const parent = asAttachmentsItem(displayedChild);
    if (parent.computed_attachments.some(id => !itemState.get(id))) { return null; }
    if (positionalIndex(parent, colPos) < 0) { continue; }
    // A bulk column edit must never implicitly rewrite a linked target.
    if (isLink(child)) { return null; }
    // Column cell mutations use the local server, and must not modify read-only projections.
    if (parent.origin != null || parent.clientOnly === true || !itemCanEdit(parent) || !itemCanEdit(child)) {
      return null;
    }
    let ancestor: Item | null = parent;
    while (ancestor != null) {
      if (isPage(ancestor)) {
        if (ancestor.clientOnly === true || !itemCanEditChildren(ancestor) || !itemCanAcceptManualChildren(ancestor)) {
          return null;
        }
        break;
      }
      ancestor = ancestor.parentId != null ? itemState.get(ancestor.parentId) : null;
    }
    parents.set(parent.id, parent);
  }
  return [...parents.values()];
}


export const TableFns = {
  create: (ownerId: Uid, parentId: Uid, relationshipToParent: string, title: string, ordering: Uint8Array): TableItem => {
    if (parentId == EMPTY_UID) { panic("TableFns.create: parent is empty."); }
    let id = newUid();
    markChildrenLoadAsInitiatedOrComplete(id);
    return {
      origin: null,
      itemType: ItemType.Table,
      ownerId,
      id,
      parentId,
      relationshipToParent,
      field: null,
      groupId: null,
      pinnedTo: null,
      creationDate: currentUnixTimeSeconds(),
      lastModifiedDate: currentUnixTimeSeconds(),
      dateTime: currentUnixTimeSeconds(),
      endDateTime: null,
      ordering,
      title,
      spatialPositionGr: { x: 0.0, y: 0.0 },

      // Wider than the 8 block Title column, so adding a second column visibly splits the table. When they were
      // equal, the new last column had no room and nothing appeared to change.
      spatialWidthGr: 11.0 * GRID_SIZE,
      spatialHeightGr: 6.0 * GRID_SIZE,

      tableColumns: [{
        name: "Title",
        widthGr: 8 * GRID_SIZE,
      }],
      numberOfVisibleColumns: 1,
      savedPageSettings: null,

      flags: TableFlags.None,

      orderChildrenBy: "",

      computed_children: [],
      computed_attachments: [],

      childrenLoaded: false,
    };
  },

  fromObject: (o: any, origin: string | null): TableItem => {
    // TODO (LOW): dynamic type check of o.
    // TODO (LOW): check flags field.
    return ({
      origin,
      capabilities: normalizeItemCapabilities(o.capabilities),
      itemType: o.itemType,
      ownerId: o.ownerId,
      id: o.id,
      parentId: o.parentId == EMPTY_UID ? null : o.parentId,
      relationshipToParent: o.relationshipToParent,
      field: o.field ?? null,
      groupId: o.groupId ?? null,
      pinnedTo: o.pinnedTo ?? null,
      creationDate: o.creationDate,
      lastModifiedDate: o.lastModifiedDate,
      dateTime: o.dateTime,
      endDateTime: o.endDateTime ?? null,
      ordering: new Uint8Array(o.ordering),
      title: o.title,
      spatialPositionGr: o.spatialPositionGr,

      spatialWidthGr: o.spatialWidthGr,
      spatialHeightGr: o.spatialHeightGr,

      tableColumns: o.tableColumns.map((column: TableColumn) => ({ ...column })),
      numberOfVisibleColumns: o.numberOfVisibleColumns,
      savedPageSettings: o.savedPageSettings ?? null,

      flags: o.flags,

      orderChildrenBy: o.orderChildrenBy,

      computed_children: [],
      computed_attachments: [],

      childrenLoaded: false,
    });
  },

  toObject: (t: TableItem): object => {
    return ({
      itemType: t.itemType,
      ownerId: t.ownerId,
      id: t.id,
      parentId: t.parentId == EMPTY_UID ? null : t.parentId,
      relationshipToParent: t.relationshipToParent,
      field: t.field,
      groupId: t.groupId,
      pinnedTo: t.pinnedTo,
      creationDate: t.creationDate,
      lastModifiedDate: t.lastModifiedDate,
      dateTime: t.dateTime,
      endDateTime: t.endDateTime,
      ordering: Array.from(t.ordering),
      title: t.title,
      spatialPositionGr: t.spatialPositionGr,

      spatialWidthGr: t.spatialWidthGr,
      spatialHeightGr: t.spatialHeightGr,

      tableColumns: t.tableColumns.map(column => ({ ...column })),
      numberOfVisibleColumns: t.numberOfVisibleColumns,
      savedPageSettings: t.savedPageSettings ?? undefined,

      flags: t.flags,

      orderChildrenBy: t.orderChildrenBy,
    });
  },

  calcSpatialDimensionsBl: (table: TableMeasurable): Dimensions => {
    return { w: table.spatialWidthGr / GRID_SIZE, h: table.spatialHeightGr / GRID_SIZE };
  },

  calcGeometry_Spatial: (table: TableMeasurable, containerBoundsPx: BoundingBox, containerInnerSizeBl: Dimensions, _parentIsPopup: boolean, emitHitboxes: boolean): ItemGeometry => {
    const blockSizePx = {
      w: containerBoundsPx.w / containerInnerSizeBl.w,
      h: containerBoundsPx.h / containerInnerSizeBl.h
    };
    const tableSizeBl: Dimensions = TableFns.calcSpatialDimensionsBl(table);
    const boundsPx: BoundingBox = {
      x: (table.spatialPositionGr.x / GRID_SIZE) * blockSizePx.w + containerBoundsPx.x,
      y: (table.spatialPositionGr.y / GRID_SIZE) * blockSizePx.h + containerBoundsPx.y,
      w: tableSizeBl.w * blockSizePx.w + ITEM_BORDER_WIDTH_PX,
      h: tableSizeBl.h * blockSizePx.h + ITEM_BORDER_WIDTH_PX,
    };
    return calcTableGeometryImpl(table, boundsPx, blockSizePx, emitHitboxes, true);
  },

  calcGeometry_InComposite: (table: TableMeasurable, blockSizePx: Dimensions, compositeWidthBl: number, leftMarginBl: number, topPx: number): ItemGeometry => {
    let cloned = TableFns.asTableMeasurable(ItemFns.cloneMeasurableFields(table));
    cloned.spatialWidthGr = compositeWidthBl * GRID_SIZE;
    const sizeBl = TableFns.calcSpatialDimensionsBl(cloned);
    const boundsPx = {
      x: leftMarginBl * blockSizePx.w + CONTAINER_IN_COMPOSITE_PADDING_PX,
      y: topPx,
      w: compositeWidthBl * blockSizePx.w - (CONTAINER_IN_COMPOSITE_PADDING_PX * 2) - 2,
      h: sizeBl.h * blockSizePx.h
    };
    const result = calcTableGeometryImpl(table, boundsPx, blockSizePx, true, false);
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    const moveAreaBoundsPx = {
      x: innerBoundsPx.w - COMPOSITE_MOVE_OUT_AREA_SIZE_PX - COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
      y: innerBoundsPx.y + COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
      w: COMPOSITE_MOVE_OUT_AREA_SIZE_PX,
      h: innerBoundsPx.h - (COMPOSITE_MOVE_OUT_AREA_MARGIN_PX * 2)
    };
    const resizeHb = result.hitboxes.pop()!;
    result.hitboxes.push(HitboxFns.create(HitboxFlags.Move | HitboxFlags.ShowPointer, compositeMoveOutHitboxBoundsPx(moveAreaBoundsPx), { compositeMoveOut: true }));
    result.hitboxes.push(
      HitboxFns.create(HitboxFlags.AttachComposite, {
        x: 0,
        y: innerBoundsPx.h - ATTACH_AREA_SIZE_PX,
        w: innerBoundsPx.w,
        h: ATTACH_AREA_SIZE_PX,
      }));
    result.hitboxes.push(resizeHb); // expected to be last.
    return result;
  },

  calcGeometry_Attachment: (table: TableMeasurable, parentBoundsPx: BoundingBox, parentInnerSizeBl: Dimensions, index: number, isSelected: boolean): ItemGeometry => {
    return calcGeometryOfAttachmentItemImpl(table, parentBoundsPx, parentInnerSizeBl, index, isSelected, true);
  },

  calcGeometry_ListItem: (_table: TableMeasurable, blockSizePx: Dimensions, row: number, col: number, widthBl: number, padTop: boolean, expandable: boolean): ItemGeometry => {
    const scale = blockSizePx.h / LINE_HEIGHT_PX;
    const innerBoundsPx = {
      x: 0.0,
      y: 0.0,
      w: blockSizePx.w * widthBl,
      h: blockSizePx.h
    };
    const boundsPx = {
      x: blockSizePx.w * col,
      y: blockSizePx.h * row + (padTop ? LIST_PAGE_TOP_PADDING_PX * scale : 0),
      w: blockSizePx.w * widthBl,
      h: blockSizePx.h
    };
    const clickAreaBoundsPx = {
      x: blockSizePx.w,
      y: 0.0,
      w: blockSizePx.w * (widthBl - 1),
      h: blockSizePx.h
    };
    const popupClickAreaBoundsPx = { x: 0.0, y: 0.0, w: blockSizePx.w, h: blockSizePx.h };
    const expandAreaBoundsPx = {
      x: boundsPx.w - blockSizePx.w,
      y: 0.0,
      w: blockSizePx.w,
      h: blockSizePx.h
    };
    const hitboxes = [
      HitboxFns.create(HitboxFlags.Click, clickAreaBoundsPx),
      HitboxFns.create(HitboxFlags.OpenPopup, popupClickAreaBoundsPx),
      HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
    ];
    if (expandable) {
      hitboxes.push(HitboxFns.create(HitboxFlags.Expand, expandAreaBoundsPx));
    }
    return {
      boundsPx,
      blockSizePx,
      viewportBoundsPx: null,
      hitboxes
    };
  },

  calcGeometry_InCell: (table: TableMeasurable, cellBoundsPx: BoundingBox, maximize: boolean): ItemGeometry => {
    const sizeBl = TableFns.calcSpatialDimensionsBl(table);
    const boundsPx = maximize ? calcBoundsInCell(sizeBl, cellBoundsPx) : calcBoundsInCellFromSizeBl(sizeBl, cellBoundsPx);
    const blockSizePx = {
      w: boundsPx.w / sizeBl.w,
      h: boundsPx.h / sizeBl.h,
    };
    return calcTableGeometryImpl(table, boundsPx, blockSizePx, true, true);
  },

  asTableMeasurable: (item: ItemTypeMixin): TableMeasurable => {
    if (item.itemType == ItemType.Table) { return item as TableMeasurable; }
    panic("not table measurable.");
  },

  handleClick: (visualElement: VisualElement, hitboxMeta: HitboxMeta | null, store: StoreContextModel, forceEdit: boolean = false): void => {
    const handledByList = handleListPageLineItemClickMaybe(visualElement, store);
    if (!forceEdit && handledByList) { return; }
    if (!forceEdit && !itemCanEdit(visualElement.displayItem) && isInsideReadOnlyDocumentPage(visualElement)) { return; }
    const itemPath = VeFns.veToPath(visualElement);
    const editTitle = hitboxMeta == null;
    if (editTitle && tableTitleHeaderHeightBl(asTableItem(visualElement.displayItem)) == 0) {
      store.history.setFocus(itemPath);
      arrangeNow(store, "table-hidden-title-focus-only");
      return;
    }
    if (!itemCanEdit(visualElement.displayItem)) {
      if (!handledByList) {
        store.history.setFocus(itemPath);
        arrangeNow(store, "table-focus-only");
      }
      return;
    }
    store.overlay.setTextEditInfo(store.history, {
      itemPath,
      itemType: ItemType.Table,
      colNum: hitboxMeta == null ? null : hitboxMeta.colNum!,
      startBl: hitboxMeta == null ? null : hitboxMeta.startBl!,
      endBl: hitboxMeta == null ? null : hitboxMeta.endBl!,
    });
    const editingPath = editTitle ? itemPath + ":title" : itemPath + ":col" + hitboxMeta.colNum!;
    const el = document.getElementById(editingPath);
    if (el == null) {
      store.overlay.setTextEditInfo(store.history, null);
      store.history.setFocus(itemPath);
      arrangeNow(store, "table-edit-target-missing");
      return;
    }
    el.focus();
    const closestIdx = closestCaretPositionToClientPx(el, CursorEventState.getLatestClientPx());
    arrangeNow(store, "table-enter-edit-mode");
    const freshEl = document.getElementById(editingPath)!;
    setCaretPosition(freshEl, closestIdx);
  },


  handlePopupClick: (visualElement: VisualElement, store: StoreContextModel, _isFromAttachment?: boolean): void => {
    if (handleListPageLineItemClickMaybe(visualElement, store)) { return; }
    if (isInsidePopupHierarchy(visualElement)) {
      store.history.pushPopup({ actualVeid: VeFns.actualVeidFromVe(visualElement), vePath: VeFns.veToPath(visualElement) });
    } else {
      store.history.replacePopup({ actualVeid: VeFns.actualVeidFromVe(visualElement), vePath: VeFns.veToPath(visualElement) });
    }
    requestArrange(store, "item-popup-open");
  },

  cloneMeasurableFields: (table: TableMeasurable): TableMeasurable => {
    return ({
      itemType: table.itemType,
      spatialPositionGr: table.spatialPositionGr,
      spatialWidthGr: table.spatialWidthGr,
      spatialHeightGr: table.spatialHeightGr,
      tableColumns: table.tableColumns,
      numberOfVisibleColumns: table.numberOfVisibleColumns,
      computed_attachments: table.computed_attachments,
      flags: table.flags,
    });
  },

  debugSummary: (tableItem: TableItem) => {
    return "[table] " + tableItem.title;
  },

  // orderChildrenBy isn't included because no heading shows the sort (a sort arrow was tried and dropped: it clashed
  // with the column menu chevrons). If a heading ever shows it, add it here and in PageFns.getFingerprint, or the
  // heading won't re-render when the sort changes.
  getFingerprint: (tableItem: TableItem): string => {
    let tableColText = "";
    for (let i = 0; i < tableItem.tableColumns.length; ++i) { tableColText += tableItem.tableColumns[i].name + "!$!!@"; }
    return tableItem.title + "~~~!@#~~~" + tableItem.flags + "~~~%@#~~~" + tableColText + "~~~%^&~~~" + tableItem.numberOfVisibleColumns + bindingFingerprint(tableItem);
  },

  /**
   * Determine the block width of the column specified by index.
   * This may be wider than the tableColumn specification, if it's the last one.
   */
  columnWidthBl: (tableItem: TableItem, index: number): number => {
    return tabularColumnWidthBl(tableItem, tableItem.spatialWidthGr / GRID_SIZE, index);
  },

  /**
   * Determine if the desktopPx position is inside the table visual element's viewport.
   */
  desktopViewportBoundsPx(store: StoreContextModel, tableVe: VisualElement): BoundingBox {
    if (tableVe.tableBodyViewportBoundsPx != null) {
      const pageViewport = VeFns.veViewportBoundsRelativeToDesktopPx(store, tableVe);
      const headerHeightPx = tableVe.tableBodyViewportBoundsPx.y - tableVe.viewportBoundsPx!.y;
      return { ...pageViewport, y: pageViewport.y + headerHeightPx, h: tableVe.tableBodyViewportBoundsPx.h };
    }
    const tableDesktopBoundsPx = VeFns.veBoundsRelativeToDesktopPx(store, tableVe);
    const viewportDesktopPx = cloneBoundingBox(tableVe.viewportBoundsPx)!;
    const headerHeightPx = tableVe.boundsPx.h - tableVe.viewportBoundsPx!.h;
    viewportDesktopPx.x = tableDesktopBoundsPx.x;
    viewportDesktopPx.y = tableDesktopBoundsPx.y + headerHeightPx;
    return viewportDesktopPx;
  },

  isInsideViewport(store: StoreContextModel, tableVe: VisualElement, desktopPx: Vector): boolean {
    return isInside(desktopPx, TableFns.desktopViewportBoundsPx(store, tableVe));
  },

  /**
   * Determine whether a header hover should use the table's top-right attachment insertion UI.
   */
  isNearHeaderAttachmentInsertionPoint(store: StoreContextModel, tableVe: VisualElement, desktopPx: Vector): boolean {
    const tableDesktopBoundsPx = VeFns.veBoundsRelativeToDesktopPx(store, tableVe);
    if (!isInside(desktopPx, tableDesktopBoundsPx)) { return false; }
    const viewportDesktopPx = TableFns.desktopViewportBoundsPx(store, tableVe);
    if (desktopPx.y >= viewportDesktopPx.y) { return false; }

    const tableItem = asTableItem(tableVe.displayItem);
    const tableDimensionsBl = tableVisualDimensionsBl(tableVe);
    const attachmentBlockSizePx = tableVe.blockSizePx?.w ?? tableDesktopBoundsPx.w / tableDimensionsBl.w;
    const attachmentStripWidthPx = calcSpatialAttachmentStripWidthPx(
      tableDesktopBoundsPx.w,
      attachmentBlockSizePx,
      tableItem.computed_attachments.length,
    );
    const attachmentStripLeftPx = tableDesktopBoundsPx.x + tableDesktopBoundsPx.w - attachmentStripWidthPx;
    if (desktopPx.x < attachmentStripLeftPx) { return false; }

    return desktopPx.y <= tableDesktopBoundsPx.y + ATTACH_AREA_SIZE_PX;
  },

  /**
   * When the pointer is over a table header, reuse the first-row insertion logic unless we're
   * intentionally targeting the table's own top-right attachment insertion point.
   */
  normalizeMoveOverDesktopPx(store: StoreContextModel, tableVe: VisualElement, desktopPx: Vector): Vector {
    if (tableVe.tableBodyViewportBoundsPx != null && tableVe.tableRowBlockSizePx != null) {
      const pageViewport = VeFns.veViewportBoundsRelativeToDesktopPx(store, tableVe);
      const bodyViewport = TableFns.desktopViewportBoundsPx(store, tableVe);
      if (!isInside(desktopPx, pageViewport) || desktopPx.y >= bodyViewport.y) { return desktopPx; }
      return {
        x: desktopPx.x,
        y: bodyViewport.y + Math.min(Math.max(1, Math.round(tableVe.tableRowBlockSizePx.h * 0.25)), Math.max(0, Math.floor(bodyViewport.h - 1))),
      };
    }
    const tableDesktopBoundsPx = VeFns.veBoundsRelativeToDesktopPx(store, tableVe);
    if (!isInside(desktopPx, tableDesktopBoundsPx)) { return desktopPx; }

    const viewportDesktopPx = TableFns.desktopViewportBoundsPx(store, tableVe);
    if (desktopPx.y >= viewportDesktopPx.y) { return desktopPx; }
    if (TableFns.isNearHeaderAttachmentInsertionPoint(store, tableVe, desktopPx)) { return desktopPx; }

    const normalizedYOffsetPx = Math.min(Math.max(1, Math.round(tableVe.blockSizePx!.h * 0.25)), Math.max(0, Math.floor(viewportDesktopPx.h - 1)));
    return {
      x: desktopPx.x,
      y: viewportDesktopPx.y + normalizedYOffsetPx,
    };
  },

  /**
   * Given a desktop position desktopPx and table visual element, determine the table cell under desktopPx.
   * This may or not have an existing associated item.
   */
  tableModifiableColRow(store: StoreContextModel, tableVe: VisualElement, desktopPx: Vector): { insertRow: number, attachmentPos: number } {
    if (tableVe.tableBodyViewportBoundsPx != null && tableVe.tableRowBlockSizePx != null) {
      const body = TableFns.desktopViewportBoundsPx(store, tableVe);
      const block = tableVe.tableRowBlockSizePx;
      const widthBl = body.w / block.w;
      const colNumber = tabularColumnAtBl(tabularViewItem(tableVe), widthBl, (desktopPx.x - body.x) / block.w);
      const attachmentPos = colNumber - 1;
      const scrollYPos = store.perItem.getTableScrollYPos(VeFns.veidFromVe(tableVe));
      const offsetBl = (desktopPx.y - body.y) / block.h + scrollYPos;
      return { insertRow: tableRowAtOffsetBl(store, tableVe, offsetBl, attachmentPos), attachmentPos };
    }
    desktopPx = TableFns.normalizeMoveOverDesktopPx(store, tableVe, desktopPx);
    const tableItem = asTableItem(tableVe.displayItem);
    const tableDimensionsBl = tableVisualDimensionsBl(tableVe);

    const tableBoundsPx = VeFns.veBoundsRelativeToDesktopPx(store, tableVe);

    // col
    const mousePropX = (desktopPx.x - tableBoundsPx.x) / tableBoundsPx.w;
    const tableXBl = Math.floor(mousePropX * tableDimensionsBl.w * 2.0) / 2.0;
    const colNumber = tabularColumnAtBl(tableItem, tableDimensionsBl.w, tableXBl);
    const attachmentPos = colNumber - 1;

    // row
    const mousePropY = (desktopPx.y - tableBoundsPx.y) / tableBoundsPx.h;
    const yScrollPos = store.perItem.getTableScrollYPos(VeFns.veidFromVe(tableVe));
    const offsetBl = Math.max(yScrollPos, mousePropY * tableDimensionsBl.h - tableHeaderHeightBl(tableItem) + yScrollPos);
    return { insertRow: tableRowAtOffsetBl(store, tableVe, offsetBl, attachmentPos), attachmentPos };
  },

  /**
   * Size a table generated from markdown to show all its rows, up to GENERATED_TABLE_MAX_HEIGHT_BL. Each row is given
   * with its attachments, in order.
   */
  fitGeneratedTableHeight: (table: TableItem, rows: Array<{ item: Item, attachments: Array<Item> }>): void => {
    const heightBl = tableHeaderHeightBl(table) + tabularRowsHeightBlForItems(table, table.spatialWidthGr / GRID_SIZE, rows);
    table.spatialHeightGr = Math.max(3, Math.min(heightBl, GENERATED_TABLE_MAX_HEIGHT_BL)) * GRID_SIZE;
  },

  /** See tabularInsertionLineOffsetBl. */
  tableInsertionLineOffsetBl: (store: StoreContextModel, tableVe: VisualElement, insertRow: number): number => {
    const widthBl = tableVe.tableWidthBl ?? tableVisualDimensionsBl(tableVe).w;
    return tabularInsertionLineOffsetBl(store, tabularViewItem(tableVe), VeFns.veToPath(tableVe), widthBl, insertRow);
  },

  /** The vertical extent of row rowIdx, in blocks. rowIdx == the row count is the position after the last row. */
  tableRowSpanBl: (store: StoreContextModel, tableVe: VisualElement, rowIdx: number): { offsetBl: number, heightBl: number } => {
    return tabularRowSpanBl(tableVisibleRows(store, tableVe), rowIdx);
  },

  /**
   * The scroll position (in blocks) closest to the current one at which row rowIdx is fully visible, or as much of it as
   * fits.
   */
  scrollYPosToIncludeRow: (store: StoreContextModel, tableVe: VisualElement, rowIdx: number): number => {
    const scrollYPos = store.perItem.getTableScrollYPos(VeFns.veidFromVe(tableVe));
    const viewport = tableScrollViewportBl(store, tableVe);
    if (viewport == null) { return scrollYPos; }
    const visibleHeightBl = Math.max(1, Math.floor(viewport.heightBl));
    const firstVisibleBl = Math.floor(scrollYPos);
    const target = tabularRowSpanBl(viewport.rows, rowIdx);

    let nextScrollYPos = scrollYPos;
    if (target.offsetBl < firstVisibleBl) {
      nextScrollYPos = target.offsetBl;
    } else if (target.offsetBl + target.heightBl > firstVisibleBl + visibleHeightBl) {
      nextScrollYPos = target.offsetBl + target.heightBl - visibleHeightBl;
    }
    return Math.max(0, Math.min(nextScrollYPos, viewport.maxScrollYPos));
  },

  /**
   * The scroll position (in blocks) to show row rowIdx after a jump to it from elsewhere: the current one if the row and
   * its neighbours (where there are any) are fully visible, otherwise one with the row in the middle, so the rows around
   * it are visible too. Whole blocks, as after a user scroll, except at the bottom.
   */
  scrollYPosToRevealRow: (store: StoreContextModel, tableVe: VisualElement, rowIdx: number): number => {
    const scrollYPos = store.perItem.getTableScrollYPos(VeFns.veidFromVe(tableVe));
    const viewport = tableScrollViewportBl(store, tableVe);
    if (viewport == null) { return scrollYPos; }
    const target = tabularRowSpanBl(viewport.rows, rowIdx);
    const above = viewport.rows[rowIdx - 1];
    const below = viewport.rows[rowIdx + 1];
    const contextTopBl = above != null ? above.offsetBl : target.offsetBl;
    const contextBottomBl = below != null ? below.offsetBl + below.heightBl : target.offsetBl + target.heightBl;
    if (contextTopBl >= scrollYPos && contextBottomBl <= scrollYPos + viewport.heightBl) {
      return scrollYPos;
    }
    const centeredScrollYPos = target.heightBl >= viewport.heightBl
      ? target.offsetBl
      : Math.round(target.offsetBl - (viewport.heightBl - target.heightBl) / 2);
    return Math.max(0, Math.min(centeredScrollYPos, viewport.maxScrollYPos));
  },

  /** The number of columns shown, including the row item column. Columns past the table width are not shown. */
  visibleColumnCount: (tableVe: VisualElement): number => {
    const widthBl = tableVe.tableWidthBl ?? tableVisualDimensionsBl(tableVe).w;
    return tabularColumnLayouts(tabularViewItem(tableVe), widthBl).length;
  },

  tableVisibleRows: (store: StoreContextModel, tableVe: VisualElement): Array<TableVisibleRowInfo> => {
    return tableVisibleRows(store, tableVe);
  },

  tableVisibleRowAt: (store: StoreContextModel, tableVe: VisualElement, rowNumber: number): TableVisibleRowInfo | null => {
    const idx = Math.floor(rowNumber);
    if (idx < 0) { return null; }
    return tableVisibleRows(store, tableVe)[idx] ?? null;
  },

  tableInsertionTarget: (store: StoreContextModel, tableVe: VisualElement, insertRow: number): TableInsertionTarget => {
    const tableItem = tabularViewItem(tableVe);
    const rows = tableVisibleRows(store, tableVe);
    return tabularInsertionTarget(tableItem, rows, insertRow);
  },

  tableMoveOverIndicator: (store: StoreContextModel, tableVe: VisualElement, insertRow: number): TableMoveOverIndicator => {
    const tableItem = tabularViewItem(tableVe);
    const rows = tableVisibleRows(store, tableVe);
    const target = tabularInsertionTarget(tableItem, rows, insertRow);
    if (itemState.childrenAreInOrderingOrder(target.parentContainer.id)) { return { kind: "line" }; }
    const spanBl = tabularInsertionContainerRowsSpanBl(tableItem, rows, insertRow);
    return spanBl == null ? { kind: "shade-table" } : { kind: "shade-rows", ...spanBl };
  },

  emptyCellAt(store: StoreContextModel, tableVe: VisualElement, rowNumber: number, column: number) {
    const row = TableFns.tableVisibleRowAt(store, tableVe, rowNumber);
    if (!row || !isAttachmentsItem(row.displayItem)) { return null; }
    const cell = tabularRow(asTabularItem(tableVe.displayItem), row.item, asAttachmentsItem(row.displayItem)).cells[column];
    return !cell || cell.kind == "attachment" || cell.kind == "row" ? null : cell;
  },

  tableAttachmentTargetAtRow: (store: StoreContextModel, tableVe: VisualElement, rowNumber: number): AttachmentsItem | null => {
    const row = TableFns.tableVisibleRowAt(store, tableVe, rowNumber);
    if (row == null || !isAttachmentsItem(row.displayItem)) {
      return null;
    }
    return asAttachmentsItem(row.displayItem);
  },

  async insertEmptyColAt(tableId: Uid, colPos: number, store: StoreContextModel): Promise<boolean> {
    const tableItem = itemState.get(tableId)! as TabularContainerItem;
    let ancestor: Item | null = tableItem;
    while (ancestor != null) {
      if (ancestor.itemType == ItemType.Page) {
        if (ancestor.clientOnly === true || !itemCanEditChildren(ancestor) || !itemCanAcceptManualChildren(ancestor)) {
          return false;
        }
        break;
      }
      ancestor = ancestor.parentId != null ? itemState.get(ancestor.parentId) : null;
    }

    const parents = await columnAttachmentParents(tableItem, colPos, store);
    if (parents == null) { return false; }
    for (const child of parents) {
      const ordering = itemState.newOrderingAtAttachmentsPosition(child.id, positionalIndex(child, colPos));
      const placeholderItem = PlaceholderFns.create(child.ownerId, child.id, RelationshipToParent.Attachment, ordering);
      itemState.add(placeholderItem);
      server.addItem(placeholderItem, null);
    }
    return true;
  },

  async removeColItemsAt(tableId: Uid, colPos: number, store: StoreContextModel): Promise<boolean> {
    const tableItem = itemState.get(tableId)! as TabularContainerItem;
    const parents = await columnAttachmentParents(tableItem, colPos, store);
    if (parents == null) { return false; }
    for (const child of parents) {
      const attachmentId = child.computed_attachments[positionalIndex(child, colPos)];
      itemState.delete(attachmentId);
      server.deleteItem(attachmentId);
    }
    return true;
  },

};


export function isTable(item: Item | ItemTypeMixin): boolean {
  if (item == null) { return false; }
  return item.itemType == ItemType.Table;
}

export function asTableItem(item: ItemTypeMixin): TableItem {
  if (item.itemType == ItemType.Table) { return item as TableItem; }
  const item_any: any = item;
  const id = item_any["id"] ? item_any["id"] : "[unknown]";
  panic(`item (id: ${id}) is a '${item.itemType}', not a table.`);
}


function tableVisualDimensionsBl(tableVe: VisualElement): Dimensions {
  if (tableVe.blockSizePx != null && tableVe.blockSizePx.w > 0 && tableVe.blockSizePx.h > 0) {
    return {
      w: tableVe.boundsPx.w / tableVe.blockSizePx.w,
      h: tableVe.boundsPx.h / tableVe.blockSizePx.h,
    };
  }

  const tableItem = asTableItem(tableVe.displayItem);
  const dimensionsBl: Dimensions = {
    w: (tableVe.linkItemMaybe ? tableVe.linkItemMaybe.spatialWidthGr : tableItem.spatialWidthGr) / GRID_SIZE,
    h: (tableVe.linkItemMaybe ? tableVe.linkItemMaybe.spatialHeightGr : tableItem.spatialHeightGr) / GRID_SIZE,
  };
  const tableParentVe = tableVe.parentPath == null ? null : VesCache.current.readNode(tableVe.parentPath);
  if (tableParentVe != null && isComposite(tableParentVe.displayItem)) {
    dimensionsBl.w = asCompositeItem(tableParentVe.displayItem).spatialWidthGr / GRID_SIZE;
  }
  return dimensionsBl;
}


function calcTableGeometryImpl(
  table: TableMeasurable,
  boundsPx: BoundingBox,
  blockSizePx: Dimensions,
  emitHitboxes: boolean,
  emitMove: boolean): ItemGeometry {
  const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
  const titleHeaderHeightPxOrZero = tableTitleHeaderHeightBl(table) * blockSizePx.h;
  const titleBoundsPx = {
    x: 0, y: 0,
    w: innerBoundsPx.w,
    h: titleHeaderHeightPxOrZero,
  };
  const colHeaderHeightPxOrZero = tableColHeaderHeightBl(table) * blockSizePx.h;
  const columnHitboxes = tabularColumnHitboxes(
    table, innerBoundsPx.w, boundsPx.h, blockSizePx,
    titleHeaderHeightPxOrZero, colHeaderHeightPxOrZero,
    !!(table.flags & TableFlags.ShowColHeader),
  );
  const viewportBoundsPx = cloneBoundingBox(boundsPx)!;
  viewportBoundsPx.h -= titleHeaderHeightPxOrZero + colHeaderHeightPxOrZero;
  viewportBoundsPx.y += titleHeaderHeightPxOrZero + colHeaderHeightPxOrZero;
  const moveHbMaybe = [];
  if (emitMove) {
    moveHbMaybe.push(HitboxFns.create(HitboxFlags.Move, innerBoundsPx));
  }
  const titleHbMaybe = tableTitleHeaderHeightBl(table) == 0
    ? []
    : [HitboxFns.create(HitboxFlags.Move | HitboxFlags.Click | HitboxFlags.ContentEditable, titleBoundsPx)];
  return {
    boundsPx,
    blockSizePx,
    viewportBoundsPx,
    hitboxes: !emitHitboxes ? [] : [
      ...moveHbMaybe,
      HitboxFns.create(
        HitboxFlags.Attach,
        calcSpatialAttachmentHitboxBoundsPx(innerBoundsPx, blockSizePx.w, blockSizePx.h, table.computed_attachments.length),
      ),
      ...columnHitboxes.resize,
      ...columnHitboxes.header,
      ...titleHbMaybe,
      HitboxFns.create(HitboxFlags.Resize, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX }),
    ],
  };
}

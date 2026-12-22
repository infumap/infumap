/*
  Copyright (C) The Infumap Authors
  This file is part of Infumap.

  This program is free software: you can redistribute it and/or modify
  it under the terms of the GNU Affero General Public License as
  published by the Free Software Foundation, either version 3 of the
  License, or (at your option) any later version.

  This program is distributed in the hope that it will be useful,
  but WITHOUT ANY WARRANTY; without even the implied warranty of
  MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
  Affero General Public License for more details.

  You should have received a copy of the GNU Affero General Public License
  along with this program.  If not, see <https://www.gnu.org/licenses/>.
*/

import { GRID_SIZE, RESIZE_BOX_SIZE_PX, TABLE_WRAPPED_ROW_MAX_HEIGHT_BL } from "../constants";
import { asAttachmentsItem, calcSpatialAttachmentStripWidthPx, isAttachmentsItem } from "../items/base/attachments-item";
import { ContainerItem, asContainerItem, isContainer } from "../items/base/container-item";
import { FlagsMixin, NoteFlags, PageFlags, TableFlags, itemCanExpandInLineItem } from "../items/base/flags-item";
import { ItemIconRenderContext } from "../items/base/icon-item";
import { Item, ItemType } from "../items/base/item";
import { fieldKey, fieldName, resolveTableRow, TableRow } from "../items/base/table-row";
import { TableColumnAlign, TabularItem, TabularMixin, tabularRow } from "../items/base/tabular-item";
import { FileFns, asFileItem, isFile } from "../items/file-item";
import { asLinkItem, isLink } from "../items/link-item";
import { NoteFns, asNoteItem, isNote } from "../items/note-item";
import { isPage } from "../items/page-item";
import { PasswordFns, asPasswordItem, isPassword } from "../items/password-item";
import { TextFns, asTextItem, isText } from "../items/text-item";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { Dimensions } from "../util/geometry";
import { panic } from "../util/lang";
import { Hitbox, HitboxFlags, HitboxFns } from "./hitbox";
import { initiateLoadChildItemsMaybe } from "./load";
import { MoveSourceOutline, VeFns, VisualElementPath } from "./visual-element";
import { getMovingTreeItemInParentMaybe, getVePropertiesForItem, moveSourceGapIds } from "./arrange/util";
import { MouseAction, MouseActionState } from "../input/state";
import { attachmentStripLayout } from "./arrange/attachments";
import { orderedGroupMoveItems } from "../input/move_group";
import { linkHasTriangle } from "./link-triangle";

export type TabularContainerItem = ContainerItem & TabularItem;

export interface TabularVisibleRowInfo {
  item: Item;
  displayItem: Item;
  parentContainer: ContainerItem;
  indexInParent: number;
  rowIdx: number;
  /** The top of the row, in blocks from the top of the first row. */
  offsetBl: number;
  heightBl: number;
  indentBl: number;
  path: VisualElementPath;
}

export interface TabularRowsExtent {
  numRows: number;
  heightBl: number;
  /**
   * The rows kept empty for the items being moved (see moveSourceGapIds), which have no row number, and the cell of an
   * attachment being dragged out of one (cellBl, the horizontal extent of the cell).
   */
  moveSourceGaps: Array<{ offsetBl: number, heightBl: number, indentBl: number, cellBl: { startBl: number, endBl: number } | null }>;
}

export interface TabularInsertionTarget {
  parentContainer: ContainerItem;
  insertIndex: number;
}

export function tabularWrapsRows(container: TabularContainerItem): boolean {
  // Both tables and pages have flags.
  const flags = (container as unknown as FlagsMixin).flags;
  return isPage(container)
    ? !!(flags & PageFlags.TableWrapRows)
    : !!(flags & TableFlags.WrapRows);
}

/**
 * The height of a row in blocks: one, or when the table wraps the text of its rows, enough for its tallest note cell
 * (up to TABLE_WRAPPED_ROW_MAX_HEIGHT_BL).
 */
function createTabularRowHeightFn(
  store: StoreContextModel,
  container: TabularContainerItem,
  widthBl: number,
  tileBl: number,
): (item: Item, displayItem: Item, indentBl: number) => number {
  if (!tabularWrapsRows(container)) { return () => 1; }
  const visible = tabularColumnLayouts(container, widthBl).length;
  return (item, displayItem, indentBl) => {
    const mapping = isAttachmentsItem(displayItem) ? tabularRow(container, item, asAttachmentsItem(displayItem), visible) : null;
    return wrappedRowHeightBl(container, widthBl, item, displayItem, indentBl, mapping, id => {
      const attachment = itemState.get(id);
      return attachment == null ? null : getVePropertiesForItem(store, attachment).displayItem;
    }, tileBl);
  };
}

/**
 * The height in blocks of the rows of a table that is not (yet) in itemState, e.g. one being generated. Each row is
 * given with its attachments, in order. Links are not resolved.
 */
export function tabularRowsHeightBlForItems(
  container: TabularContainerItem,
  widthBl: number,
  rows: Array<{ item: Item, attachments: Array<Item> }>,
): number {
  if (!tabularWrapsRows(container)) { return rows.length; }
  let heightBl = 0;
  const visible = tabularColumnLayouts(container, widthBl).length;
  for (const row of rows) {
    const byId = new Map(row.attachments.map(item => [item.id, item]));
    const mapping = resolveTableRow(
      row.item.id, row.item.id, container.tableColumns, visible,
      row.attachments.map(item => ({ id: item.id, field: item.field, placeholder: item.itemType == ItemType.Placeholder })),
    );
    heightBl += wrappedRowHeightBl(container, widthBl, row.item, row.item, 0, mapping, id => byId.get(id) ?? null);
  }
  return heightBl;
}

/** Reserve the same space for the count when measuring wrapped text and arranging the last cell. */
export function hiddenAttachmentsWidthBl(count: number): number {
  return count == 0 ? 0 : 0.8 + String(count).length * 0.4;
}

/** Only the row item can expand. Password and note actions also appear in field cells. */
export function tableControlCount(item: Item, isRow: boolean): number {
  if (isRow && isContainer(item) && itemCanExpandInLineItem(item)) { return 1; }
  if (item.itemType == ItemType.Password) { return 2; }
  if (isNote(item) && (asNoteItem(item).flags & NoteFlags.ShowCopyIcon)) { return 1; }
  return 0;
}

const TABLE_MARKER_WIDTH_PROP = 0.7;

export function tableCellShowsIcon(item: Item): boolean {
  const context = ItemIconRenderContext.TableAttachment;
  if (isNote(item)) { return NoteFns.showsIcon(asNoteItem(item), context); }
  if (isFile(item)) { return FileFns.showsIcon(asFileItem(item), context); }
  if (isText(item)) { return TextFns.showsIcon(asTextItem(item), context); }
  if (isPassword(item)) { return PasswordFns.showsIcon(asPasswordItem(item), context); }
  return true;
}

// The icon occupies one horizontal block. Tiles are square, so their width follows the line height instead.
export function tableCellStripLayout(item: Item, widthBl: number, tileBl: number) {
  const anchorBl = Math.max(0, widthBl - tileBl * tableControlCount(item, false));
  const ids = isAttachmentsItem(item) ? asAttachmentsItem(item).computed_attachments : [];
  const availableBl = anchorBl - (tableCellShowsIcon(item) ? 1 : 0);
  if (availableBl <= 0 || tileBl <= 0) {
    return { ids, anchorBl, visible: 0, markerBl: 0, paddingBl: 0, dropBl: 0 };
  }
  const layout = attachmentStripLayout(ids, availableBl / tileBl, TABLE_MARKER_WIDTH_PROP);
  const visible = layout.visibleCount;
  const markerBl = Math.min(layout.markerBl * tileBl, Math.max(0, availableBl - visible * tileBl));
  return {
    ids, anchorBl, visible, markerBl, paddingBl: visible * tileBl + markerBl,
    dropBl: calcSpatialAttachmentStripWidthPx(availableBl, tileBl, visible),
  };
}

// Table strips contain only real unnamed attachments. Measure by count so rows being
// created (whose items are not in itemState yet) wrap exactly like live rows.
export function tableStripLayout(item: Item, widthBl: number, tileBl: number, count: number, hiddenWidthBl: number) {
  // Leave one block for the icon and two for the title before allocating whole tiles.
  // On narrow columns let the two overflow controls share what remains.
  const width = Math.max(0, widthBl - tileBl * tableControlCount(item, true));
  const markerSpace = tileBl * TABLE_MARKER_WIDTH_PROP;
  const desired = hiddenWidthBl + (count ? markerSpace : 0);
  const budget = width - Math.min(width / 2, 1);
  const markerScale = desired > budget ? budget / desired : 1;
  const hiddenBl = hiddenWidthBl * markerScale;
  const markerBl = markerSpace * markerScale;
  const anchorBl = width - hiddenBl;
  const availableBl = Math.min(anchorBl, Math.max(markerBl, anchorBl - 3));
  const fits = count * tileBl <= availableBl + 1e-6;
  const visible = fits ? count : Math.max(0, Math.floor((availableBl - markerBl) / tileBl + 1e-6));
  const occupiedBl = visible * tileBl + (fits ? 0 : markerBl);
  return {
    anchorBl, visible, markerBl, paddingBl: hiddenBl + occupiedBl, textRightBl: anchorBl - occupiedBl,
    dropBl: calcSpatialAttachmentStripWidthPx(availableBl, tileBl, visible),
  };
}

function wrappedRowHeightBl(
  container: TabularContainerItem,
  widthBl: number,
  item: Item,
  displayItem: Item,
  indentBl: number,
  mapping: TableRow | null,
  attachmentDisplayItemAt: (id: string) => Item | null,
  tileBl = 1,
): number {
  let heightBl = 1;
  const columns = tabularColumnLayouts(container, widthBl);
  const marker = hiddenAttachmentsWidthBl(mapping?.overflow.length ?? 0);
  if (isNote(displayItem)) {
    const firstColumnWidthBl = columns.length == 0 ? widthBl : columns[0].endBl - columns[0].startBl;
    const hasLinkMarking = isLink(item) && linkHasTriangle(asLinkItem(item));
    const width = firstColumnWidthBl - indentBl;
    const strip = tableStripLayout(displayItem, width, tileBl, mapping?.inline.length ?? 0, columns.length <= 1 ? marker : 0);
    heightBl = NoteFns.calcTableCellHeightBl(asNoteItem(displayItem), Math.max(0, width - strip.paddingBl), false, hasLinkMarking, tileBl);
  }
  for (const cell of columns.slice(1)) {
    const placement = mapping?.cells[cell.index];
    if (placement?.kind != "attachment") { continue; }
    const attachmentDisplayItem = attachmentDisplayItemAt(placement.id);
    if (attachmentDisplayItem == null || !isNote(attachmentDisplayItem)) { continue; }
    // The text stops short of the attachments of the cell's item, drawn along its top right.
    const cellWidthBl = Math.max(0, cell.endBl - cell.startBl - (cell.isLast ? marker : 0));
    const strip = tableCellStripLayout(attachmentDisplayItem, cellWidthBl, tileBl);
    const textWidthBl = cellWidthBl - strip.paddingBl;
    heightBl = Math.max(heightBl, NoteFns.calcTableCellHeightBl(asNoteItem(attachmentDisplayItem), textWidthBl, true, false, tileBl));
  }
  return Math.min(heightBl, TABLE_WRAPPED_ROW_MAX_HEIGHT_BL);
}

/**
 * Walk the same expanded row tree for rendering, navigation, and insertion. Return false to stop early, in which case
 * the returned extent covers only the rows walked. widthBl is the width of the table, which the height of its rows
 * can depend on.
 * indexInParent is an index into the unfiltered computed_children, even when a row is skipped.
 */
export function walkTabularRows(
  store: StoreContextModel,
  container: TabularContainerItem,
  containerPath: VisualElementPath,
  widthBl: number,
  onRow: (row: TabularVisibleRowInfo) => boolean | void,
  tileBl = 1,
): TabularRowsExtent {
  const rowHeightBl = createTabularRowHeightFn(store, container, widthBl, tileBl);
  const iterIndices = [0];
  const iterContainers: Array<ContainerItem> = [container];
  let rowIdx = 0;
  let offsetBl = 0;
  // Like an item dragged out of a table, a moving direct child has no row until it is dropped: it is
  // drawn under the pointer instead. This includes an item dragged out of an attachment cell, which
  // is parented here during the move - showing it would add a row (or shift sorted rows).
  // The same goes for the rest of a group moving with it.
  const movingItem = getMovingTreeItemInParentMaybe(container.id);
  const movingIds = movingItem == null ? null : new Set(orderedGroupMoveItems(movingItem).map(item => item.id));

  // The rows of the items being dragged from this table are kept, empty, where they were when the move started: before
  // the row that followed them then, or at the end. Most have left it by now, since an item dragged from a table is put
  // in the table's page at once. They are not numbered, so row numbers (and so insertion targets) are as without them.
  const gapIds = moveSourceGapIds(container.id);
  const moveSourceGaps: TabularRowsExtent["moveSourceGaps"] = [];
  const gapsBeforeRow = new Map<string, Array<{ heightBl: number, indentBl: number }>>();
  let trailingGaps: Array<{ heightBl: number, indentBl: number }> = [];
  if (gapIds.size > 0) {
    const slots = MouseActionState.getMoveSourceSlots()!;
    for (let i = 0; i < slots.ids.length; ++i) {
      if (!gapIds.has(slots.ids[i])) {
        if (trailingGaps.length > 0) { gapsBeforeRow.set(slots.ids[i], trailingGaps); }
        trailingGaps = [];
        continue;
      }
      trailingGaps.push(slots.tabularRows?.[i] ?? { heightBl: 1, indentBl: 0 });
    }
  }
  const emitGaps = (gaps: Array<{ heightBl: number, indentBl: number }>) => {
    for (const gap of gaps) {
      moveSourceGaps.push({ offsetBl, heightBl: gap.heightBl, indentBl: gap.indentBl, cellBl: null });
      offsetBl += gap.heightBl;
    }
  };
  let stopped = false;
  // Named attachments lose their field while in transit. Locate each original cell by its holder
  // and field in this view, which may show the same row more than once or in another column order.
  const sourceCells = new Map<string, TabularColumnLayout>();
  if (MouseActionState.isAction(MouseAction.Moving) && !MouseActionState.getItemCopyMove() &&
      !MouseActionState.getLinkCreatedOnMoveStart()) {
    const sources = MouseActionState.getMoveRollback() ?? [];
    if (sources.some(entry => entry.field)) {
      const columns = tabularColumnLayouts(container, widthBl).slice(1);
      for (const entry of sources) {
        if (!entry.field) { continue; }
        const key = fieldKey(fieldName(entry.field));
        const cell = columns.find(column => fieldKey(fieldName(column.name)) == key);
        if (cell) { sourceCells.set(entry.parentId, cell); }
      }
    }
  }

  while (iterIndices.length > 0) {
    const depth = iterIndices.length - 1;
    const parentContainer = iterContainers[depth];
    const indexInParent = iterIndices[depth];
    if (indexInParent >= parentContainer.computed_children.length) {
      iterIndices.pop();
      iterContainers.pop();
      continue;
    }

    const itemId = parentContainer.computed_children[indexInParent];
    if ((depth == 0 && movingIds != null && movingIds.has(itemId)) || gapIds.has(itemId)) {
      iterIndices[depth] = indexInParent + 1;
      continue;
    }
    const gapsBefore = gapsBeforeRow.get(itemId);
    if (gapsBefore != null) {
      emitGaps(gapsBefore);
      gapsBeforeRow.delete(itemId);
    }
    const item = itemState.get(itemId);
    if (item == null) { panic(`walkTabularRows: row item '${itemId}' not found.`); }

    const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, item);
    const itemVeid = VeFns.veidFromItems(displayItem, linkItemMaybe);
    const path = VeFns.addVeidToPath(itemVeid, containerPath);
    const heightBl = rowHeightBl(item, displayItem, depth);
    const row: TabularVisibleRowInfo = {
      item,
      displayItem,
      parentContainer,
      indexInParent,
      rowIdx,
      offsetBl,
      heightBl,
      indentBl: depth,
      path,
    };
    const sourceAttachmentCell = sourceCells.get(displayItem.id);
    if (sourceAttachmentCell != null) {
      moveSourceGaps.push({
        offsetBl, heightBl, indentBl: 0,
        cellBl: { startBl: sourceAttachmentCell.startBl, endBl: sourceAttachmentCell.endBl },
      });
    }
    rowIdx += 1;
    offsetBl += heightBl;
    if (onRow(row) === false) { stopped = true; break; }

    iterIndices[depth] = indexInParent + 1;
    const expandable = isContainer(displayItem) && itemCanExpandInLineItem(displayItem);
    if (expandable && store.perVe.getIsExpanded(path)) {
      initiateLoadChildItemsMaybe(store, itemVeid);
      const childContainer = asContainerItem(displayItem);
      if (childContainer.computed_children.length > 0) {
        iterIndices.push(0);
        iterContainers.push(childContainer);
      }
    }
  }

  if (!stopped) {
    for (const gaps of gapsBeforeRow.values()) { emitGaps(gaps); }
    emitGaps(trailingGaps);
  }

  return { numRows: rowIdx, heightBl: offsetBl, moveSourceGaps };
}

/**
 * The outlines (see VisualElement.moveSourceOutlines) of the rows kept empty for the items being moved, relative to the
 * top of the first row.
 */
export function tabularMoveSourceOutlines(
  extent: TabularRowsExtent,
  widthBl: number,
  blockSizePx: Dimensions,
): Array<MoveSourceOutline> {
  return extent.moveSourceGaps.map(gap => ({
    boundsPx: {
      x: (gap.cellBl?.startBl ?? gap.indentBl) * blockSizePx.w,
      y: gap.offsetBl * blockSizePx.h,
      w: Math.max(0, (gap.cellBl?.endBl ?? widthBl) - (gap.cellBl?.startBl ?? gap.indentBl)) * blockSizePx.w,
      h: gap.heightBl * blockSizePx.h,
    },
    listPageRowBand: null,
    slotIndex: null,
  }));
}

/**
 * Where the line for an insertion at row boundary insertRow is drawn, in blocks from the top of the first row: on the
 * boundary, or where rows are kept empty there for the items being moved (see moveSourceGapIds), midway across them, as
 * list and document pages draw it. A drop there puts the items back.
 */
export function tabularInsertionLineOffsetBl(
  store: StoreContextModel,
  container: TabularContainerItem,
  containerPath: VisualElementPath,
  widthBl: number,
  insertRow: number,
  tileBl = 1,
): number {
  const rows: Array<TabularVisibleRowInfo> = [];
  const extent = walkTabularRows(store, container, containerPath, widthBl, row => { rows.push(row); }, tileBl);
  const idx = Math.max(0, Math.min(Math.floor(insertRow), rows.length));
  const aboveBl = idx > 0 ? rows[idx - 1].offsetBl + rows[idx - 1].heightBl : 0;
  const belowBl = idx < rows.length ? rows[idx].offsetBl : extent.heightBl;
  return (aboveBl + belowBl) / 2;
}

export function tabularVisibleRows(
  store: StoreContextModel,
  container: TabularContainerItem,
  containerPath: VisualElementPath,
  widthBl: number,
  tileBl = 1,
): Array<TabularVisibleRowInfo> {
  const rows: Array<TabularVisibleRowInfo> = [];
  walkTabularRows(store, container, containerPath, widthBl, row => { rows.push(row); }, tileBl);
  return rows;
}

export function tabularInsertionTarget(
  container: TabularContainerItem,
  rows: Array<TabularVisibleRowInfo>,
  insertRow: number,
): TabularInsertionTarget {
  const clampedInsertRow = Math.max(0, Math.min(Math.floor(insertRow), rows.length));
  if (clampedInsertRow >= rows.length) {
    const previousRow = rows[rows.length - 1] ?? null;
    if (previousRow != null && previousRow.parentContainer.id != container.id) {
      return {
        parentContainer: previousRow.parentContainer,
        insertIndex: previousRow.indexInParent + 1,
      };
    }
    return { parentContainer: container, insertIndex: container.computed_children.length };
  }
  const nextRow = rows[clampedInsertRow];
  // The position directly below the last row of an expanded container is also the position after that row in its
  // container. Where the row below is in a sorted container, a position there has no meaning, so prefer the expanded
  // container (as list pages do, see PageFns.listPageInsertionTarget).
  const previousRow = clampedInsertRow > 0 ? rows[clampedInsertRow - 1] : null;
  if (previousRow != null &&
    !itemState.childrenAreInOrderingOrder(nextRow.parentContainer.id) &&
    previousRow.parentContainer.id != nextRow.parentContainer.id &&
    previousRow.displayItem.id != nextRow.parentContainer.id) {
    return { parentContainer: previousRow.parentContainer, insertIndex: previousRow.indexInParent + 1 };
  }
  return { parentContainer: nextRow.parentContainer, insertIndex: nextRow.indexInParent };
}

/**
 * The vertical extent of the rows of the expanded container a row inserted at insertRow would go in: the container's
 * own row and those of its (possibly nested) children. Null if it would go in container itself, which has no row.
 */
export function tabularInsertionContainerRowsSpanBl(
  container: TabularContainerItem,
  rows: Array<TabularVisibleRowInfo>,
  insertRow: number,
): { offsetBl: number, heightBl: number } | null {
  const target = tabularInsertionTarget(container, rows, insertRow);
  if (target.parentContainer.id == container.id) { return null; }
  const clampedInsertRow = Math.max(0, Math.min(Math.floor(insertRow), rows.length));
  // A row of a child of the target container next to the insertion point. The same container can be expanded in more
  // than one place (via links), so its rows must be found from there.
  const childRowIdx = rows[clampedInsertRow]?.parentContainer.id == target.parentContainer.id
    ? clampedInsertRow
    : clampedInsertRow - 1;
  const childIndentBl = rows[childRowIdx].indentBl;
  let containerRowIdx = childRowIdx;
  while (containerRowIdx > 0 && rows[containerRowIdx].indentBl >= childIndentBl) { containerRowIdx -= 1; }
  const containerRow = rows[containerRowIdx];
  let lastRowIdx = childRowIdx;
  while (lastRowIdx + 1 < rows.length && rows[lastRowIdx + 1].indentBl > containerRow.indentBl) { lastRowIdx += 1; }
  const lastRow = rows[lastRowIdx];
  return { offsetBl: containerRow.offsetBl, heightBl: lastRow.offsetBl + lastRow.heightBl - containerRow.offsetBl };
}

export function tabularRowsHeightBl(rows: Array<TabularVisibleRowInfo>): number {
  const last = rows[rows.length - 1];
  return last == null ? 0 : last.offsetBl + last.heightBl;
}

/** The vertical extent of row idx. idx == rows.length is the one block position after the last row. */
export function tabularRowSpanBl(rows: Array<TabularVisibleRowInfo>, idx: number): { offsetBl: number, heightBl: number } {
  const row = rows[idx];
  if (row != null) { return { offsetBl: row.offsetBl, heightBl: row.heightBl }; }
  return { offsetBl: tabularRowsHeightBl(rows), heightBl: 1 };
}

/** The index of the row containing offsetBl, clamped to 0..rows.length (rows.length is below the last row). */
export function tabularRowIndexAtOffsetBl(rows: Array<TabularVisibleRowInfo>, offsetBl: number): number {
  let lo = 0;
  let hi = rows.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (rows[mid].offsetBl + rows[mid].heightBl <= offsetBl) { lo = mid + 1; } else { hi = mid; }
  }
  return lo;
}

/** The row boundary nearest offsetBl, as the index of the row below it (0..rows.length). */
export function tabularRowBoundaryNearestOffsetBl(rows: Array<TabularVisibleRowInfo>, offsetBl: number): number {
  const idx = tabularRowIndexAtOffsetBl(rows, offsetBl);
  if (idx >= rows.length) { return rows.length; }
  const row = rows[idx];
  return offsetBl < row.offsetBl + row.heightBl / 2 ? idx : idx + 1;
}

export interface TabularColumnLayout {
  index: number;
  name: string;
  startBl: number;
  endBl: number;
  isLast: boolean;
}

/** Resolve visible columns against the displayed width; the final column fills the remaining space. */
export function tabularColumnLayouts(tabular: TabularMixin, widthBl: number): Array<TabularColumnLayout> {
  const columns: Array<TabularColumnLayout> = [];
  const count = Math.min(tabular.numberOfVisibleColumns, tabular.tableColumns.length);
  let startBl = 0;
  for (let index = 0; index < count && startBl < widthBl; ++index) {
    const column = tabular.tableColumns[index];
    const configuredEndBl = startBl + column.widthGr / GRID_SIZE;
    const isLast = index == count - 1 || configuredEndBl >= widthBl;
    columns.push({
      index,
      name: column.name,
      startBl,
      endBl: isLast ? widthBl : configuredEndBl,
      isLast,
    });
    if (isLast) { break; }
    startBl = configuredEndBl;
  }
  return columns;
}

export function tabularAttachmentAt(table: TabularMixin, row: TabularVisibleRowInfo, column: number): Item | null {
  if (!isAttachmentsItem(row.displayItem)) { return null; }
  const cell = tabularRow(table, row.item, asAttachmentsItem(row.displayItem)).cells[column];
  return cell?.kind == "attachment" ? itemState.get(cell.id) : null;
}

export function tabularColumnWidthBl(tabular: TabularMixin, widthBl: number, index: number): number {
  const count = Math.min(tabular.numberOfVisibleColumns, tabular.tableColumns.length);
  if (index >= count - 1) {
    let precedingWidthBl = 0;
    for (let i = 0; i < count - 1; ++i) {
      precedingWidthBl += tabular.tableColumns[i].widthGr / GRID_SIZE;
    }
    return Math.max(1, widthBl - precedingWidthBl);
  }
  return tabular.tableColumns[index].widthGr / GRID_SIZE;
}

export function tabularColumnAlign(tabular: TabularMixin, index: number): TableColumnAlign | null {
  return tabular.tableColumns[index]?.align ?? null;
}

export function tabularColumnAtBl(tabular: TabularMixin, widthBl: number, xBl: number): number {
  const columns = tabularColumnLayouts(tabular, widthBl);
  if (columns.length == 0) { return -1; }
  return columns.find(column => xBl < column.endBl)?.index ?? columns[columns.length - 1].index;
}

export function tabularColumnHitboxes(
  tabular: TabularMixin,
  widthPx: number,
  heightPx: number,
  blockSizePx: Dimensions,
  headerTopPx: number,
  headerHeightPx: number,
  showHeader: boolean,
): { resize: Array<Hitbox>; header: Array<Hitbox> } {
  const resize: Array<Hitbox> = [];
  const header: Array<Hitbox> = [];
  const widthBl = widthPx / blockSizePx.w;
  for (const column of tabularColumnLayouts(tabular, widthBl)) {
    const startXPx = column.startBl * blockSizePx.w - RESIZE_BOX_SIZE_PX / 2;
    const endXPx = column.isLast ? widthPx : column.endBl * blockSizePx.w - RESIZE_BOX_SIZE_PX / 2;
    if (!column.isLast) {
      resize.push(HitboxFns.create(
        HitboxFlags.HorizontalResize,
        { x: endXPx, y: headerTopPx, w: RESIZE_BOX_SIZE_PX, h: heightPx - headerTopPx },
        HitboxFns.createMeta({ colNum: column.index }),
      ));
    }
    if (showHeader) {
      const meta = HitboxFns.createMeta({ colNum: column.index, startBl: column.startBl, endBl: column.endBl });
      // Track hover across the heading so the chevrons appear on table pages.
      // Only the rightmost block opens the menu.
      header.push(HitboxFns.create(
        column.index == 0 ? HitboxFlags.Click | HitboxFlags.ContentEditable : HitboxFlags.TableFieldHeading,
        { x: startXPx, y: headerTopPx, w: endXPx - startXPx, h: headerHeightPx }, meta,
      ));
      const menuStart = Math.max(column.startBl, column.endBl - 1) * blockSizePx.w;
      header.push(HitboxFns.create(
        HitboxFlags.TableColumnContextMenu,
        { x: menuStart, y: headerTopPx, w: column.endBl * blockSizePx.w - menuStart, h: headerHeightPx }, meta,
      ));
    }
  }
  return { resize, header };
}

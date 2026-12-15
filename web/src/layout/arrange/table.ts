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

import { recoverWithFullArrange } from ".";
import { GRID_SIZE, LINE_HEIGHT_PX, MIN_DETAILED_CHILD_SCALE } from "../../constants";
import { isPage } from "../../items/page-item";
import { asAttachmentsItem, isAttachmentsItem } from "../../items/base/attachments-item";
import { isContainer } from "../../items/base/container-item";
import { itemCanExpandInLineItem } from "../../items/base/flags-item";
import { Item, uniqueEmptyItem } from "../../items/base/item";
import { tabularRow } from "../../items/base/tabular-item";
import { ItemFns } from "../../items/base/item-polymorphism";
import { isComposite } from "../../items/composite-item";
import { LinkItem, StandInItem } from "../../items/link-item";
import { isNote } from "../../items/note-item";
import { TableItem, asTableItem, tableHeaderHeightBl } from "../../items/table-item";
import { itemState } from "../../store/ItemState";
import { StoreContextModel } from "../../store/StoreProvider";
import { BoundingBox, Dimensions, EMPTY_BOUNDING_BOX, cloneBoundingBox, getBoundingBoxSize, zeroBoundingBoxTopLeft } from "../../util/geometry";
import { VisualElementSignal } from "../../util/signals";
import { itemCanEditChildren } from "../../items/base/capabilities-item";
import { HitboxFlags, HitboxFns } from "../hitbox";
import { ItemGeometry } from "../item-geometry";
import { initiateLoadChildItemsMaybe } from "../load";
import { RelationshipToParent } from "../relationship-to-parent";
import { TabularContainerItem, TabularRowsExtent, hiddenAttachmentsWidthBl, tableControlCount, tableStripLayout, tabularColumnAlign, tabularColumnLayouts, tabularMoveSourceOutlines, walkTabularRows } from "../tabular";

import { VesCache } from "../ves-cache";
import { VeFns, Veid, VisualElement, VisualElementFlags, VisualElementPath, VisualElementRelationships, VisualElementSpec, isTableView } from "../visual-element";

import { PlannedAttachments, arrangeItemAttachments, attachmentsStripWidthBl, planLineAttachments } from "./attachments";
import { ArrangeItemFlags, arrangedItemIsInOverlaySelection, getCommonVisualElementFlags } from "./item";
import { getVePropertiesForItem } from "./util";


export const arrangeTable = (
  store: StoreContextModel,
  parentPath: VisualElementPath,
  displayItem_Table: TableItem,
  linkItemMaybe_Table: StandInItem | null,
  actualLinkItemMaybe_Table: StandInItem | null,
  tableGeometry: ItemGeometry,
  flags: ArrangeItemFlags,
  widthBlOverride?: number): VisualElementSignal => {

  let sizeBl = linkItemMaybe_Table
    ? { w: linkItemMaybe_Table!.spatialWidthGr / GRID_SIZE, h: linkItemMaybe_Table!.spatialHeightGr / GRID_SIZE }
    : { w: displayItem_Table.spatialWidthGr / GRID_SIZE, h: displayItem_Table.spatialHeightGr / GRID_SIZE };

  const blockSizePx = widthBlOverride
    ? { w: tableGeometry.boundsPx.w / widthBlOverride, h: tableGeometry.blockSizePx.h }
    : tableGeometry.blockSizePx;

  if (widthBlOverride) {
    sizeBl.w = widthBlOverride;
  }

  const tableVePath = VeFns.addVeidToPath(VeFns.veidFromItems(displayItem_Table, linkItemMaybe_Table), parentPath);

  const highlightedPath = store.find.highlightedPath.get();
  const isTableHighlighted = highlightedPath !== null && highlightedPath === tableVePath;

  const isSelectionHighlighted = arrangedItemIsInOverlaySelection(store, VeFns.veidFromItems(displayItem_Table, actualLinkItemMaybe_Table), linkItemMaybe_Table);

  const tableSpec: VisualElementSpec = {
    displayItem: displayItem_Table,
    linkItemMaybe: linkItemMaybe_Table,
    actualLinkItemMaybe: actualLinkItemMaybe_Table,
    flags: VisualElementFlags.Detailed |
      VisualElementFlags.ShowChildren |
      getCommonVisualElementFlags(flags) |
      (isTableHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None) |
      (isSelectionHighlighted ? VisualElementFlags.SelectionHighlighted : VisualElementFlags.None),
    _arrangeFlags_useForPartialRearrangeOnly: flags,
    boundsPx: tableGeometry.boundsPx,
    viewportBoundsPx: tableGeometry.viewportBoundsPx!,
    hitboxes: tableGeometry.hitboxes,
    blockSizePx,
    tableWidthBl: sizeBl.w,
    row: tableGeometry.row,
    col: tableGeometry.col,
    attachmentBlockSizePx: tableGeometry.attachmentBlockSizePx ?? null,
    attachmentAnchorRightPx: tableGeometry.attachmentAnchorRightPx ?? null,
    parentPath,
  };

  const [windowState, rowsExtent] = arrangeTabularChildren(
    store, displayItem_Table, linkItemMaybe_Table, tableGeometry, tableVePath, flags, sizeBl, blockSizePx,
    tableHeaderHeightBl(displayItem_Table));

  const childAreaBoundsPx = zeroBoundingBoxTopLeft(cloneBoundingBox(tableGeometry.viewportBoundsPx)!);
  childAreaBoundsPx.h = rowsExtent.heightBl * blockSizePx.h;
  tableSpec.childAreaBoundsPx = childAreaBoundsPx;
  tableSpec.moveSourceOutlines = tabularMoveSourceOutlines(rowsExtent, sizeBl.w, blockSizePx);

  const parentItemSizeBl = ItemFns.calcSpatialDimensionsBl(linkItemMaybe_Table == null ? displayItem_Table : linkItemMaybe_Table);
  const attachments = arrangeItemAttachments(store, displayItem_Table.computed_attachments, parentItemSizeBl, tableGeometry.boundsPx, tableVePath, tableGeometry.attachmentBlockSizePx, tableGeometry.attachmentAnchorRightPx);

  const tableRelationships: VisualElementRelationships = {
    childrenVes: windowState.childrenVes,
    attachmentsPaths: attachments.paths,
  };
  tableSpec.attachmentsOverflowMarkerPx = attachments.overflowMarkerPx;

  const tableVisualElementSignal = VesCache.arrange.writeVisualElementSignal(tableSpec, tableRelationships, tableVePath);
  persistTableRenderWindowRows(tableVePath, windowState);

  return tableVisualElementSignal;
}


export function arrangeTabularChildren(
  store: StoreContextModel,
  displayItem_table: TabularContainerItem,
  linkItemMaybe_table: StandInItem | null,
  tableGeometry: ItemGeometry,
  tableVePath: VisualElementPath,
  flags: ArrangeItemFlags,
  sizeBl: Dimensions,
  blockSizePx: Dimensions,
  headerHeightBl: number): [TableRenderWindowState, TabularRowsExtent] {

  const scrollYPos = store.perItem.getTableScrollYPos(VeFns.veidFromItems(displayItem_table, linkItemMaybe_table));
  // A page viewport can contain a fractional block; keep the render window integral.
  const numVisibleBlocks = Math.max(0, Math.ceil(sizeBl.h - headerHeightBl));
  const outCount = numVisibleBlocks + 1;

  // outIdx:          there are a fixed number of visual elements (outCount) created, generally less than the number of
  //                  rows in the table child area, arranged in a circular buffer. outIdx is the index into this buffer.
  //                  Rows are at least one block high, so outCount consecutive rows starting from the first visible
  //                  one always cover the viewport.
  // rowIdx:          there is a fixed total number of rows logically present in the table child area (in turn
  //                  determining the inner div height). this is the index into that.

  const windowPlans = buildTableWindowPlans(
    store,
    displayItem_table,
    tableVePath,
    Math.floor(scrollYPos),
    outCount,
    true,
    flags,
    sizeBl,
    blockSizePx,
    getBoundingBoxSize(tableGeometry.boundsPx),
  );
  return [materializeTableWindowPlans(windowPlans), windowPlans.extent];
}


type TableRenderPlan = {
  spec: VisualElementSpec,
  relationships: VisualElementRelationships,
  path: VisualElementPath,
};

type TableCellRenderPlan = TableRenderPlan & {
  attachments: Array<TableRenderPlan>,
};

type TableRowRenderPlan = TableRenderPlan & {
  attachments: Array<TableCellRenderPlan>,
};

type TableWindowSlotPlan =
  | { kind: "row", rowIdx: number, outIdx: number, rowPlan: TableRowRenderPlan }
  | { kind: "filler", rowIdx: number, outIdx: number, fillerPlan: TableRenderPlan };

type TableWindowPlanResult = {
  extent: TabularRowsExtent,
  slots: Array<TableWindowSlotPlan>,
  firstItemIdx: number,
  lastItemIdx: number,
};

type TableRenderWindowState = {
  childrenVes: Array<VisualElementSignal>,
  rowSlots: Array<number>,
};

function createTableRenderWindowState(
  childrenVes: Array<VisualElementSignal>,
  rowSlots: Array<number>,
): TableRenderWindowState {
  return {
    childrenVes,
    rowSlots,
  };
}

function createEmptyTableRenderWindowState(): TableRenderWindowState {
  return createTableRenderWindowState([], []);
}

function getTableRenderWindowChild(
  state: TableRenderWindowState,
  outIdx: number,
): VisualElementSignal | undefined {
  return state.childrenVes[outIdx];
}

function getTableRenderWindowRow(
  state: TableRenderWindowState,
  outIdx: number,
): number | undefined {
  return state.rowSlots[outIdx];
}

function setTableRenderWindowSlot(
  state: TableRenderWindowState,
  outIdx: number,
  rowIdx: number,
  childVe: VisualElementSignal,
) {
  state.childrenVes[outIdx] = childVe;
  state.rowSlots[outIdx] = rowIdx;
}

function snapshotTableRenderWindowRows(state: TableRenderWindowState): Array<number> {
  return [...state.rowSlots];
}

function snapshotTableRenderWindowChildren(state: TableRenderWindowState): Array<object> {
  return Array.from({ length: state.childrenVes.length }, (_, outIdx) => {
    const childSignal = state.childrenVes[outIdx];
    if (!childSignal) {
      return { outIdx, exists: false };
    }
    try {
      const childVe = childSignal.get();
      return {
        outIdx,
        exists: true,
        path: VeFns.veToPath(childVe),
        itemId: childVe.displayItem.id,
        parentPath: childVe.parentPath,
        row: childVe.row,
        col: childVe.col,
        flags: childVe.flags,
      };
    } catch (e: any) {
      return { outIdx, exists: true, readError: e?.message ?? String(e) };
    }
  });
}

function recordTableDebugEvent(label: string, details: object) {
  const event = {
    label,
    timestamp: new Date().toISOString(),
    ...details,
  };

  if (typeof window !== "undefined") {
    const debugWindow = window as any;
    if (!Array.isArray(debugWindow.__infumapTableDebugEvents)) {
      debugWindow.__infumapTableDebugEvents = [];
    }
    debugWindow.__infumapTableDebugEvents.push(event);
    if (debugWindow.__infumapTableDebugEvents.length > 25) {
      debugWindow.__infumapTableDebugEvents.shift();
    }
  }

  console.error(`[TABLE_DEBUG] ${label}:`, event);
  try {
    console.error(`[TABLE_DEBUG_JSON] ${label}: ${JSON.stringify(event)}`);
  } catch (_e) {
    console.error(`[TABLE_DEBUG_JSON] ${label}: <failed to stringify>`);
  }
}

function persistTableRenderWindowRows(tableVePath: VisualElementPath, state: TableRenderWindowState) {
  VesCache.table.setRenderRows(tableVePath, state.rowSlots);
}

function logTableRenderWindowInconsistencies(
  tableVePath: VisualElementPath,
  tableId: string,
  scrollYPos: number,
  prevScrollYPos: number,
  firstItemIdx: number,
  lastItemIdx: number,
  outCount: number,
  windowState: TableRenderWindowState,
  debugRowMapping: Map<number, { rowIdx: number, itemId: string, outIdx: number }>,
) {
  let hasInconsistency = false;
  const finalDebugInfo = {
    tableVePath,
    tableId,
    scrollYPos,
    prevScrollYPos,
    firstItemIdx,
    lastItemIdx,
    outCount,
    childrenVesLength: windowState.childrenVes.length,
    tableVesRowsSnapshot: snapshotTableRenderWindowRows(windowState),
    childrenSnapshot: snapshotTableRenderWindowChildren(windowState),
    debugRowMapping: Array.from(debugRowMapping.entries()),
    inconsistencies: [] as any[],
  };

  for (let i = 0; i < outCount; i++) {
    const mappingInfo = debugRowMapping.get(i);
    const vesRowValue = getTableRenderWindowRow(windowState, i);

    if (mappingInfo && mappingInfo.rowIdx !== vesRowValue) {
      hasInconsistency = true;
      finalDebugInfo.inconsistencies.push({
        outIdx: i,
        mappedRowIdx: mappingInfo.rowIdx,
        vesRowValue: vesRowValue,
        itemId: mappingInfo.itemId,
      });
    }

    const childVe = getTableRenderWindowChild(windowState, i)?.get();
    if (childVe && childVe.row !== vesRowValue) {
      hasInconsistency = true;
      finalDebugInfo.inconsistencies.push({
        outIdx: i,
        expectedRow: vesRowValue,
        actualVeRow: childVe.row,
        veItemId: childVe.displayItem.id,
        type: "ve_row_mismatch",
      });
    }
  }

  if (hasInconsistency) {
    recordTableDebugEvent("Inconsistencies detected in final table arrangement", finalDebugInfo);
  }
}


function buildTableWindowPlans(
  store: StoreContextModel,
  displayItem_table: TabularContainerItem,
  tableVePath: VisualElementPath,
  firstVisibleBl: number,
  outCount: number,
  computeTotalRows: boolean,
  flags: ArrangeItemFlags,
  sizeBl: Dimensions,
  blockSizePx: Dimensions,
  tableDimensionsPx: Dimensions): TableWindowPlanResult {

  const slots: Array<TableWindowSlotPlan> = [];
  // The window is the outCount rows starting from the row containing firstVisibleBl.
  let firstItemIdx: number | null = null;
  const extent = walkTabularRows(store, displayItem_table, tableVePath, sizeBl.w, row => {
    const { item, rowIdx, offsetBl, heightBl, indentBl } = row;
    if (firstItemIdx == null) {
      if (offsetBl + heightBl <= firstVisibleBl) { return true; }
      firstItemIdx = rowIdx;
    }
    const lastItemIdx = firstItemIdx + outCount - 1;
    if (rowIdx <= lastItemIdx) {
      const outIdx = rowIdx % outCount;
      const rowPlan = buildTableRowRenderPlan(
        store, item, displayItem_table, tableVePath, flags, rowIdx, offsetBl, heightBl, sizeBl, blockSizePx, indentBl, tableDimensionsPx);
      slots.push({ kind: "row", rowIdx, outIdx, rowPlan });
    }
    return computeTotalRows || rowIdx < lastItemIdx;
  }, blockSizePx.h / blockSizePx.w);
  // Scrolled past the last row: the window is all fillers.
  if (firstItemIdx == null) { firstItemIdx = extent.numRows; }
  const lastItemIdx = firstItemIdx + outCount - 1;
  if (displayItem_table.computed_children.length > 0) {
    for (let rowIdx = extent.numRows; rowIdx <= lastItemIdx; ++rowIdx) {
      const outIdx = rowIdx % outCount;
      const fillerPlan = buildFillerRowPlan(displayItem_table, tableVePath, rowIdx);
      slots.push({ kind: "filler", rowIdx, outIdx, fillerPlan });
    }
  }

  return {
    extent,
    slots,
    firstItemIdx,
    lastItemIdx,
  };
}


function materializeTableWindowPlans(windowPlans: TableWindowPlanResult): TableRenderWindowState {
  const windowState = createEmptyTableRenderWindowState();

  for (let i = 0; i < windowPlans.slots.length; ++i) {
    const slot = windowPlans.slots[i];
    if (slot.kind === "row") {
      setTableRenderWindowSlot(windowState, slot.outIdx, slot.rowIdx, materializeTableRowPlan(slot.rowPlan, null));
    } else {
      setTableRenderWindowSlot(windowState, slot.outIdx, slot.rowIdx, materializeTableRenderPlan(slot.fillerPlan));
    }
  }

  return windowState;
}


function buildFillerRowPlan(
  di_Table: TabularContainerItem,
  tableVePath: VisualElementPath,
  rowIdx: number,
): TableRenderPlan {
  const uniqueNoneItem = uniqueEmptyItem();
  const spec: VisualElementSpec = {
    displayItem: uniqueNoneItem,
    boundsPx: EMPTY_BOUNDING_BOX,
    flags: VisualElementFlags.LineItem | VisualElementFlags.InsideTable,
    parentPath: tableVePath,
    row: rowIdx,
    col: 0,
  };
  const relationships: VisualElementRelationships = {};
  uniqueNoneItem.parentId = di_Table.id;
  uniqueNoneItem.relationshipToParent = RelationshipToParent.Child;
  const path = VeFns.addVeidToPath(VeFns.veidFromItems(uniqueNoneItem, null), tableVePath);
  return { spec, relationships, path };
}


function applyTableWindowPlansAfterScroll(
  store: StoreContextModel,
  tableVePath: VisualElementPath,
  windowState: TableRenderWindowState,
  windowPlans: TableWindowPlanResult,
  debugRowMapping: Map<number, { rowIdx: number, itemId: string, outIdx: number }>): boolean {

  for (let i = 0; i < windowPlans.slots.length; ++i) {
    const slot = windowPlans.slots[i];
    const outIdx = slot.outIdx;
    const rowIdx = slot.rowIdx;

    if (getTableRenderWindowRow(windowState, outIdx) != rowIdx) {
      if (slot.kind === "row") {
        const vesToOverwrite = getTableRenderWindowChild(windowState, outIdx);

        const existingVe = vesToOverwrite?.get();
        const existingPath = existingVe ? VeFns.veToPath(existingVe) : null;

        if (existingPath && !existingPath.includes(tableVePath)) {
          console.debug("rearrangeTableAfterScroll: stale VE signal detected, resorting to fullArrange.");
          recordTableDebugEvent("stale VE signal detected", {
            tableVePath,
            outIdx,
            rowIdx,
            itemId: slot.rowPlan.spec.displayItem.id,
            existingPath,
            newPath: slot.rowPlan.path,
            tableVesRows: snapshotTableRenderWindowRows(windowState),
            childrenSnapshot: snapshotTableRenderWindowChildren(windowState),
            debugRowMapping: Array.from(debugRowMapping.entries()),
          });
          recoverWithFullArrange(store, "table-scroll-stale-row-signal");
          return false;
        }

        const newPath = slot.rowPlan.path;

        try {
          const nextRowVe = materializeTableRowPlan(slot.rowPlan, vesToOverwrite ?? null);
          setTableRenderWindowSlot(windowState, outIdx, rowIdx, nextRowVe);

          debugRowMapping.set(outIdx, { rowIdx: rowIdx, itemId: slot.rowPlan.spec.displayItem.id, outIdx: outIdx });

        } catch (e: any) {
          recordTableDebugEvent("createRow failed", {
            tableVePath: tableVePath,
            rowIdx: rowIdx,
            outIdx: outIdx,
            itemId: slot.rowPlan.spec.displayItem.id,
            error: e.message,
            errorStack: e.stack,
            existingPath: existingPath,
            newPath: newPath,
            vesToOverwriteExists: !!vesToOverwrite,
            existingVeExists: !!existingVe,
            tableVesRows: snapshotTableRenderWindowRows(windowState),
            childrenVesLength: windowState.childrenVes.length,
            childrenSnapshot: snapshotTableRenderWindowChildren(windowState),
            debugRowMapping: Array.from(debugRowMapping.entries()),
          });
          console.debug("rearrangeTableAfterScroll.createRow failed, resorting to fullArrange.");
          store.overlay.setTextEditInfo(store.history, null);
          recoverWithFullArrange(store, "table-scroll-create-row-failed");
          return false;
        }
      } else {
        const vesToOverwrite = getTableRenderWindowChild(windowState, outIdx);
        const existingVe = vesToOverwrite?.get();
        const existingPath = existingVe ? VeFns.veToPath(existingVe) : null;

        if (existingPath && !existingPath.includes(tableVePath)) {
          console.debug("rearrangeTableAfterScroll: stale filler VE signal detected, resorting to fullArrange.");
          recordTableDebugEvent("stale filler VE signal detected", {
            tableVePath,
            outIdx,
            rowIdx,
            existingPath,
            newPath: slot.fillerPlan.path,
            tableVesRows: snapshotTableRenderWindowRows(windowState),
            childrenSnapshot: snapshotTableRenderWindowChildren(windowState),
            debugRowMapping: Array.from(debugRowMapping.entries()),
          });
          recoverWithFullArrange(store, "table-scroll-stale-filler-signal");
          return false;
        }

        if (!vesToOverwrite) {
          recordTableDebugEvent("missing filler VE signal", {
            tableVePath,
            outIdx,
            rowIdx,
            newPath: slot.fillerPlan.path,
            tableVesRows: snapshotTableRenderWindowRows(windowState),
            childrenVesLength: windowState.childrenVes.length,
            childrenSnapshot: snapshotTableRenderWindowChildren(windowState),
            debugRowMapping: Array.from(debugRowMapping.entries()),
          });
          recoverWithFullArrange(store, "table-scroll-missing-filler-signal");
          return false;
        }

        try {
          const nextFillerVe = materializeTableRenderPlanAfterScroll(slot.fillerPlan, vesToOverwrite);
          setTableRenderWindowSlot(windowState, outIdx, rowIdx, nextFillerVe);
        } catch (e: any) {
          recordTableDebugEvent("createFiller failed", {
            tableVePath,
            rowIdx,
            outIdx,
            error: e?.message ?? String(e),
            errorStack: e?.stack,
            existingPath,
            newPath: slot.fillerPlan.path,
            tableVesRows: snapshotTableRenderWindowRows(windowState),
            childrenVesLength: windowState.childrenVes.length,
            childrenSnapshot: snapshotTableRenderWindowChildren(windowState),
            debugRowMapping: Array.from(debugRowMapping.entries()),
          });
          console.debug("rearrangeTableAfterScroll.createFiller failed, resorting to fullArrange.");
          store.overlay.setTextEditInfo(store.history, null);
          recoverWithFullArrange(store, "table-scroll-create-filler-failed");
          return false;
        }
      }
    } else if (slot.kind === "row") {
      debugRowMapping.set(outIdx, { rowIdx: rowIdx, itemId: slot.rowPlan.spec.displayItem.id, outIdx: outIdx });
    }
  }

  return true;
}


export function rearrangeTableAfterScroll(store: StoreContextModel, parentPath: VisualElementPath, tableVeid: Veid, prevScrollYPos: number) {
  if (VesCache.arrange.isInProgress()) { return; }
  if (store.anItemIsMoving.get()) {
    recoverWithFullArrange(store, "table-scroll-while-moving");
    return;
  }

  let needToRearrange = () => {
    const scrollYPos = store.perItem.getTableScrollYPos(tableVeid);
    if (Math.floor(prevScrollYPos) != Math.floor(scrollYPos)) { return true; }
    return false;
  };
  if (!needToRearrange()) { return; }

  const tableVePath = VeFns.addVeidToPath(tableVeid, parentPath);
  const tableVe = VesCache.current.readNode(tableVePath)!;
  if (!isTableView(tableVe)) { return; }
  const displayItem_table = tableVe.displayItem as TabularContainerItem;
  const windowState = createTableRenderWindowState(
    VesCache.render.getChildren(tableVePath)(),
    VesCache.table.getRenderRows(tableVePath) ?? [],
  );
  if (windowState.rowSlots.length != windowState.childrenVes.length) {
    // TODO (LOW): should really implement logic such that this never happens. This is lazy.
    console.debug("rearrangeTableAfterScroll: invalid tableVesRows, resorting to fullArrange.");
    recordTableDebugEvent("Invalid state detected", {
      tableVePath: tableVePath,
      tableVesRows: windowState.rowSlots,
      tableVesRowsLength: windowState.rowSlots.length,
      childrenVesLength: windowState.childrenVes.length,
      childrenSnapshot: snapshotTableRenderWindowChildren(windowState),
      prevScrollYPos: prevScrollYPos,
      currentScrollYPos: store.perItem.getTableScrollYPos(tableVeid),
      tableId: displayItem_table.id,
    });
    // Clear text editing state to prevent race conditions with DOM elements
    store.overlay.setTextEditInfo(store.history, null);
    recoverWithFullArrange(store, "table-scroll-invalid-row-cache");
    return;
  }

  const blockSizePx = tableVe.tableRowBlockSizePx ?? tableVe.blockSizePx ?? (() => {
    const fallbackSizeBl = tableVeid.linkIdMaybe
      ? { w: tableVe.linkItemMaybe!.spatialWidthGr / GRID_SIZE, h: tableVe.linkItemMaybe!.spatialHeightGr / GRID_SIZE }
      : { w: asTableItem(tableVe.displayItem).spatialWidthGr / GRID_SIZE, h: asTableItem(tableVe.displayItem).spatialHeightGr / GRID_SIZE };
    return { w: tableVe.boundsPx.w / fallbackSizeBl.w, h: tableVe.boundsPx.h / fallbackSizeBl.h };
  })();
  const viewportPx = tableVe.tableBodyViewportBoundsPx ?? tableVe.boundsPx;
  // Use the width the table was fully arranged for, so columns and row heights match.
  const sizeBl = { w: tableVe.tableWidthBl ?? viewportPx.w / blockSizePx.w, h: viewportPx.h / blockSizePx.h };

  const scrollYPos = store.perItem.getTableScrollYPos(tableVeid);
  const outCount = windowState.childrenVes.length;

  // Debug tracking for visual element position mapping
  const debugRowMapping = new Map<number, { rowIdx: number, itemId: string, outIdx: number }>();
  const windowPlans = buildTableWindowPlans(
    store,
    displayItem_table,
    tableVePath,
    Math.floor(scrollYPos),
    outCount,
    false,
    tableVe._arrangeFlags_useForPartialRearrangeOnly,
    sizeBl,
    blockSizePx,
    getBoundingBoxSize(viewportPx),
  );

  if (!applyTableWindowPlansAfterScroll(store, tableVePath, windowState, windowPlans, debugRowMapping)) {
    return;
  }
  persistTableRenderWindowRows(tableVePath, windowState);

  logTableRenderWindowInconsistencies(
    tableVePath,
    displayItem_table.id,
    scrollYPos,
    prevScrollYPos,
    windowPlans.firstItemIdx,
    windowPlans.lastItemIdx,
    outCount,
    windowState,
    debugRowMapping,
  );
}


/**
 * Whether the rows of a table page are too small for their text to be legible, so are drawn as outlines. Interactive
 * table pages have a minimum scale (MIN_NON_ROOT_LIST_PAGE_SCALE) above the cutoff, so only previews (e.g. translucent
 * pages) are affected. Table items are drawn as a whole as an outline in that case (see previewChildIsDetailed).
 */
export function tableRowsAreOutlines(di_Table: TabularContainerItem, blockSizePx: Dimensions): boolean {
  return isPage(di_Table) && blockSizePx.h < LINE_HEIGHT_PX * MIN_DETAILED_CHILD_SCALE;
}


function buildTableRowRenderPlan(
  store: StoreContextModel,
  childItem: Item,
  di_Table: TabularContainerItem,
  tableVePath: VisualElementPath,
  flags: ArrangeItemFlags,
  rowIdx: number,
  offsetBl: number,
  heightBl: number,
  sizeBl: Dimensions,
  blockSizePx: Dimensions,
  indentBl: number,
  tableDimensionsPx: Dimensions): TableRowRenderPlan {

  const { displayItem: displayItem_childItem, linkItemMaybe: linkItemMaybe_childItem } = getVePropertiesForItem(store, childItem);
  const childVeid = VeFns.veidFromItems(displayItem_childItem, linkItemMaybe_childItem);

  if (isComposite(displayItem_childItem)) {
    initiateLoadChildItemsMaybe(store, childVeid);
  }

  const columns = tabularColumnLayouts(di_Table, sizeBl.w);
  const firstColumn = columns[0];
  const widthBl = firstColumn == null ? sizeBl.w : firstColumn.endBl - firstColumn.startBl;

  const expandable = isContainer(displayItem_childItem) && itemCanExpandInLineItem(displayItem_childItem);
  // The list item geometry row is the vertical position in blocks.
  let geometry = ItemFns.calcGeometry_ListItem(childItem, blockSizePx, offsetBl, indentBl, widthBl - indentBl, !!(flags & ArrangeItemFlags.ParentIsPopup), false, expandable, true);
  if (isNote(displayItem_childItem)) { geometry = stretchToRowHeight(geometry, heightBl * blockSizePx.h); }

  const tableChildVePath = VeFns.addVeidToPath(VeFns.veidFromItems(displayItem_childItem, linkItemMaybe_childItem), tableVePath);

  const highlightedPath = store.find.highlightedPath.get();
  const isHighlighted = highlightedPath !== null && highlightedPath === tableChildVePath;

  const isSelectionHighlighted = store.overlay.selectedVeids.get().some(veid => VeFns.compareVeids(veid, childVeid) == 0);

  const rowFlags = tableRowsAreOutlines(di_Table, blockSizePx) ? VisualElementFlags.LineItemOutline : VisualElementFlags.None;

  const tableChildVeSpec: VisualElementSpec = {
    displayItem: displayItem_childItem,
    linkItemMaybe: linkItemMaybe_childItem,
    actualLinkItemMaybe: linkItemMaybe_childItem,
    flags: VisualElementFlags.LineItem | VisualElementFlags.InsideTable | rowFlags |
      (isHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None) |
      (isSelectionHighlighted ? VisualElementFlags.SelectionHighlighted : VisualElementFlags.None),
    _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
    boundsPx: geometry.boundsPx,
    tableDimensionsPx,
    indentBl,
    tableColumnAlign: tabularColumnAlign(di_Table, 0),
    hitboxes: geometry.hitboxes,
    parentPath: tableVePath,
    col: 0,
    row: rowIdx,
    blockSizePx,
  };

  const tableChildRelationships: VisualElementRelationships = {};
  const attachmentPlans: Array<TableCellRenderPlan> = [];
  const bounds = geometry.boundsPx;
  const rowHitboxes = (anchorPx: number, textRightPx: number) => geometry.hitboxes.map(hitbox => {
    const box = hitbox.boundsPx;
    if (hitbox.type & HitboxFlags.Expand) {
      return { ...hitbox, boundsPx: { ...box, x: anchorPx, w: Math.min(blockSizePx.h, bounds.w - anchorPx) } };
    }
    return { ...hitbox, boundsPx: { ...box, w: Math.max(0, Math.min(box.w, textRightPx - box.x)) } };
  });

  if (isAttachmentsItem(displayItem_childItem)) {
    const mapping = tabularRow(di_Table, childItem, asAttachmentsItem(displayItem_childItem), columns.length);
    tableChildVeSpec.hiddenAttachmentCount = mapping.overflow.length;
    if (tableChildVeSpec.hiddenAttachmentCount > 0) {
      tableChildVeSpec.flags! |= VisualElementFlags.HasHiddenAttachments;
    }
    const markerBl = hiddenAttachmentsWidthBl(mapping.overflow.length);
    const strip = tableStripLayout(displayItem_childItem, widthBl - indentBl, blockSizePx.h / blockSizePx.w,
      mapping.inline.length, columns.length <= 1 ? markerBl : 0);
    const anchorPx = strip.anchorBl * blockSizePx.w;
    const hitboxes = rowHitboxes(anchorPx, strip.textRightBl * blockSizePx.w);
    tableChildVeSpec.attachmentBlockSizePx = blockSizePx.h;
    tableChildVeSpec.attachmentAnchorRightPx = anchorPx;
    tableChildVeSpec.lineItemTextRightPaddingPx = strip.paddingBl * blockSizePx.w;
    if (itemCanEditChildren(displayItem_childItem) && strip.dropBl > 0) {
      const dropPx = strip.dropBl * blockSizePx.w;
      hitboxes.push(HitboxFns.create(HitboxFlags.Attach, { x: anchorPx - dropPx, y: 0, w: dropPx, h: blockSizePx.h }));
    }
    tableChildVeSpec.hitboxes = hitboxes;

    const inline = planLineAttachments(store, mapping.inline.slice(0, strip.visible), tableChildVePath,
      bounds.x + anchorPx, bounds.y, strip.visible * blockSizePx.h, blockSizePx.h);
    for (const tile of inline.attachments) {
      tile.spec.flags! |= VisualElementFlags.InsideTable;
      if (tile.path == highlightedPath) { tile.spec.flags! |= VisualElementFlags.FindHighlighted; }
      attachmentPlans.push({ ...tile, attachments: [] });
    }
    if (strip.visible < mapping.inline.length && strip.markerBl > 0) {
      tableChildVeSpec.attachmentsOverflowMarkerPx = {
        rightX: bounds.x + anchorPx - strip.visible * blockSizePx.h,
        centerY: bounds.y + blockSizePx.h / 2,
        blockSizePx: strip.markerBl * blockSizePx.w,
      };
    }

    for (const cell of columns.slice(1)) {
      const placement = mapping.cells[cell.index];
      if (placement?.kind != "attachment") { continue; }
      const attachmentItem = itemState.get(placement.id);
      if (attachmentItem == null) { continue; }
      const { displayItem: displayItem_attachment, linkItemMaybe: linkItemMaybe_attachment } = getVePropertiesForItem(store, attachmentItem);
      const attachment_veid = VeFns.veidFromItems(displayItem_attachment, linkItemMaybe_attachment);

      if (isComposite(displayItem_attachment)) {
        initiateLoadChildItemsMaybe(store, attachment_veid);
      }

      let geometry = ItemFns.calcGeometry_ListItem(
        attachmentItem, blockSizePx, offsetBl, cell.startBl, cell.endBl - cell.startBl,
        !!(flags & ArrangeItemFlags.ParentIsPopup), false, false, true, true);
      if (isNote(displayItem_attachment)) { geometry = stretchToRowHeight(geometry, heightBl * blockSizePx.h); }

      const tableChildAttachmentVePath = VeFns.addVeidToPath(attachment_veid, tableChildVePath);

      const attachmentIsHighlighted = highlightedPath !== null && highlightedPath === tableChildAttachmentVePath;
      const attachmentIsSelected = arrangedItemIsInOverlaySelection(store, attachment_veid, linkItemMaybe_attachment);

      const tableChildAttachmentVeSpec: VisualElementSpec = {
        displayItem: displayItem_attachment,
        linkItemMaybe: linkItemMaybe_attachment,
        actualLinkItemMaybe: linkItemMaybe_attachment,
        flags: VisualElementFlags.InsideTable | VisualElementFlags.Attachment | rowFlags |
          (attachmentIsHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None) |
          (attachmentIsSelected ? VisualElementFlags.SelectionHighlighted : VisualElementFlags.None),
        _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
        boundsPx: geometry.boundsPx,
        tableDimensionsPx,
        indentBl,
        tableColumnAlign: tabularColumnAlign(di_Table, cell.index),
        hitboxes: geometry.hitboxes,
        col: cell.index,
        row: rowIdx,
        parentPath: tableChildVePath,
        blockSizePx
      };
      const reservedPx = cell.isLast ? markerBl * blockSizePx.w : 0;
      const controlsPx = tableControlCount(displayItem_attachment, false) * blockSizePx.h;
      const cellBounds = { ...geometry.boundsPx, w: Math.max(0, geometry.boundsPx.w - reservedPx - controlsPx) };
      tableChildAttachmentVeSpec.attachmentAnchorRightPx = cellBounds.w;
      const cellAttachments = planCellAttachments(store, displayItem_attachment, cellBounds, blockSizePx, tableChildAttachmentVePath);
      tableChildAttachmentVeSpec.attachmentsOverflowMarkerPx = cellAttachments.overflowMarkerPx;
      tableChildAttachmentVeSpec.lineItemTextRightPaddingPx = cellAttachments.textRightPaddingPx + reservedPx;
      const tableChildAttachmentRelationships: VisualElementRelationships = {
        attachmentsPaths: cellAttachments.attachments.map(attachment => attachment.path),
      };
      attachmentPlans.push({
        spec: tableChildAttachmentVeSpec,
        relationships: tableChildAttachmentRelationships,
        path: tableChildAttachmentVePath,
        attachments: cellAttachments.attachments,
      });
    }

    tableChildRelationships.attachmentsPaths = attachmentPlans.map(attachmentPlan => attachmentPlan.path);
  } else if (expandable) {
    // Composites have an expand button but no attachment strip.
    const anchorPx = Math.max(0, bounds.w - blockSizePx.h);
    tableChildVeSpec.hitboxes = rowHitboxes(anchorPx, anchorPx);
  }

  return {
    spec: tableChildVeSpec,
    relationships: tableChildRelationships,
    path: tableChildVePath,
    attachments: attachmentPlans,
  };
}


/**
 * The attachments of an item shown in an attachment cell (column 2+) are laid out as for a spatial item: right to left
 * from the top right corner of the cell. Unlike on a spatial page they sit inside the cell, centred on its first line,
 * rather than straddling its top edge: the row above is directly there, and the table viewport would clip them in the
 * first visible row. Their bounds are relative to the table child area, like those of the cell. The text of the cell
 * stops short of them (textRightPaddingPx), which the height of wrapped rows allows for (see tabular.ts).
 */
function planCellAttachments(
  store: StoreContextModel,
  cellItem: Item,
  cellBoundsPx: BoundingBox,
  blockSizePx: Dimensions,
  cellVePath: VisualElementPath): PlannedAttachments & { textRightPaddingPx: number } {

  const none = { attachments: [], overflowMarkerPx: null, textRightPaddingPx: 0 };
  if (!isAttachmentsItem(cellItem)) { return none; }
  const attachmentIds = asAttachmentsItem(cellItem).computed_attachments;
  if (attachmentIds.length == 0) { return none; }

  // Size to the row height, which can differ from the block width (e.g. a table item with a width override).
  const planned = planLineAttachments(store, attachmentIds, cellVePath,
    cellBoundsPx.x + cellBoundsPx.w, cellBoundsPx.y, cellBoundsPx.w, blockSizePx.h);
  for (const attachment of planned.attachments) {
    // TODO (MEDIUM): moving these (and attaching to cells) is not supported yet, so they can only be opened.
    attachment.spec.hitboxes = (attachment.spec.hitboxes ?? []).filter(hitbox => !(hitbox.type & HitboxFlags.Move));
  }
  return {
    ...planned,
    textRightPaddingPx: attachmentsStripWidthBl(attachmentIds, cellBoundsPx.w / blockSizePx.h) * blockSizePx.h,
  };
}


/**
 * Stretch the line item geometry of a note cell, which wraps its text, to the height of its row. Hitboxes for clicking
 * and moving cover the row; the rest (e.g. the popup icon) stay on the first line.
 */
function stretchToRowHeight(geometry: ItemGeometry, heightPx: number): ItemGeometry {
  const lineHeightPx = geometry.boundsPx.h;
  if (heightPx <= lineHeightPx) { return geometry; }
  return {
    ...geometry,
    boundsPx: { ...geometry.boundsPx, h: heightPx },
    hitboxes: geometry.hitboxes.map(hitbox =>
      (hitbox.type & (HitboxFlags.Click | HitboxFlags.Move)) && hitbox.boundsPx.y == 0 && Math.abs(hitbox.boundsPx.h - lineHeightPx) < 0.01
        ? { ...hitbox, boundsPx: { ...hitbox.boundsPx, h: heightPx } }
        : hitbox),
  };
}

function materializeTableRenderPlan(plan: TableRenderPlan): VisualElementSignal {
  return VesCache.arrange.writeVisualElementSignal(plan.spec, plan.relationships, plan.path);
}


function materializeTableRenderPlanAfterScroll(
  plan: TableRenderPlan,
  vesToOverwrite: VisualElementSignal): VisualElementSignal {

  VesCache.mutate.overwriteVisualElementSignal(plan.spec, plan.relationships, plan.path, vesToOverwrite);
  return vesToOverwrite;
}


function materializeTableRowPlan(
  rowPlan: TableRowRenderPlan,
  vesToOverwrite: VisualElementSignal | null): VisualElementSignal {

  for (let i = 0; i < rowPlan.attachments.length; ++i) {
    const attachmentPlan = rowPlan.attachments[i];
    for (const cellAttachmentPlan of attachmentPlan.attachments) {
      if (vesToOverwrite != null) {
        VesCache.mutate.create(cellAttachmentPlan.spec, cellAttachmentPlan.relationships, cellAttachmentPlan.path);
      } else {
        VesCache.arrange.writeVisualElement(cellAttachmentPlan.spec, cellAttachmentPlan.relationships, cellAttachmentPlan.path);
      }
    }
    if (vesToOverwrite != null) {
      VesCache.mutate.create(attachmentPlan.spec, attachmentPlan.relationships, attachmentPlan.path);
    } else {
      VesCache.arrange.writeVisualElement(attachmentPlan.spec, attachmentPlan.relationships, attachmentPlan.path);
    }
  }

  if (vesToOverwrite != null) {
    VesCache.mutate.overwriteVisualElementSignal(rowPlan.spec, rowPlan.relationships, rowPlan.path, vesToOverwrite);
    return vesToOverwrite;
  }

  return materializeTableRenderPlan(rowPlan);
}

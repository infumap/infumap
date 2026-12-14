/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { createSignal } from "solid-js";
import { MOUSE_MOVE_AMBIGUOUS_PX } from "../constants";
import { itemCanEdit } from "../items/base/capabilities-item";
import { asTabularItem, columnFingerprint, isTabularItem, TabularItem } from "../items/base/tabular-item";
import { TableFns } from "../items/table-item";
import { isAnswerOrInAnswer } from "../items/work-item";
import { requestArrange } from "../layout/arrange";
import { tabularColumnLayouts } from "../layout/tabular";
import { VesCache } from "../layout/ves-cache";
import { isTableView, VeFns, VisualElement } from "../layout/visual-element";
import { serverOrRemote } from "../server";
import { itemState } from "../store/ItemState";
import type { StoreContextModel } from "../store/StoreProvider";
import { desktopPxFromMouseEvent, type BoundingBox, type Vector } from "../util/geometry";
import { changeTableColumns } from "./table_columns";

interface ColumnPreview {
  name: string;
  pointer: Vector;
  line: BoundingBox | null;
}

export const [columnDragPreview, setPreview] = createSignal<ColumnPreview | null>(null);
let cancelDrag: (() => void) | undefined;

export function canDragFieldHeading(ve: VisualElement): boolean {
  return isTableView(ve) && itemCanEdit(ve.displayItem) && itemCanEdit(VeFns.treeItem(ve)) &&
    !isAnswerOrInAnswer(ve.displayItem) && TableFns.visibleColumnCount(ve) > 2;
}

/** The header uses the desktop's mouse hit testing. The toolbar also accepts touch and pen. */
export function dragFieldHeading(
  store: StoreContextModel, ve: VisualElement, index: number, start: Vector, fromChevron: boolean,
): void {
  const path = VeFns.veToPath(ve);
  const header = document.getElementById(path + ":columnHeaders");
  if (!header || !ve.tableWidthBl) { return; }
  const table = asTabularItem(ve.displayItem);
  const width = ve.tableWidthBl;
  const ends = tabularColumnLayouts(table, width).map(column => column.endBl / width);
  if (index < 1 || index >= ends.length) { return; }
  const click = (ev: MouseEvent) => {
    const current = VesCache.current.readNode(path);
    if (!current || current.displayItem.id != table.id || !canDragFieldHeading(current)) { return; }
    store.overlay.tableColumnContextMenuInfo.set({
      posPx: desktopPxFromMouseEvent(ev, store), tablePath: path, colNum: index,
    });
  };
  trackColumnDrag(table, index, start, header, { ends, click: fromChevron ? click : undefined }, to => {
    const current = VesCache.current.readNode(path);
    const item = itemState.get(table.id);
    if (!current || !canDragFieldHeading(current) || current.displayItem.id != table.id ||
        !item || !isTabularItem(item) || !itemCanEdit(item) || isAnswerOrInAnswer(item)) { return; }
    const live = asTabularItem(item);
    if (columnFingerprint(live) != columnFingerprint(table)) { return; }
    if (!changeTableColumns(live, { kind: "move", index, to })) { return; }
    requestArrange(store, "drag-table-column");
    store.touchToolbar();
    serverOrRemote.updateItem(live);
  });
}

export function dragColumnInList(ev: PointerEvent, table: TabularItem, index: number, list: HTMLElement, drop: (to: number) => void) {
  if (!ev.isPrimary || ev.button != 0 || table.numberOfVisibleColumns <= 2) { return; }
  ev.preventDefault();
  ev.stopPropagation();
  list.setPointerCapture(ev.pointerId);
  trackColumnDrag(table, index, { x: ev.clientX, y: ev.clientY }, list, { pointerId: ev.pointerId }, drop);
}

function trackColumnDrag(
  table: TabularItem, index: number, start: Vector, host: HTMLElement,
  axis: { ends: number[], click?: (ev: MouseEvent) => void } | { pointerId: number }, drop: (to: number) => void,
) {
  cancelDrag?.();
  const name = table.tableColumns[index].name;
  const fingerprint = columnFingerprint(table);
  const events = new AbortController();
  const options = { capture: true, signal: events.signal };
  const horizontal = "ends" in axis;
  let click = horizontal ? axis.click : undefined;
  let dragging = false;
  let frame = 0;
  let pointer = start;

  const cancel = () => {
    events.abort();
    cancelAnimationFrame(frame);
    document.body.classList.remove("infumap-column-drag");
    cancelDrag = undefined;
    setPreview(null);
  };
  cancelDrag = cancel;

  // Edges include the end of column zero. The first legal insertion is immediately
  // after that fixed heading. Remove the source from the index only after picking a gap.
  const target = () => {
    const box = host.getBoundingClientRect();
    if (pointer.x < box.left || pointer.x > box.right ||
        pointer.y < box.top - (horizontal ? 12 : 0) || pointer.y > box.bottom + (horizontal ? 12 : 0)) { return null; }
    const edges = horizontal
      ? axis.ends.map(end => box.left + end * box.width)
      : Array.from(host.children, row => row.getBoundingClientRect().bottom);
    const pos = horizontal ? pointer.x : pointer.y;
    let gap = 1;
    // At the center of a neighbor, favor moving into its position in either direction.
    while (gap < edges.length) {
      const middle = (edges[gap - 1] + edges[gap]) / 2;
      if (pos < middle || (pos == middle && gap < index)) { break; }
      ++gap;
    }
    const to = gap > index ? gap - 1 : gap;
    // Both adjacent gaps keep the column in place, so show the same leading edge for both.
    const edge = edges[(to == index ? index : gap) - 1];
    const line = horizontal
      ? { x: edge - 1, y: box.top, w: 3, h: box.height }
      : { x: box.left, y: Math.min(box.bottom - 2, Math.max(box.top, edge - 1)), w: host.clientWidth, h: 2 };
    return { to, line };
  };
  const update = () => {
    if (!host.isConnected) { cancel(); return; }
    cancelAnimationFrame(frame);
    if (!horizontal && host.scrollHeight > host.clientHeight) {
      const box = host.getBoundingClientRect();
      if (pointer.x >= box.left && pointer.x <= box.right && pointer.y >= box.top && pointer.y <= box.bottom) {
        const step = pointer.y < box.top + 18 ? -5 : pointer.y > box.bottom - 18 ? 5 : 0;
        const before = host.scrollTop;
        host.scrollTop += step;
        if (before != host.scrollTop) { frame = requestAnimationFrame(update); }
      }
    }
    setPreview({ name, pointer, line: target()?.line ?? null });
  };
  const matches = (ev: MouseEvent) => horizontal || ("pointerId" in ev && ev.pointerId == axis.pointerId);
  // A vertical excursion cancels a menu click even though only horizontal motion reorders headings.
  const updatePointer = (ev: MouseEvent) => {
    pointer = { x: ev.clientX, y: ev.clientY };
    if (Math.abs(pointer.x - start.x) > MOUSE_MOVE_AMBIGUOUS_PX ||
        Math.abs(pointer.y - start.y) > MOUSE_MOVE_AMBIGUOUS_PX) { click = undefined; }
  };
  const move = (ev: MouseEvent) => {
    if (!matches(ev)) { return; }
    if (!(ev.buttons & 1)) { cancel(); return; }
    ev.stopPropagation();
    updatePointer(ev);
    if (!dragging) {
      if (Math.abs(horizontal ? pointer.x - start.x : pointer.y - start.y) <= MOUSE_MOVE_AMBIGUOUS_PX) { return; }
      dragging = true;
      document.body.classList.add("infumap-column-drag");
    }
    update();
  };
  const finish = (ev: MouseEvent) => {
    if (ev.button != 0 || !matches(ev)) { return; }
    updatePointer(ev);
    const destination = dragging && host.isConnected ? target() : null;
    cancel();
    if (!host.isConnected || columnFingerprint(table) != fingerprint) { return; }
    if (!dragging) { click?.(ev); }
    else if (destination && destination.to != index) { drop(destination.to); }
  };
  // Capture beyond the originating table or popup. Leaving the target, losing
  // focus or pressing Escape must never persist an intermediate position.
  window.addEventListener(horizontal ? "mousemove" : "pointermove", move, options);
  window.addEventListener(horizontal ? "mouseup" : "pointerup", finish, options);
  window.addEventListener("blur", cancel, options);
  window.addEventListener("pointerdown", cancel, options);
  window.addEventListener("pointercancel", cancel, options);
  if (!horizontal) { host.addEventListener("lostpointercapture", cancel, options); }
  window.addEventListener("keydown", ev => {
    if (ev.key == "Escape") { ev.preventDefault(); ev.stopPropagation(); cancel(); }
  }, options);
}

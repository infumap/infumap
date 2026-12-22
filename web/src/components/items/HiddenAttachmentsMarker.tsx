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

import { Component, Show, createMemo } from "solid-js";
import { Z_INDEX_LOCAL_HIGHLIGHT } from "../../constants";
import { attachmentTableView, openAttachments } from "../../input/attachments";
import { hiddenAttachmentsWidthBl, tableCellShowsIcon } from "../../layout/tabular";
import { VesCache } from "../../layout/ves-cache";
import { VeFns, VisualElement, VisualElementFlags } from "../../layout/visual-element";
import { TableFns } from "../../items/table-item";
import { useStore } from "../../store/StoreProvider";
import { lineItemControlsRightPx } from "./helper";

const markerClass = "absolute print:hidden pointer-events-auto rounded-control cursor-pointer text-neutral-700 " +
  "bg-white/90 hover:bg-control-hover focus-visible:outline-2 focus-visible:outline-focus";

/** A wrapped row can be many lines tall. Size the control by one line and center it in the row. */
export const HiddenAttachmentsMarker: Component<{ tableVe: VisualElement, rowVe: VisualElement, rowWidthPx: number }> = props => {
  const store = useStore();
  const count = () => props.rowVe.hiddenAttachmentCount;
  const height = () => Math.min(24, props.rowVe.boundsPx.h, props.rowVe.blockSizePx?.h ?? 24);
  const block = () => Math.min(24, props.rowVe.blockSizePx?.w ?? height());
  const width = createMemo(() => {
    if (!count()) { return 0; }
    const desired = hiddenAttachmentsWidthBl(count()) * block();
    if (TableFns.visibleColumnCount(props.tableVe) > 1) {
      const cells = VesCache.render.getAttachments(VeFns.veToPath(props.rowVe))();
      // A narrow final column can put the row count over a field icon.
      for (let i = cells.length - 1; i >= 0; --i) {
        const cell = cells[i].get();
        if (cell.col == null) { break; }
        const room = props.rowWidthPx - cell.boundsPx.x - cell.blockSizePx!.w;
        if (room >= desired) { break; }
        if (tableCellShowsIcon(cell.displayItem)) { return Math.max(0, room); }
      }
      return desired;
    }
    const bounds = props.rowVe.boundsPx;
    return Math.min(desired, Math.max(0, bounds.x + bounds.w - lineItemControlsRightPx(props.rowVe)));
  });
  const label = () => `Show all attachments in this row (${count()} hidden)`;
  return (
    <Show when={width() > 0}>
      <button type="button" class={`${markerClass} font-medium overflow-hidden focus-visible:-outline-offset-2`} title={label()} aria-label={label()} aria-haspopup="dialog"
        style={`left:${props.rowWidthPx}px; width:${width()}px; transform:translateX(-100%); z-index:${Z_INDEX_LOCAL_HIGHLIGHT};
          top:${props.rowVe.boundsPx.y + (props.rowVe.boundsPx.h - height()) / 2}px;
          line-height:${height()}px; font-size:${Math.min(13, height() * 0.8, width() / hiddenAttachmentsWidthBl(count()) * 0.58)}px;`}
        on:mousedown={ev => ev.stopPropagation()} on:mouseup={ev => ev.stopPropagation()}
        on:keydown={ev => ev.stopPropagation()}
        onClick={ev => openAttachments(store, ev.currentTarget, {
          holderId: props.rowVe.displayItem.id,
          view: attachmentTableView(props.tableVe),
        })}>▸{count()}</button>
    </Show>
  );
};

/** Keep the strip's left-facing marker in the space already reserved by layout. */
export const AttachmentsOverflowMarker: Component<{ visualElement: VisualElement, tableVe?: VisualElement }> = props => {
  const store = useStore();
  const label = () => props.tableVe ? "Show unnamed attachments" : "Show all attachments";
  const marker = () => props.visualElement.attachmentsOverflowMarkerPx;
  const inTable = () => !!(props.visualElement.flags & VisualElementFlags.InsideTable);
  return (
    <Show when={marker()}>{m =>
      <button type="button" class={markerClass} classList={{ "overflow-hidden focus-visible:-outline-offset-2": inTable() }}
        title={label()} aria-label={label()} aria-haspopup="dialog"
        style={`left:${m().rightX}px; top:${m().centerY}px; transform:translate(-100%,-50%); z-index:${Z_INDEX_LOCAL_HIGHLIGHT};
          width:${inTable() ? m().blockSizePx : Math.max(14, m().blockSizePx * 0.32)}px;
          line-height:${inTable() ? props.visualElement.blockSizePx!.h : Math.max(18, m().blockSizePx)}px;
          font-size:${inTable() ? Math.min(16, m().blockSizePx) + "px" : "inherit"};`}
        on:mousedown={ev => ev.stopPropagation()} on:mouseup={ev => ev.stopPropagation()}
        on:keydown={ev => ev.stopPropagation()}
        onClick={ev => openAttachments(store, ev.currentTarget, {
          holderId: props.visualElement.displayItem.id,
          view: props.tableVe && attachmentTableView(props.tableVe),
          unnamedOnly: !!props.tableVe,
        })}>◂</button>
    }</Show>
  );
};

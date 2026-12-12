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

import { Component, Show } from "solid-js";
import { Z_INDEX_LOCAL_HIGHLIGHT } from "../../constants";
import { openAttachments } from "../../input/attachments";
import { hiddenAttachmentsWidthBl } from "../../layout/tabular";
import { RelationshipToParent } from "../../layout/relationship-to-parent";
import { VeFns, VisualElement } from "../../layout/visual-element";
import { TableFns } from "../../items/table-item";
import { isPlaceholder } from "../../items/placeholder-item";
import { useStore } from "../../store/StoreProvider";

const markerClass = "absolute print:hidden pointer-events-auto rounded-control cursor-pointer text-neutral-700 " +
  "bg-white/90 hover:bg-control-hover focus-visible:outline-2 focus-visible:outline-focus";

/** A wrapped row can be many lines tall. Size the control by one line and center it in the row. */
export const HiddenAttachmentsMarker: Component<{ tableVe: VisualElement, rowVe: VisualElement, rowWidthPx: number }> = props => {
  const store = useStore();
  const count = () => props.rowVe.hiddenAttachmentCount;
  const height = () => Math.min(24, props.rowVe.boundsPx.h, props.rowVe.blockSizePx?.h ?? 24);
  const block = () => Math.min(24, props.rowVe.blockSizePx?.w ?? height());
  const label = () => `Show ${count()} more attachment${count() == 1 ? "" : "s"} in this row`;
  return (
    <Show when={count() > 0}>
      <button type="button" class={`${markerClass} font-medium`} title={label()} aria-label={label()} aria-haspopup="dialog"
        style={`left:${props.rowWidthPx}px; width:${hiddenAttachmentsWidthBl(count()) * block()}px; transform:translateX(-100%); z-index:${Z_INDEX_LOCAL_HIGHLIGHT};
          top:${props.rowVe.boundsPx.y + (props.rowVe.boundsPx.h - height()) / 2}px;
          line-height:${height()}px; font-size:${Math.min(13, height() * 0.8, block() * 0.58)}px;`}
        on:mousedown={ev => ev.stopPropagation()} on:mouseup={ev => ev.stopPropagation()}
        on:keydown={ev => ev.stopPropagation()}
        onClick={() => openAttachments(store, {
          holderId: props.rowVe.displayItem.id,
          view: { tableId: props.tableVe.displayItem.id, visibleColumns: TableFns.visibleColumnCount(props.tableVe) },
        })}>▸{count()}</button>
    </Show>
  );
};

/** Keep the strip's left-facing marker in the space already reserved by layout. */
export const AttachmentsOverflowMarker: Component<{ visualElement: VisualElement }> = props => {
  const store = useStore();
  const marker = () => props.visualElement.attachmentsOverflowMarkerPx;
  return (
    <Show when={marker()}>{m =>
      <button type="button" class={markerClass} title="Show all attachments" aria-label="Show all attachments" aria-haspopup="dialog"
        style={`left:${m().rightX}px; top:${m().centerY}px; transform:translate(-100%,-50%); z-index:${Z_INDEX_LOCAL_HIGHLIGHT};
          width:${Math.max(14, m().blockSizePx * 0.32)}px; line-height:${Math.max(18, m().blockSizePx)}px;`}
        on:mousedown={ev => ev.stopPropagation()} on:mouseup={ev => ev.stopPropagation()}
        on:keydown={ev => ev.stopPropagation()}
        onClick={() => openAttachments(store, { holderId: props.visualElement.displayItem.id })}>◂</button>
    }</Show>
  );
};

/** A corner mark leaves the rating or running work visible. A link owns its name, as does a work item showing an answer. */
export const AttachmentFieldButton: Component<{ visualElement: VisualElement }> = props => {
  const store = useStore();
  const item = () => VeFns.treeItem(props.visualElement);
  const hovered = () => store.perVe.getMouseIsOver(VeFns.veToPath(props.visualElement));
  const bounds = () => props.visualElement.boundsPx;
  return (
    <Show when={item().relationshipToParent == RelationshipToParent.Attachment && !isPlaceholder(item())}>
      <button type="button" class={`${markerClass} group text-[10px] leading-[12px]`}
        classList={{ "opacity-0 focus-visible:opacity-100": !hovered() && !item().field }}
        style={`left:${bounds().x}px; top:${bounds().y}px; z-index:${Z_INDEX_LOCAL_HIGHLIGHT};`}
        aria-label={item().field ? `Attachment field ${item().field}` : "Show attachments"} aria-haspopup="dialog"
        on:mousedown={ev => ev.stopPropagation()} on:mouseup={ev => ev.stopPropagation()}
        on:keydown={ev => ev.stopPropagation()}
        onClick={() => openAttachments(store, { holderId: item().parentId, focusId: item().id })}>
        <i class="bi-tag" />
        <span class="pointer-events-none group-hover:block group-focus-visible:block absolute left-0 top-full bg-white shadow-popover rounded-control px-1 text-[12px] leading-5 max-w-[200px] truncate"
          classList={{ hidden: !hovered() || !item().field }}>{item().field || "Attachments"}</span>
      </button>
    </Show>
  );
};

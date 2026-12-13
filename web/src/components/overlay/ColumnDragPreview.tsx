/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, Show } from "solid-js";
import { Z_INDEX_GLOBAL_TOOLBAR_OVERLAY } from "../../constants";
import { columnDragPreview } from "../../input/column_drag";
import { DIALOG_SURFACE_CLASS } from "../library/dialogStyle";

export const ColumnDragPreview: Component = () => (
  <Show when={columnDragPreview()}>{drag =>
    <div class="fixed inset-0 pointer-events-none" style={{ "z-index": Z_INDEX_GLOBAL_TOOLBAR_OVERLAY + 1 }}>
      <Show when={drag().line}>{line =>
        <div class="absolute bg-blue-600" style={`left:${line().x}px; top:${line().y}px; width:${line().w}px; height:${line().h}px;`} />
      }</Show>
      <div class={`absolute max-w-[200px] truncate px-2 py-1 text-[13px] ${DIALOG_SURFACE_CLASS}`}
        style={`left:${drag().pointer.x + 10}px; top:${drag().pointer.y + 12}px; opacity:${drag().line ? 1 : 0.6};`}>
        {drag().name}
      </div>
    </div>
  }</Show>
);

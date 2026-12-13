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
import { attachmentTableView, isRowStrip, openAttachments } from "../../../input/attachments";
import { isAttachmentsItem } from "../../../items/base/attachments-item";
import { VesCache } from "../../../layout/ves-cache";
import { isTableView } from "../../../layout/visual-element";
import { useStore } from "../../../store/StoreProvider";
import { getToolbarFocusItem, getToolbarFocusPathMaybe } from "../toolbarFocus";

export const Toolbar_Attachments: Component = () => {
  const store = useStore();
  const toolbarFocusItem = () => getToolbarFocusItem(store);

  function openFocusedAttachments(trigger: HTMLElement) {
    const holderId = toolbarFocusItem().id;
    const path = getToolbarFocusPathMaybe(store);
    const row = path && VesCache.current.readNode(path);
    // The same item can appear through links in tables with different visible columns.
    const table = row && row.displayItem.id == holderId && isRowStrip(row) && row.parentPath
      ? VesCache.current.readNode(row.parentPath) : null;
    openAttachments(store, trigger, {
      holderId,
      view: table && isTableView(table) ? attachmentTableView(table) : undefined,
    });
  }

  return (
    <Show when={isAttachmentsItem(toolbarFocusItem()) && !toolbarFocusItem().clientOnly}>
      <button type="button" title="Attachments" aria-label="Attachments" aria-haspopup="dialog"
        class="inline-block rounded-control w-[21px] h-[21px] ml-[3px] cursor-pointer text-[15px] hover:bg-control-hover focus-visible:outline-focus"
        on:mousedown={ev => ev.stopPropagation()} on:mouseup={ev => ev.stopPropagation()}
        on:keydown={ev => ev.stopPropagation()}
        onClick={ev => openFocusedAttachments(ev.currentTarget)}>
        <i class="bi-paperclip" />
      </button>
    </Show>
  );
};

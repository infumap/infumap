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

import { GRID_SIZE } from "../../../constants";
import { toolbarPopupTopPx } from "../toolbarPopupStyle";
import { Component, Show } from "solid-js";
import { itemCanEdit } from "../../../items/base/capabilities-item";
import { useStore } from "../../../store/StoreProvider";
import { InfuIconButton } from "../../library/InfuIconButton";
import { asTableItem, tableHeightBlKeepingRows } from "../../../items/table-item";
import { itemState } from "../../../store/ItemState";
import { serverOrRemote } from "../../../server";
import { TableFlags } from "../../../items/base/flags-item";
import { ToolbarPopupType } from "../../../store/StoreProvider_Overlay";
import { ClickState } from "../../../input/state";
import { requestArrange } from "../../../layout/arrange";
import { Toolbar_ItemOrdering } from "./Toolbar_ItemOrdering";
import { Toolbar_InfoAndId } from "./Toolbar_InfoAndId";
import { getToolbarFocusItem, getToolbarFocusLinkItemMaybe } from "../toolbarFocus";
import { ItemType } from "../../../items/base/item";
import { Toolbar_MoreActions } from "./Toolbar_MoreActions";
import { Toolbar_SortOrder } from "./Toolbar_SortOrder";
import { toolbarInfoDividerRightPx } from "../toolbarDividers";


export const Toolbar_Table: Component = () => {
  const store = useStore();

  let numColsDiv: HTMLDivElement | undefined;

  const tableItem = () => asTableItem(getToolbarFocusItem(store));
  const canEdit = () => itemCanEdit(tableItem());

  const showHeader = () => {
    store.touchToolbarDependency();
    return !(!(tableItem().flags & TableFlags.ShowColHeader));
  }

  /**
   * Set the table's flags, resizing it to keep the rows it shows when a header is shown or hidden. A link draws the
   * table at the link's own size, so that is resized too. Other links to the table keep their size until resized.
   */
  const setFlagsKeepingRows = (newFlags: number) => {
    const table = tableItem();
    const oldFlags = table.flags;
    table.flags = newFlags;
    table.spatialHeightGr = tableHeightBlKeepingRows(table.spatialHeightGr / GRID_SIZE, oldFlags, newFlags) * GRID_SIZE;
    const link = getToolbarFocusLinkItemMaybe(store);
    if (link != null) {
      link.spatialHeightGr = tableHeightBlKeepingRows(link.spatialHeightGr / GRID_SIZE, oldFlags, newFlags) * GRID_SIZE;
    }
    return link;
  }

  const handleChangeShowHeader = () => {
    const link = setFlagsKeepingRows(tableItem().flags ^ TableFlags.ShowColHeader);
    itemState.sortChildren(tableItem().id);
    requestArrange(store, "toolbar-table-header-visibility");
    serverOrRemote.updateItem(tableItem());
    if (link != null) { serverOrRemote.updateItem(link); }
    store.touchToolbar();
  }

  const showTitle = () => {
    store.touchToolbarDependency();
    return !(tableItem().flags & TableFlags.HideTitle);
  }

  const handleChangeShowTitle = () => {
    if (!(tableItem().flags & TableFlags.HideTitle) &&
      store.overlay.textEditInfo()?.itemType == ItemType.Table &&
      store.overlay.textEditInfo()?.itemPath == store.history.getFocusPathMaybe() &&
      store.overlay.textEditInfo()?.colNum == null) {
      store.overlay.setTextEditInfo(store.history, null, true);
    }
    const link = setFlagsKeepingRows(tableItem().flags ^ TableFlags.HideTitle);
    requestArrange(store, "toolbar-table-title-visibility");
    serverOrRemote.updateItem(tableItem());
    if (link != null) { serverOrRemote.updateItem(link); }
    store.touchToolbar();
  }

  const wrapRows = () => {
    store.touchToolbarDependency();
    return !!(tableItem().flags & TableFlags.WrapRows);
  }

  const handleChangeWrapRows = () => {
    tableItem().flags ^= TableFlags.WrapRows;
    requestArrange(store, "toolbar-table-wrap-rows");
    serverOrRemote.updateItem(tableItem());
    store.touchToolbar();
  }

  const numColsText = () => {
    store.touchToolbarDependency();
    return tableItem().numberOfVisibleColumns;
  }

  // Num Cols
  const handleNumColsClick = () => {
    if (store.overlay.toolbarPopupInfoMaybe.get() != null && store.overlay.toolbarPopupInfoMaybe.get()!.type == ToolbarPopupType.TableNumCols) {
      store.overlay.toolbarPopupInfoMaybe.set(null);
      return;
    }
    store.overlay.toolbarPopupInfoMaybe.set(
      { topLeftPx: { x: numColsDiv!.getBoundingClientRect().x, y: toolbarPopupTopPx(store) }, type: ToolbarPopupType.TableNumCols });
  };
  const handleNumColsDown = () => {
    ClickState.setButtonClickBoundsPx(numColsDiv!.getBoundingClientRect());
  };

  return (
    <div id="toolbarItemOptionsDiv"
      class="grow-0" style="flex-order: 0;">
      <Show when={canEdit()}>
        <div ref={numColsDiv}
          class="inline-block w-[45px] border border-control-border rounded-control ml-[10px] mr-[10px] hover:bg-control-hover cursor-pointer"
          style={`font-size: 13px;`}
          title="Manage table columns"
          onClick={handleNumColsClick}
          onMouseDown={handleNumColsDown}>
          <i class="bi-layout-three-columns ml-[4px]" />
          <div class="inline-block w-[20px] pl-[6px] text-right">
            {numColsText()}
          </div>
        </div>
        <Toolbar_SortOrder />
        <InfuIconButton icon="bi-table" highlighted={showHeader()} clickHandler={handleChangeShowHeader} title="Show column headers" />
        <InfuIconButton icon="bi-type" highlighted={showTitle()} clickHandler={handleChangeShowTitle} title="Show table title" />
        <InfuIconButton icon="bi-text-wrap" highlighted={wrapRows()} clickHandler={handleChangeWrapRows} title="Wrap row text" />
      </Show>

      <Toolbar_MoreActions />

      <Toolbar_ItemOrdering />

      {/* spacer line. TODO (LOW): don't use fixed layout for this. */}
      <div class="fixed border-r border-chrome-line" style={`height: 25px; right: ${toolbarInfoDividerRightPx(store)}px; top: 7px;`}></div>

      <Toolbar_InfoAndId />

    </div>
  )
}

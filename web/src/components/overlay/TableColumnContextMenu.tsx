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

import { Component, For, Show } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { MOUSE_LEFT } from "../../input/mouse_down";
import { Z_INDEX_GLOBAL_APP_OVERLAY } from "../../constants";
import { TableFns } from "../../items/table-item";
import { asTabularItem, isTabularItem, TableColumnAlign, TabularItem } from "../../items/base/tabular-item";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { asContainerItem } from "../../items/base/container-item";
import { columnSortDirection, formatSortOrder } from "../../items/base/sort-order";
import { remapSortColumn, setSortOrder } from "../../input/sort_order";
import { requestArrange } from "../../layout/arrange";
import { VeFns, isTableView } from "../../layout/visual-element";
import { VesCache } from "../../layout/ves-cache";
import { itemState } from "../../store/ItemState";
import { serverOrRemote } from "../../server";
import { TransientMessageType } from "../../store/StoreProvider_Overlay";
import { answerVeMaybe, offerDetach, replacementPathMaybe } from "../../input/answer_detach";
import { answerHolderMaybe } from "../../items/work-item";
import { applyRecipe, attachedRecipes, recipeName, remapColumnInputs } from "../../items/work-actions";
import { newRecipeAttachedTo } from "../../input/create";
import { InfuIconButton } from "../library/InfuIconButton";
import { MENU_SEPARATOR_CLASS, MENU_SURFACE_CLASS, menuItemClass } from "../library/dialogStyle";


export const TableColumnContextMenu: Component = () => {
  const store = useStore();

  // Prevent mouse down events bubbling up, which would trigger the handler that hides the context menu.
  let mouseDownListener = (ev: MouseEvent) => {
    if (ev.button == MOUSE_LEFT) {
      ev.stopPropagation();
    }
  }

  const posPx = () => store.overlay.tableColumnContextMenuInfo.get()!.posPx;
  const colNum = () => store.overlay.tableColumnContextMenuInfo.get()!.colNum;
  const tableItemShown = () => asTabularItem(itemState.get(VeFns.veidFromPath(store.overlay.tableColumnContextMenuInfo.get()!.tablePath).itemId)!);

  /**
   * The table and column an entry acts on: taken when it's chosen, as what's shown, except that a table answer is acted
   * on once it has replaced its work item (it's read-only), which draws it at another path.
   */
  interface Target { tablePath: string, colNum: number }
  const tableItemOf = (t: Target) => asTabularItem(itemState.get(VeFns.veidFromPath(t.tablePath).itemId)!);

  const canChangeColumns = (t: Target) => {
    const ve = VesCache.current.readNode(t.tablePath);
    const item = itemState.get(VeFns.veidFromPath(t.tablePath).itemId);
    return ve != null && isTableView(ve) && item != null && isTabularItem(item) &&
      itemCanEdit(item) && itemCanEdit(VeFns.treeItem(ve)) &&
      t.colNum >= 0 && t.colNum < asTabularItem(item).numberOfVisibleColumns &&
      t.colNum < asTabularItem(item).tableColumns.length;
  };

  const finishChange = (reason: string, item: TabularItem) => {
    requestArrange(store, reason);
    serverOrRemote.updateItem(item);
    store.overlay.tableColumnContextMenuInfo.set(null);
    store.touchToolbar();
  };

  const rejectCellChange = () => {
    const message = { text: "Could not change column: a row is unavailable or cannot be edited.", type: TransientMessageType.Error };
    store.overlay.toolbarTransientMessage.set(message);
    setTimeout(() => {
      if (store.overlay.toolbarTransientMessage.get() === message) {
        store.overlay.toolbarTransientMessage.set(null);
      }
    }, 5000);
  };

  /** An entry: on a table answer, offered Detach first, then done to what replaced it. */
  const entry = (action: (t: Target) => void | Promise<void>) => () => {
    const info = store.overlay.tableColumnContextMenuInfo.get();
    if (info == null) { return; }
    const t: Target = { tablePath: info.tablePath, colNum: info.colNum };
    const tableVe = VesCache.current.readNode(t.tablePath);
    const answerVe = tableVe != null ? answerVeMaybe(tableVe) : null;
    const work = answerVe != null ? answerHolderMaybe(answerVe.displayItem) : null;
    if (answerVe == null || work == null) { void action(t); return; }
    store.overlay.tableColumnContextMenuInfo.set(null);
    offerDetach(store, answerVe, "column", () => {
      const tablePath = replacementPathMaybe(answerVe, work.id);
      if (tablePath != null) { void action({ ...t, tablePath }); }
    });
  };

  // The menu is MENU_WIDTH_PX wide, and its height is 26px per row, 7px per separator and 8px of padding and border.
  const MENU_WIDTH_PX = 210;
  const menuHeightPx = () => 8 + 7 + 26 * (colNum() == 0 ? 4 : 6) + (colNum() == 0 ? 0 : 7 + 26 * (recipes().length + 1));
  const menuPosPx = () => ({
    x: Math.max(0, Math.min(posPx().x + 10, store.desktopBoundsPx().w - MENU_WIDTH_PX - 10)),
    y: Math.max(0, Math.min(posPx().y - 12, store.desktopBoundsPx().h - menuHeightPx() - 10)),
  });

  const newColToRight = entry(async t => {
    if (!canChangeColumns(t)) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
    const item = tableItemOf(t);
    const column = t.colNum;
    store.overlay.tableColumnContextMenuInfo.set(null);
    if (!await TableFns.insertEmptyColAt(item.id, column, store)) { rejectCellChange(); return; }
    const insertHeaderIdx = Math.min(column + 1, item.tableColumns.length);
    item.tableColumns.splice(insertHeaderIdx, 0, { name: `col ${insertHeaderIdx}` , widthGr: 120 });
    item.numberOfVisibleColumns += 1;
    // The cells right of the new column moved. Inserting or deleting a header only moves headers, not cells.
    remapSortColumn(asContainerItem(item), col => col > column ? col + 1 : col);
    if (item.origin == null) { remapColumnInputs(store, item.id, { inserted: column + 1 }); }
    finishChange("table-column-insert-right", item);
  });

  const newHeaderOnlyToRight = entry(t => {
    if (!canChangeColumns(t)) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
    const item = tableItemOf(t);
    const insertHeaderIdx = Math.min(t.colNum + 1, item.tableColumns.length);
    item.tableColumns.splice(insertHeaderIdx, 0, { name: `col ${insertHeaderIdx}` , widthGr: 120 });
    item.numberOfVisibleColumns += 1;
    finishChange("table-column-insert-header-right", item);
  });

  const deleteColumn = entry(async t => {
    if (!canChangeColumns(t) || t.colNum == 0) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
    const item = tableItemOf(t);
    const column = t.colNum;
    store.overlay.tableColumnContextMenuInfo.set(null);
    if (!await TableFns.removeColItemsAt(item.id, column - 1, store)) { rejectCellChange(); return; }
    const deletedName = item.tableColumns[column]?.name ?? "";
    item.tableColumns.splice(column, 1);
    item.numberOfVisibleColumns -= 1;
    remapSortColumn(asContainerItem(item), col => col == column ? null : col > column ? col - 1 : col);
    if (item.origin == null) { remapColumnInputs(store, item.id, { deleted: column, deletedName }); }
    finishChange("table-column-delete", item);
  });

  // Recipes ---------------------------------------------------------------------------------------------------------

  // The table's attached recipes, where recipes for its columns are kept by convention. Applying one fills this
  // column's empty cells; the recipe's own dialog applies it elsewhere, or to one row.
  const recipes = () => colNum() == 0 ? [] : attachedRecipes(tableItemShown());
  const applyHere = (recipeId: string, run: boolean) => entry(t => {
    store.overlay.tableColumnContextMenuInfo.set(null);
    void applyRecipe(store, recipeId, { tableId: tableItemOf(t).id, column: t.colNum }, run);
  })();
  const newRecipe = entry(t => {
    store.overlay.tableColumnContextMenuInfo.set(null);
    const tableVe = VesCache.current.readNode(t.tablePath);
    if (tableVe != null) { newRecipeAttachedTo(store, tableVe); }
  });

  const columnSort = () => columnSortDirection(asContainerItem(tableItemShown()).orderChildrenBy, colNum());
  const setColumnSort = (descending: boolean) => entry(t => {
    const item = itemState.get(VeFns.veidFromPath(t.tablePath).itemId);
    if (item == null || !itemCanEdit(item) || t.colNum >= tableItemOf(t).numberOfVisibleColumns) {
      store.overlay.tableColumnContextMenuInfo.set(null);
      return;
    }
    // Choosing the order the table is in again turns sorting off: unlike alignment, it has an off state.
    const orderChildrenBy = columnSortDirection(asContainerItem(item).orderChildrenBy, t.colNum) == (descending ? "desc" : "asc")
      ? ""
      : formatSortOrder({ key: "value", col: t.colNum, descending });
    setSortOrder(store, asContainerItem(item), orderChildrenBy, "table-column-sort");
    store.overlay.tableColumnContextMenuInfo.set(null);
  })();

  const columnAlign = (): TableColumnAlign | null => tableItemShown().tableColumns[colNum()]?.align ?? null;
  const setColumnAlign = (align: TableColumnAlign | null) => entry(t => {
    if (!canChangeColumns(t)) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
    const item = tableItemOf(t);
    const column = item.tableColumns[t.colNum];
    // Left is implicit via absence.
    if (align == null) { delete column.align; } else { column.align = align; }
    finishChange("table-column-align", item);
  })();

  const deleteColumnHeaderOnly = entry(t => {
    if (!canChangeColumns(t) || t.colNum == 0) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
    const item = tableItemOf(t);
    item.tableColumns.splice(t.colNum, 1);
    item.numberOfVisibleColumns -= 1;
    finishChange("table-column-delete-header", item);
  });

  return (
    <div class="absolute"
         style={`left: ${menuPosPx().x}px; top: ${menuPosPx().y}px; ` +
                `z-index: ${Z_INDEX_GLOBAL_APP_OVERLAY};`}
         onMouseDown={mouseDownListener}>
      <div class={MENU_SURFACE_CLASS} style={`width: ${MENU_WIDTH_PX}px;`}>
        <div class="flex h-[26px] items-center px-[3px] text-[13px] text-neutral-600">
          <span class="mr-auto">Sort</span>
          <InfuIconButton icon="bi-arrow-up" highlighted={columnSort() == "asc"} clickHandler={() => setColumnSort(false)}
            title={columnSort() == "asc" ? "Stop sorting" : "Sort ascending"} />
          <InfuIconButton icon="bi-arrow-down" highlighted={columnSort() == "desc"} clickHandler={() => setColumnSort(true)}
            title={columnSort() == "desc" ? "Stop sorting" : "Sort descending"} />
        </div>
        <div class="flex h-[26px] items-center px-[3px] text-[13px] text-neutral-600">
          <span class="mr-auto">Align</span>
          <InfuIconButton icon="bi-text-left" highlighted={columnAlign() == null} clickHandler={() => setColumnAlign(null)} title="Align column left" />
          <InfuIconButton icon="bi-text-center" highlighted={columnAlign() == "center"} clickHandler={() => setColumnAlign("center")} title="Align column center" />
          <InfuIconButton icon="bi-text-right" highlighted={columnAlign() == "right"} clickHandler={() => setColumnAlign("right")} title="Align column right" />
        </div>
        <div class={MENU_SEPARATOR_CLASS} />
        <div class={`block ${menuItemClass()}`} onClick={newColToRight}>Insert column right</div>
        <div class={`block ${menuItemClass()}`} title="Add a heading without moving any cells" onClick={newHeaderOnlyToRight}>
          Insert heading right
        </div>
        <Show when={colNum() > 0}>
          <div class={MENU_SEPARATOR_CLASS} />
          <For each={recipes()}>{recipe =>
            <div class={`flex h-[26px] items-center ${menuItemClass()}`}>
              {/* Only the label applies: the button is inside the row, and its press would reach the row too. */}
              <span class="mr-auto min-w-0 grow truncate self-stretch flex items-center"
                    title="Add a work item using this recipe to each empty cell of this column"
                    onClick={() => applyHere(recipe.id, false)}>Apply “{recipeName(recipe)}”</span>
              <InfuIconButton icon="bi-play-fill" highlighted={false} title="Apply and run"
                clickHandler={() => applyHere(recipe.id, true)} />
            </div>
          }</For>
          <div class={`block ${menuItemClass()}`} title="A recipe attached to this table, for work items in its cells"
               onClick={newRecipe}>New recipe…</div>
        </Show>
        <Show when={colNum() > 0}>
          <div class={MENU_SEPARATOR_CLASS} />
          <div class={`block ${menuItemClass()}`} onClick={deleteColumn}>Delete column</div>
          <div class={`block ${menuItemClass()}`} title="Remove the heading without moving any cells" onClick={deleteColumnHeaderOnly}>
            Delete heading only
          </div>
        </Show>
      </div>
    </div>
  );
}

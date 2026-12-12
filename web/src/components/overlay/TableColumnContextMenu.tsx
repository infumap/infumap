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

import { fieldKey, fieldName } from "../../items/base/table-row";
import { Component, createSignal, For, Show } from "solid-js";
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
    itemState.sortChildren(item.id);
    requestArrange(store, reason);
    serverOrRemote.updateItem(item);
    store.overlay.tableColumnContextMenuInfo.set(null);
    store.touchToolbar();
  };

  const rejectCellChange = () => {
    const message = { text: "A row is linked or unavailable for editing. Change only the heading or insert a field instead.", type: TransientMessageType.Error };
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
  const MENU_WIDTH_PX = 226;
  const binding = () => tableItemShown().tableColumns[colNum()]?.field;
  const [editing, setEditing] = createSignal<"caption" | "bind" | "insert" | null>(null);
  const [draft, setDraft] = createSignal("");
  const beginEdit = (mode: NonNullable<ReturnType<typeof editing>>) => {
    setDraft(mode == "caption" ? tableItemShown().tableColumns[colNum()].name : mode == "bind" ? binding() ?? "" : "");
    setEditing(mode);
  };
  const conflict = () => {
    if (editing() == "caption") { return ""; }
    const name = fieldName(draft());
    if (!name) { return editing() == "insert" ? "Enter a field name." : ""; }
    const other = tableItemShown().tableColumns.findIndex((c, i) =>
      (editing() == "insert" || i != colNum()) && fieldKey(c.field ?? "") == fieldKey(name));
    return other < 0 ? "" : `Already bound to column ${other} (${tableItemShown().tableColumns[other].name}).`;
  };
  const menuHeightPx = () => editing() ? 200 :
    8 + 7 + 26 * (colNum() == 0 ? 6 : 9) + (colNum() == 0 ? 0 : 14 + 26 * (recipes().length + 1));
  const menuPosPx = () => ({
    x: Math.max(0, Math.min(posPx().x + 10, store.desktopBoundsPx().w - MENU_WIDTH_PX - 10)),
    y: Math.max(0, Math.min(posPx().y - 12, store.desktopBoundsPx().h - menuHeightPx() - 10)),
  });

  const unnamedBefore = (item: TabularItem, index: number) =>
    item.tableColumns.slice(1, index).filter(c => !c.field).length;

  const inserted = (item: TabularItem, index: number) => {
    item.numberOfVisibleColumns++;
    remapSortColumn(asContainerItem(item), col => col >= index ? col + 1 : col);
    if (item.origin == null) { remapColumnInputs(store, item.id, { inserted: index }); }
    finishChange("table-column-insert-right", item);
  };

  const saveEdit = () => {
    if (conflict()) { return; }
    const mode = editing();
    const name = fieldName(draft());
    entry(t => {
      if (!canChangeColumns(t)) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
      const item = tableItemOf(t);
      if (mode == "insert") {
        item.tableColumns.splice(t.colNum + 1, 0, { name, field: name, widthGr: 120 });
        inserted(item, t.colNum + 1);
        return;
      }
      const column = item.tableColumns[t.colNum];
      if (mode == "caption") { column.name = name; }
      if (mode == "bind" && t.colNum > 0) { column.field = name || null; }
      finishChange("table-column-edit", item);
    })();
  };

  // A heading-only edit keeps positional values in order. In a mixed table their
  // visual indices can still change as bound columns move past them.
  const editHeadings = (item: TabularItem, edit: () => void) => {
    const before = item.tableColumns.slice();
    edit();
    const after = item.tableColumns;
    const count = Math.max(before.length, after.length);
    const slots = Array.from({ length: count }, (_, i) => i).filter(i => !after[i]?.field);
    let slot = 0;
    const permutation = Array.from({ length: count }, (_, i) =>
      before[i]?.field ? after.indexOf(before[i]) : slots[slot++]);
    if (permutation.some((to, from) => to != from)) {
      remapSortColumn(asContainerItem(item), col => permutation[col] ?? col);
      if (item.origin == null) { remapColumnInputs(store, item.id, { permutation }); }
    }
    finishChange("table-edit-headings", item);
  };

  const moveField = (delta: number) => entry(t => {
    if (!canChangeColumns(t)) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
    const item = tableItemOf(t);
    const to = t.colNum + delta;
    if (to < 1 || to >= item.numberOfVisibleColumns || !item.tableColumns[t.colNum].field) { return; }
    editHeadings(item, () => item.tableColumns.splice(to, 0, ...item.tableColumns.splice(t.colNum, 1)));
  })();

  const newColToRight = entry(async t => {
    if (!canChangeColumns(t)) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
    const item = tableItemOf(t);
    const column = t.colNum;
    store.overlay.tableColumnContextMenuInfo.set(null);
    if (!await TableFns.insertEmptyColAt(item.id, unnamedBefore(item, column + 1), store)) { rejectCellChange(); return; }
    const insertHeaderIdx = Math.min(column + 1, item.tableColumns.length);
    item.tableColumns.splice(insertHeaderIdx, 0, { name: `col ${insertHeaderIdx}` , widthGr: 120 });
    inserted(item, insertHeaderIdx);
  });

  const newHeaderOnlyToRight = entry(t => {
    if (!canChangeColumns(t)) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
    const item = tableItemOf(t);
    const insertHeaderIdx = Math.min(t.colNum + 1, item.tableColumns.length);
    editHeadings(item, () => {
      item.tableColumns.splice(insertHeaderIdx, 0, { name: `col ${insertHeaderIdx}`, widthGr: 120 });
      item.numberOfVisibleColumns++;
    });
  });

  const deleteColumn = entry(async t => {
    if (!canChangeColumns(t) || t.colNum == 0) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
    const item = tableItemOf(t);
    const column = t.colNum;
    store.overlay.tableColumnContextMenuInfo.set(null);
    if (item.tableColumns[column].field) {
      if (!window.confirm("Remove this column? Its values stay in ▸N. Work inputs reading the whole column will be marked deleted.")) { return; }
    } else if (!await TableFns.removeColItemsAt(item.id, unnamedBefore(item, column), store)) {
      rejectCellChange();
      return;
    }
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
    if (item.tableColumns[t.colNum].field) { return; }
    editHeadings(item, () => {
      item.tableColumns.splice(t.colNum, 1);
      item.numberOfVisibleColumns--;
    });
  });

  return (
    <div class="absolute"
         style={`left: ${menuPosPx().x}px; top: ${menuPosPx().y}px; ` +
                `z-index: ${Z_INDEX_GLOBAL_APP_OVERLAY};`}
         onMouseDown={mouseDownListener}>
      <div class={MENU_SURFACE_CLASS} style={`width: ${MENU_WIDTH_PX}px; max-height: ${store.desktopBoundsPx().h - 20}px; overflow-y:auto;`}>
        <Show when={editing()}>
          <form class="p-2 text-[13px]" onSubmit={ev => { ev.preventDefault(); saveEdit(); }}
            on:keydown={ev => { ev.stopPropagation(); if (ev.key == "Escape") { setEditing(null); } }}>
            <label>{editing() == "caption" ? "Column caption" : "Attachment field"}
              <input ref={el => queueMicrotask(() => el.select())} class="block border rounded-control px-1 my-1 w-full"
                value={draft()} onInput={ev => setDraft(ev.currentTarget.value)} />
            </label>
            <p class="text-neutral-600">{editing() == "bind" ? "Leave blank for positional values. This may shift unnamed values. No attachments are renamed."
              : editing() == "insert" ? "Shows existing values with this name. You can edit the caption separately." : "Changes only the heading."}</p>
            <p class="text-red-700" role="alert">{conflict()}</p>
            <div class="flex justify-end gap-3 mt-2">
              <button type="button" onClick={() => setEditing(null)}>Cancel</button>
              <button type="submit" disabled={!!conflict()} class="font-semibold disabled:opacity-40">Save</button>
            </div>
          </form>
        </Show>
        <Show when={!editing()}>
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
          <div class={menuItemClass()} onClick={() => beginEdit("caption")}>Edit caption…</div>
          <Show when={colNum() > 0}>
            <div class={`truncate ${menuItemClass()}`} title={binding() ?? "Positional"} onClick={() => beginEdit("bind")}>
              {binding() ? `Change field “${binding()}”…` : "Bind field…"}
            </div>
          </Show>
          <div class={menuItemClass()} onClick={() => beginEdit("insert")}>Insert field right…</div>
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
            <Show when={binding()} fallback={
              <>
                <div class={menuItemClass()} onClick={deleteColumn}>Delete column</div>
                <div class={menuItemClass()} title="Remove the heading without moving any cells" onClick={deleteColumnHeaderOnly}>Delete heading only</div>
              </>
            }>
              <div class="flex h-[26px] items-center px-[3px] text-[13px] text-neutral-600">
                <span class="mr-auto">Move field</span>
                <Show when={colNum() > 1}><InfuIconButton icon="bi-arrow-left" highlighted={false} clickHandler={() => moveField(-1)} title="Move field left" /></Show>
                <Show when={colNum() + 1 < tableItemShown().numberOfVisibleColumns}><InfuIconButton icon="bi-arrow-right" highlighted={false} clickHandler={() => moveField(1)} title="Move field right" /></Show>
              </div>
              <div class={menuItemClass()} onClick={deleteColumn}>Remove column, keep values</div>
            </Show>
          </Show>
        </Show>
      </div>
    </div>
  );
}

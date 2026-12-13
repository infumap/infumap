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

import { rowFieldCounts, changeFieldPreview } from "../../input/table_cell";
import { changeTableColumns, ColumnChange } from "../../input/table_columns";
import { TableFieldChoices } from "./TableFieldChoices";
import { RenameTableField } from "./RenameTableField";
import { fieldName } from "../../items/base/table-row";
import { Component, createMemo, createSignal, createUniqueId, For, Show } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { MOUSE_LEFT } from "../../input/mouse_down";
import { Z_INDEX_GLOBAL_APP_OVERLAY } from "../../constants";
import { columnNameProblem, asTabularItem, isTabularItem, TableColumnAlign, TabularItem } from "../../items/base/tabular-item";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { asContainerItem } from "../../items/base/container-item";
import { columnSortDirection, formatSortOrder } from "../../items/base/sort-order";
import { setSortOrder } from "../../input/sort_order";
import { requestArrange } from "../../layout/arrange";
import { VeFns, isTableView } from "../../layout/visual-element";
import { VesCache } from "../../layout/ves-cache";
import { itemState } from "../../store/ItemState";
import { serverOrRemote } from "../../server";
import { answerVeMaybe, offerDetach, replacementPathMaybe } from "../../input/answer_detach";
import { answerHolderMaybe } from "../../items/work-item";
import { applyRecipe, attachedRecipes, recipeName } from "../../items/work-actions";
import { newRecipeAttachedTo } from "../../input/create";
import { InfuIconButton } from "../library/InfuIconButton";
import { DIALOG_INPUT_CLASS, DIALOG_NOTE_CLASS, dialogButtonClass, MENU_SEPARATOR_CLASS, MENU_SURFACE_CLASS, menuItemClass } from "../library/dialogStyle";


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

  const menuWidth = () => Math.min(store.desktopBoundsPx().w - 20, editing() == "rename" ? 400 : editing() ? 330 : 238);
  const fieldList = createUniqueId();
  const [editing, setEditing] = createSignal<"change" | "insert" | "rename" | null>(null);
  const [draft, setDraft] = createSignal("");
  const beginChange = () => {
    setDraft(colNum() == 0 ? tableItemShown().tableColumns[0].name : "");
    setEditing("change");
  };
  const conflict = () => colNum() == 0 ? "" : columnNameProblem(tableItemShown().tableColumns, draft());
  const counts = createMemo(() => {
    store.touchToolbarDependency();
    const target = store.overlay.tableColumnContextMenuInfo.get();
    return editing() == "change" && target && target.colNum > 0 ? rowFieldCounts(store, tableItemOf(target), target.tablePath)
      : new Map<string, { name: string, count: number }>();
  });
  const canRename = () => {
    const target = store.overlay.tableColumnContextMenuInfo.get();
    if (!target || target.colNum == 0 || !canChangeColumns(target)) { return false; }
    const table = tableItemOf(target);
    return !table.origin && !table.clientOnly && table.ownerId == store.user.getUserMaybe()?.userId && !answerHolderMaybe(table);
  };
  // Let the browser use the actual menu height, including wrapped field names,
  // filtered choices and expanded rename details. Keep the bottom on screen.
  const menuLeft = () => Math.max(0, Math.min(posPx().x + 10, store.desktopBoundsPx().w - menuWidth() - 10));
  const menuTop = () => Math.max(10, posPx().y - 12);
  const below = () => store.desktopBoundsPx().h - menuTop() - 10;

  const saveEdit = () => {
    if (conflict()) { return; }
    const name = fieldName(draft());
    entry(t => {
      if (!canChangeColumns(t)) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
      const item = tableItemOf(t);
      if (t.colNum > 0 && columnNameProblem(item.tableColumns, name)) { return; }
      item.tableColumns[t.colNum].name = name;
      finishChange("table-column-edit", item);
    })();
  };

  const change = (action: ColumnChange) => entry(t => {
    if (!canChangeColumns(t)) { store.overlay.tableColumnContextMenuInfo.set(null); return; }
    const item = tableItemOf(t);
    if (action.kind == "remove" &&
        !window.confirm(`Remove “${item.tableColumns[t.colNum].name}” from the table? Its values stay on the rows.`)) { return; }
    if (changeTableColumns(item, action)) { finishChange("table-column-" + action.kind, item); }
  })();

  // Recipes ---------------------------------------------------------------------------------------------------------

  // The table's attached recipes, where recipes for its columns are kept by convention. Applying one fills this
  // column's empty cells; the recipe's own dialog applies it elsewhere, or to one row.
  const recipes = () => colNum() == 0 ? [] : attachedRecipes(tableItemShown());
  const applyHere = (recipeId: string, run: boolean) => entry(t => {
    store.overlay.tableColumnContextMenuInfo.set(null);
    const table = tableItemOf(t);
    const field = table.tableColumns[t.colNum]?.name;
    if (t.colNum > 0 && field) { void applyRecipe(store, recipeId, { containerId: table.id, field }, run); }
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

  return (
    <div class="absolute cursor-default"
         style={`left: ${menuLeft()}px; top: ${menuTop()}px; transform: translateY(min(0px, calc(${below()}px - 100%))); ` +
                `z-index: ${Z_INDEX_GLOBAL_APP_OVERLAY};`}
         onMouseDown={mouseDownListener}
         on:keydown={ev => {
           if (ev.key == "Escape") {
             ev.stopPropagation();
             if (editing()) { setEditing(null); } else { store.overlay.tableColumnContextMenuInfo.set(null); }
           }
         }}>
      <div class={MENU_SURFACE_CLASS} style={`width: ${menuWidth()}px; max-height: ${store.desktopBoundsPx().h - 20}px; overflow-y:auto;`}>
        <Show when={editing() == "rename"}>
          <RenameTableField table={tableItemShown()} column={colNum()} cancel={() => setEditing(null)} />
        </Show>
        <Show when={editing() == "insert"}>
          <div class="p-2 space-y-2 text-[13px]">
            <div class="flex items-center gap-2">
              <span class="font-medium flex-1 min-w-0 truncate">Add after “{tableItemShown().tableColumns[colNum()].name || "Row heading"}”</span>
              <button type="button" class={dialogButtonClass()} onClick={() => setEditing(null)}>Back</button>
            </div>
            <TableFieldChoices table={tableItemShown()} path={store.overlay.tableColumnContextMenuInfo.get()!.tablePath}
              show={index => change({ kind: "show", index, at: colNum() + 1 })}
              add={name => change({ kind: "add", name, at: colNum() + 1 })} />
          </div>
        </Show>
        <Show when={editing() == "change"}>
          <form class="p-2 text-[13px] space-y-2" onSubmit={ev => { ev.preventDefault(); saveEdit(); }}
            on:keydown={ev => { ev.stopPropagation(); if (ev.key == "Escape") { setEditing(null); } }}>
            <label class="block break-words">{colNum() == 0 ? "Row heading" : `Show a different field instead of “${tableItemShown().tableColumns[colNum()].name}”`}
              <input list={colNum() > 0 ? fieldList : undefined} placeholder={colNum() > 0 ? "Choose or enter a field" : undefined}
                ref={el => queueMicrotask(() => el.select())} class={`block mt-1 w-full ${DIALOG_INPUT_CLASS}`}
                value={draft()} onInput={ev => setDraft(ev.currentTarget.value)} />
            </label>
            <datalist id={fieldList}>
              <For each={Array.from(counts().values()).filter(f => !columnNameProblem(tableItemShown().tableColumns, f.name))}>
                {f => <option value={f.name}>{f.count} rows</option>}
              </For>
            </datalist>
            <Show when={colNum() > 0}>
              <p class="text-neutral-600">{conflict() ? "Only this view changes. Attachments keep their names."
                : changeFieldPreview(counts(), tableItemShown().tableColumns[colNum()].name, draft())}</p>
              <Show when={draft() && conflict()}><p class="text-red-700" role="alert">{conflict()}</p></Show>
            </Show>
            <div class="flex justify-end gap-2">
              <button type="button" class={dialogButtonClass()} onClick={() => setEditing(null)}>Cancel</button>
              <button type="submit" disabled={!!conflict()} class={dialogButtonClass(true)}>{colNum() == 0 ? "Save" : "Switch field"}</button>
            </div>
          </form>
        </Show>
        <Show when={!editing()}>
          <Show when={canRename()}>
            <button type="button" class={menuItemClass()} onClick={() => setEditing("rename")}>
              Rename field…
              <span class={`block ${DIALOG_NOTE_CLASS}`}>Change the field name on rows</span>
            </button>
          </Show>
          <button type="button" class={menuItemClass()} onClick={beginChange}>
            {colNum() == 0 ? "Edit row heading…" : "Show another field…"}
            <Show when={colNum() > 0}><span class={`block ${DIALOG_NOTE_CLASS}`}>Change this view only</span></Show>
          </button>
          <button type="button" class={menuItemClass()} onClick={() => setEditing("insert")}>Add column to the right…</button>
          <div class={MENU_SEPARATOR_CLASS} />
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
          <Show when={colNum() > 0}>
            <div class={MENU_SEPARATOR_CLASS} />
            <For each={recipes()}>{recipe =>
              <div class={`flex h-[26px] items-center ${menuItemClass()}`}>
                {/* Only the label applies: the button is inside the row, and its press would reach the row too. */}
                <span class="mr-auto min-w-0 grow truncate self-stretch flex items-center"
                      title="Fill this field on direct rows, skipping links and occupied values"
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
            <div class="flex h-[26px] items-center px-[3px] text-[13px] text-neutral-600">
              <span class="mr-auto">Move field</span>
              <Show when={colNum() > 1}><InfuIconButton icon="bi-arrow-left" highlighted={false} clickHandler={() => change({ kind: "move", index: colNum(), delta: -1 })} title="Move field left" /></Show>
              <Show when={colNum() + 1 < tableItemShown().numberOfVisibleColumns}><InfuIconButton icon="bi-arrow-right" highlighted={false} clickHandler={() => change({ kind: "move", index: colNum(), delta: 1 })} title="Move field right" /></Show>
            </div>
            <div class={menuItemClass()} onClick={() => change({ kind: "hide", index: colNum() })}>Hide column</div>
            <div class={menuItemClass()} onClick={() => change({ kind: "remove", index: colNum() })}>Remove column, keep values</div>
          </Show>
        </Show>
      </div>
    </div>
  );
}

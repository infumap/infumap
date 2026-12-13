/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, For, Show, createSignal, createUniqueId } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { rowFieldCounts } from "../../input/table_cell";
import { fieldName } from "../../items/base/table-row";
import { columnNameProblem } from "../../items/base/tabular-item";
import { PageItem } from "../../items/page-item";
import { TableItem, asTableItem } from "../../items/table-item";
import { remapSortColumn } from "../../input/sort_order";
import { getToolbarFocusItem } from "./toolbarFocus";
import { ToolbarDialogStepper, closeToolbarDialog, toolbarDialogContentRef, toolbarDialogItemChanged } from "./toolbarDialog";


export const TABLE_COLUMNS_POPUP_WIDTH_PX = 220;
export const TABLE_COLUMNS_POPUP_HEIGHT_PX = 50;

export const MIN_TABLE_COLUMNS = 1;
export const MAX_TABLE_COLUMNS = 20;
const NEW_COLUMN_WIDTH_GR = 120;

/** Reveal stored settings first. A multi-step increase is staged until every new
 * field has a valid name so cancelling cannot leave auto-generated columns behind. */
export const TableColumnStepper: Component<{ item: () => TableItem | PageItem }> = props => {
  const store = useStore();
  const list = createUniqueId();
  const [columns, setColumns] = createSignal(props.item().numberOfVisibleColumns);
  const [requested, setRequested] = createSignal(0);
  const [pending, setPending] = createSignal<string[]>([]);
  const [draft, setDraft] = createSignal("");
  const candidates = () => [...props.item().tableColumns, ...pending().map(name => ({ name, widthGr: NEW_COLUMN_WIDTH_GR }))];
  const problem = () => columnNameProblem(candidates(), draft());
  const cancel = () => { setRequested(0); setPending([]); setDraft(""); };
  const apply = (count: number) => {
    const item = props.item();
    const value = Math.max(MIN_TABLE_COLUMNS, Math.min(MAX_TABLE_COLUMNS, Math.round(count)));
    if (value > item.tableColumns.length) { setRequested(value); return; }
    if (value == item.numberOfVisibleColumns && value == columns()) { return; }
    item.numberOfVisibleColumns = value;
    remapSortColumn(item, col => col >= value ? null : col);
    setColumns(value);
    toolbarDialogItemChanged(store, item, "toolbar-table-columns");
  };
  const add = () => {
    if (problem()) { return; }
    const item = props.item();
    const names = [...pending(), fieldName(draft())];
    if (item.tableColumns.length + names.length < requested()) {
      setPending(names);
      setDraft("");
      return;
    }
    const next = [...item.tableColumns];
    for (const name of names) {
      if (columnNameProblem(next, name)) { cancel(); return; }
      next.push({ name, widthGr: NEW_COLUMN_WIDTH_GR });
    }
    if (next.length == requested()) {
      item.tableColumns = next;
      apply(next.length);
    }
    cancel();
  };
  return (
    <Show when={requested()} fallback={
      <ToolbarDialogStepper label="Columns" value={columns} apply={apply} min={MIN_TABLE_COLUMNS} max={MAX_TABLE_COLUMNS}
        decreaseLabel="Fewer columns" increaseLabel="More columns" />
    }>
      <form class="text-[13px]" onSubmit={ev => { ev.preventDefault(); add(); }}
        on:keydown={ev => { ev.stopPropagation(); if (ev.key == "Escape") { cancel(); } }}>
        <label>Field for column {candidates().length + 1} of {requested()}
          <input ref={el => queueMicrotask(() => el.focus())} list={list} class="my-1 block w-full rounded-control border p-1"
            value={draft()} onInput={ev => setDraft(ev.currentTarget.value)} />
        </label>
        <datalist id={list}>
          <For each={Array.from(rowFieldCounts(store, props.item()).values()).filter(f => !columnNameProblem(candidates(), f.name))}>
            {f => <option value={f.name} />}
          </For>
        </datalist>
        <Show when={draft() && problem()}><p class="text-red-700" role="alert">{problem()}</p></Show>
        <div class="flex justify-end gap-3 mt-2">
          <button type="button" onClick={cancel}>Cancel</button>
          <button type="submit" disabled={!!problem()} class="font-semibold disabled:opacity-40">
            {candidates().length + 1 == requested() ? "Save" : "Next"}
          </button>
        </div>
      </form>
    </Show>
  );
};

/**
 * Sets the number of columns of a table item. A whole number in a small range, so a stepper, the same as for a table
 * page, rather than a slider, which is hard to set to an exact value.
 */
export const Toolbar_TableColumnsPopup: Component = () => {
  const store = useStore();
  const tableItem = () => asTableItem(getToolbarFocusItem(store));
  return (
    <div ref={el => toolbarDialogContentRef(el)} class="p-3"
      onKeyDown={ev => { if (ev.key == "Escape") { ev.stopPropagation(); closeToolbarDialog(store); } }}>
      <TableColumnStepper item={tableItem} />
    </div>
  );
}

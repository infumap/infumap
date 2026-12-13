/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, createMemo, createSignal, For, Show } from "solid-js";
import { rowFieldCounts } from "../../input/table_cell";
import { columnNameProblem, TabularItem } from "../../items/base/tabular-item";
import { fieldKey, fieldName } from "../../items/base/table-row";
import { useStore } from "../../store/StoreProvider";
import { DIALOG_INPUT_CLASS, DIALOG_LABEL_CLASS, DIALOG_NOTE_CLASS, dialogButtonClass, dialogIconButtonClass, menuItemClass } from "../library/dialogStyle";

/** A hidden column has saved settings. Other fields come from loaded rows and
 * need a new column, even though their values already exist. */
export const TableFieldChoices: Component<{
  table: TabularItem,
  path?: string,
  show: (index: number) => void,
  add: (name: string) => void,
  remove?: (index: number) => void,
}> = props => {
  const store = useStore();
  const [creating, setCreating] = createSignal(false);
  const [draft, setDraft] = createSignal("");
  const [filter, setFilter] = createSignal("");
  const choices = createMemo(() => {
    store.touchToolbarDependency();
    const table = props.table;
    const counts = rowFieldCounts(store, table, props.path);
    const hidden = table.tableColumns.slice(table.numberOfVisibleColumns);
    const configured = new Set(table.tableColumns.slice(1).map(c => fieldKey(c.name)));
    const available = [...counts.values()].filter(f => !configured.has(fieldKey(f.name)))
      .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
    return { hidden, available };
  });
  const matches = (name: string) => fieldKey(name).includes(fieldKey(fieldName(filter())));
  const hidden = () => choices().hidden.filter(c => matches(c.name));
  const available = () => choices().available.filter(f => matches(f.name));
  const existing = () => choices().available.find(f => fieldKey(f.name) == fieldKey(fieldName(draft())));
  const problem = () => {
    const hidden = choices().hidden.find(c => fieldKey(c.name) == fieldKey(fieldName(draft())));
    return hidden ? "This column is hidden. Choose Show to restore it." : columnNameProblem(props.table.tableColumns, draft());
  };
  const finish = () => { setCreating(false); setDraft(""); setFilter(""); };
  const add = (name: string) => { props.add(name); finish(); };

  return (
    <div class="space-y-2">
      <Show when={!creating() && (filter() || choices().hidden.length + choices().available.length > 8)}>
        <input class={`${DIALOG_INPUT_CLASS} w-full`} placeholder="Find a field" aria-label="Find a field"
          value={filter()} onInput={ev => setFilter(ev.currentTarget.value)} on:keydown={ev => {
            if (ev.key != "Escape") { ev.stopPropagation(); }
          }} />
        <Show when={!hidden().length && !available().length}><div class={DIALOG_NOTE_CLASS}>No matching fields</div></Show>
      </Show>
      <Show when={hidden().length}>
        <div>
          <div class={DIALOG_LABEL_CLASS}>Hidden columns</div>
          <div class="max-h-[150px] overflow-y-auto">
            <For each={hidden()}>{column =>
              <div class="flex items-center min-h-[30px] gap-1">
                <span class="min-w-0 flex-1 truncate text-[13px]" title={column.name}>{column.name}</span>
                <button type="button" class={dialogButtonClass()} aria-label={`Show ${column.name}`}
                  onClick={() => { props.show(props.table.tableColumns.indexOf(column)); finish(); }}>Show</button>
                <Show when={props.remove}>{remove =>
                  <button type="button" class={dialogIconButtonClass()} title="Remove column settings and keep values"
                    aria-label={`Remove ${column.name} and keep values`}
                    onClick={() => remove()(props.table.tableColumns.indexOf(column))}><i class="bi-trash" /></button>
                }</Show>
              </div>
            }</For>
          </div>
        </div>
      </Show>
      <Show when={available().length}>
        <div>
          <div class={DIALOG_LABEL_CLASS}>Other fields in loaded rows</div>
          <div class="max-h-[140px] overflow-y-auto">
            <For each={available()}>{field =>
              <button type="button" class={`flex gap-2 items-center ${menuItemClass()}`} aria-label={`Add ${field.name}`}
                onClick={() => add(field.name)}>
                <i class="bi-plus-lg text-[12px]" />
                <span class="min-w-0 flex-1 truncate" title={field.name}>{field.name}</span>
                <span class={DIALOG_NOTE_CLASS}>{field.count} {field.count == 1 ? "row" : "rows"}</span>
              </button>
            }</For>
          </div>
        </div>
      </Show>
      <Show when={creating()} fallback={
        <button type="button" class={dialogButtonClass()} onClick={() => { setDraft(filter()); setFilter(""); setCreating(true); }}>
          <i class="bi-plus-lg mr-1" />New field…
        </button>
      }>
        <form class="space-y-1" onSubmit={ev => { ev.preventDefault(); if (!problem()) { add(existing()?.name ?? fieldName(draft())); } }}
          on:keydown={ev => { ev.stopPropagation(); if (ev.key == "Escape") { finish(); } }}>
          <label class={DIALOG_LABEL_CLASS}>Field name
            <input class={`${DIALOG_INPUT_CLASS} mt-1 w-full`} value={draft()} ref={el => queueMicrotask(() => el.focus())}
              onInput={ev => setDraft(ev.currentTarget.value)} />
          </label>
          <Show when={existing()}>{field =>
            <p class={DIALOG_NOTE_CLASS}>This will show “{field().name}” from {field().count} loaded {field().count == 1 ? "row" : "rows"}.</p>
          }</Show>
          <Show when={draft() && problem()}><p class="text-[12px] text-red-700" role="alert">{problem()}</p></Show>
          <div class="flex justify-end gap-2">
            <button type="button" class={dialogButtonClass()} onClick={finish}>Cancel</button>
            <button type="submit" class={dialogButtonClass(true)} disabled={!!problem()}>Add column</button>
          </div>
        </form>
      </Show>
    </div>
  );
};

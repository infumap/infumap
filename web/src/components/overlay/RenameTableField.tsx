/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, For, Show, createSignal } from "solid-js";
import { asTabularItem, columnNameProblem, isTabularItem, TabularItem } from "../../items/base/tabular-item";
import { fieldKey, fieldName } from "../../items/base/table-row";
import { requestArrange } from "../../layout/arrange";
import { FieldRenamePreview, requestContainerSyncSoon, server } from "../../server";
import { itemState } from "../../store/ItemState";
import { useStore } from "../../store/StoreProvider";

const Details: Component<{ label: string, entries: string[] }> = props => (
  <Show when={props.entries.length}>
    <details class="my-1">
      <summary class="cursor-pointer">{props.label} ({props.entries.length})</summary>
      <ul class="pl-4 list-disc break-words"><For each={props.entries}>{entry => <li>{entry}</li>}</For></ul>
    </details>
  </Show>
);

export const RenameTableField: Component<{ table: TabularItem, column: number, cancel: () => void }> = props => {
  const store = useStore();
  const info = store.overlay.tableColumnContextMenuInfo.get();
  const tableId = props.table.id;
  const column = props.column;
  const from = props.table.tableColumns[column].name;
  const [draft, setDraft] = createSignal(from);
  const [links, setLinks] = createSignal(false);
  const [preview, setPreview] = createSignal<FieldRenamePreview>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const problem = () => columnNameProblem(props.table.tableColumns, draft(), column);
  const reset = () => { setPreview(undefined); setError(""); };
  const submit = async (confirm?: string) => {
    const to = fieldName(draft());
    if (busy() || problem() || from == to) { return; }
    setBusy(true);
    setError("");
    try {
      if (!await store.textEdit.flush()) { setError("Save pending edits first."); return; }
      if (store.overlay.tableColumnContextMenuInfo.get() !== info) { return; }
      const result = await server.renameTableField({ tableId, column, from, to, includeLinks: links(), confirm });
      if (!result.applied) {
        setPreview(result);
        if (confirm) { setError("The scope changed. Review the updated preview."); }
        return;
      }
      // Apply only the confirmed changes. A link target need not be loaded here.
      const table = itemState.get(tableId);
      if (table && isTabularItem(table)) {
        const heading = asTabularItem(table).tableColumns[column];
        if (heading?.name == from) { heading.name = to; }
        for (const id of result.values) {
          const value = itemState.get(id);
          if (value?.field && fieldKey(value.field) == fieldKey(from)) {
            value.field = to;
            itemState.sortAttachments(value.parentId);
          }
        }
        itemState.sortChildren(tableId);
      }
      if (store.overlay.tableColumnContextMenuInfo.get() === info) { store.overlay.tableColumnContextMenuInfo.set(null); }
      store.touchToolbar();
      requestArrange(store, "rename-table-field");
      requestContainerSyncSoon(store);
    } catch {
      setPreview(undefined);
      setError("Could not verify the rename. Refresh the table before trying again.");
      requestContainerSyncSoon(store);
    } finally {
      setBusy(false);
    }
  };

  return (
    <form class="p-3 text-[13px] space-y-2" onSubmit={ev => { ev.preventDefault(); if (!preview()) { void submit(); } }}
      on:keydown={ev => { ev.stopPropagation(); if (!busy() && ev.key == "Escape") { props.cancel(); } }}>
      <label>Rename “{from}” and its values
        <input ref={el => queueMicrotask(() => el.select())} disabled={busy()} value={draft()}
          class="block border rounded-control p-1 mt-1 w-full" onInput={ev => { setDraft(ev.currentTarget.value); reset(); }} />
      </label>
      <p>Direct rows are included. Expanding a row does not include its children.</p>
      <label class="block">
        <input type="checkbox" checked={links()} disabled={busy()} onChange={ev => { setLinks(ev.currentTarget.checked); reset(); }} />
        {" "}Also rename values on linked items I own
      </label>
      <Show when={preview()}>{p => <>
        <p>{p().directRows} direct rows and {p().linkedRows} links. {p().excludedLinks} links are unavailable.
          {" "}{p().values.length} distinct values will be renamed. {p().existing} rows already use the new name alone.</p>
        <Show when={p().linkedRows && !links()}>
          <p>Links may lose the displayed value. If the same item is also a direct row, it is renamed once.</p>
        </Show>
        <Details label={links() ? "Linked targets included" : "Eligible linked targets"} entries={p().linkedTargets} />
        <Show when={p().conflicts.length}>
          <p class="text-red-700">Resolve these conflicts before renaming.</p>
          <For each={p().conflicts}>{text => <p class="break-words">{text}</p>}</For>
        </Show>
        <p>Other views and recipe inputs keep their names. They may show different values or lose inputs.</p>
        <Details label="Other affected views" entries={p().otherViews} />
        <Details label="Work and recipe references to review" entries={p().references} />
      </>}</Show>
      <p role="alert" class="text-red-700">{problem() || error()}</p>
      <div class="flex justify-end gap-3">
        <button type="button" disabled={busy()} onClick={props.cancel}>Cancel</button>
        <Show when={preview()} fallback={
          <button type="submit" class="font-semibold disabled:opacity-40" disabled={busy() || !!problem() || fieldName(draft()) == from}>Preview rename</button>
        }>{p =>
          <button type="button" class="font-semibold disabled:opacity-40" disabled={busy() || p().conflicts.length > 0}
            onClick={() => void submit(p().token)}>Rename field</button>
        }</Show>
      </div>
    </form>
  );
};

/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, For, Show, createSignal } from "solid-js";
import { asTabularItem, columnNameProblem, isTabularItem, TabularItem } from "../../items/base/tabular-item";
import { fieldKey, fieldName } from "../../items/base/table-row";
import { requestArrange } from "../../layout/arrange";
import { FieldRenamePreview, requestContainerSyncSoon, server } from "../../server";
import { itemState } from "../../store/ItemState";
import { useStore } from "../../store/StoreProvider";
import { DIALOG_INPUT_CLASS, DIALOG_PRIMARY_BUTTON_CLASS, dialogButtonClass } from "../library/dialogStyle";

const LARGE_RENAME_THRESHOLD = 25;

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
    <form role="dialog" aria-label="Rename field" class="p-3 text-[13px] space-y-2 break-words"
      onSubmit={ev => { ev.preventDefault(); if (!preview()) { void submit(); } }}
      on:keydown={ev => { ev.stopPropagation(); if (!busy() && ev.key == "Escape") { props.cancel(); } }}>
      <label class="block font-medium">Rename field “{from}”
        <input ref={el => queueMicrotask(() => el.select())} disabled={busy()} value={draft()}
          class={`block mt-1 w-full font-normal ${DIALOG_INPUT_CLASS}`} onInput={ev => { setDraft(ev.currentTarget.value); reset(); }} />
      </label>
      <p>This changes the heading and the field name on direct rows. Nested rows are excluded.</p>
      <label class="block">
        <input type="checkbox" checked={links()} disabled={busy()} onChange={ev => { setLinks(ev.currentTarget.checked); reset(); }} />
        {" "}Include linked items I own
      </label>
      <Show when={preview()}>{p => <>
        <Show when={p().values.length > LARGE_RENAME_THRESHOLD} fallback={
          <p class="font-medium" role="status">{p().values.length == 0 ? "Only the heading will change."
            : `The heading and ${p().values.length} ${p().values.length == 1 ? "attachment" : "attachments"} will change.`}</p>
        }>
          <div role="alert" class="rounded-control border border-amber-300 bg-amber-50 p-2 text-amber-900">
            <div class="font-semibold"><i class="bi-exclamation-triangle mr-1" />This changes {p().values.length} attachments</div>
            The field “{from}” will become “{fieldName(draft())}” on each of them, everywhere those items appear.
          </div>
        </Show>
        <p>Checked {p().directRows} direct {p().directRows == 1 ? "row" : "rows"} and {p().linkedRows} {p().linkedRows == 1 ? "link" : "links"}.
          <Show when={p().excludedLinks > 0}> {p().excludedLinks} unavailable.</Show>
          <Show when={p().existing > 0}> {p().existing} already use the new field alone.</Show>
        </p>
        <Show when={p().linkedRows > 0 && !links()}>
          <p>Linked rows may appear empty after the rename. Items also present as direct rows are renamed once.</p>
        </Show>
        <Details label={links() ? "Linked targets included" : "Eligible linked targets"} entries={p().linkedTargets} />
        <Show when={p().conflicts.length > 0}>
          <p class="text-red-700">Resolve these conflicts before renaming.</p>
          <For each={p().conflicts}>{text => <p>{text}</p>}</For>
        </Show>
        <p>Other views and recipe inputs keep their field names. They may show different values or lose inputs.</p>
        <Details label="Other affected views" entries={p().otherViews} />
        <Details label="Work and recipe references to review" entries={p().references} />
      </>}</Show>
      <Show when={problem() || error()}><p role="alert" class="text-red-700">{problem() || error()}</p></Show>
      <div class="flex flex-wrap justify-end gap-2">
        <button type="button" class={dialogButtonClass()} disabled={busy()} onClick={props.cancel}>Cancel</button>
        <Show when={preview()} fallback={
          <button type="submit" class={DIALOG_PRIMARY_BUTTON_CLASS} disabled={busy() || !!problem() || fieldName(draft()) == from}>
            {busy() ? "Checking…" : "Preview rename"}
          </button>
        }>{p =>
          <button type="button" class={DIALOG_PRIMARY_BUTTON_CLASS} disabled={busy() || p().conflicts.length > 0}
            onClick={() => void submit(p().token)}>
            {busy() ? "Renaming…" : p().values.length > LARGE_RENAME_THRESHOLD
              ? `Rename field on ${p().values.length} attachments` : "Rename field"}
          </button>
        }</Show>
      </div>
    </form>
  );
};

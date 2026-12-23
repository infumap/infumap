/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, createSignal, onMount, Show } from "solid-js";
import { applyColumnDeletion } from "../../input/table_columns";
import type { TabularItem } from "../../items/base/tabular-item";
import { requestArrange } from "../../layout/arrange";
import { ColumnDeletePreview, requestContainerSyncSoon, server } from "../../server";
import { useStore } from "../../store/StoreProvider";
import { dialogButtonClass } from "../library/dialogStyle";

export const DeleteTableColumn: Component<{ table: TabularItem, column: number, cancel: () => void }> = props => {
  const store = useStore();
  const info = store.overlay.tableColumnContextMenuInfo.get();
  const tableId = props.table.id;
  const column = props.column;
  const name = props.table.tableColumns[column].name;
  const [preview, setPreview] = createSignal<ColumnDeletePreview>();
  const [deleting, setDeleting] = createSignal(false);
  const [error, setError] = createSignal("");

  const submit = async (confirm?: string) => {
    if (deleting()) { return; }
    setDeleting(!!confirm);
    setError("");
    try {
      if (!await store.textEdit.flush()) { setError("Save pending edits first."); return; }
      if (store.overlay.tableColumnContextMenuInfo.get() !== info) { return; }
      const result = await server.deleteTableColumn({ tableId, column, name, confirm });
      if (!result.applied) {
        setPreview(result);
        if (confirm) { setError("The column changed. Review the updated count before deleting."); }
        return;
      }

      const removed = new Set(result.values);
      applyColumnDeletion(tableId, column, name, removed);
      const selected = store.overlay.selectedVeids.get();
      const remaining = selected.filter(v => !removed.has(v.linkIdMaybe ?? v.itemId));
      if (remaining.length != selected.length) { store.overlay.selectedVeids.set(remaining); }
      if (store.overlay.tableColumnContextMenuInfo.get() === info) { store.overlay.tableColumnContextMenuInfo.set(null); }
      store.touchToolbar();
      requestArrange(store, "delete-table-column");
      requestContainerSyncSoon(store);
    } catch {
      setPreview(undefined);
      setError(confirm ? "Could not verify the deletion. Refresh the table before trying again."
        : "Could not check this column. Make sure the table and its values are editable.");
      requestContainerSyncSoon(store);
    } finally {
      setDeleting(false);
    }
  };
  onMount(() => void submit());

  return (
    <div role="dialog" aria-label="Delete column" class="p-3 text-[13px] space-y-2 break-words"
      on:keydown={ev => { ev.stopPropagation(); if (!deleting() && ev.key == "Escape") { props.cancel(); } }}>
      <p class="font-medium">Delete column “{name}”?</p>
      <Show when={preview()} fallback={!error() && <p role="status">Checking attachments…</p>}>{p => <>
        <p role="status">{p().values.length == 0 ? "Only the heading will be removed."
          : `This moves ${p().values.length} ${p().values.length == 1 ? "attachment" : "attachments"} from direct rows to Trash.`}</p>
        <p>All rows are kept. Infumap skips nested rows and links to other rows.</p>
        <Show when={p().recipeUsers > 0}>
          <p role="alert" class="text-red-700">
            {p().recipeUsers} {p().recipeUsers == 1 ? "work item depends" : "work items depend"} on recipes in this column
            and cannot run while those recipes are in Trash.
          </p>
        </Show>
      </>}</Show>
      <Show when={error()}><p role="alert" class="text-red-700">{error()}</p></Show>
      <div class="flex justify-end gap-2">
        <button type="button" ref={el => queueMicrotask(() => el.focus())} class={dialogButtonClass()}
          disabled={deleting()} onClick={props.cancel}>Cancel</button>
        <button type="button" class={`${dialogButtonClass()} enabled:text-red-700`} disabled={deleting() || !preview()}
          onClick={() => void submit(preview()!.token)}>{deleting() ? "Deleting…" : "Delete column"}</button>
      </div>
    </div>
  );
};

/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, createMemo, For, Show } from "solid-js";
import { GRID_SIZE } from "../../constants";
import { changeTableColumns, ColumnChange } from "../../input/table_columns";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { PageItem } from "../../items/page-item";
import { TableFns, TableItem, asTableItem } from "../../items/table-item";
import { isTableView } from "../../layout/visual-element";
import { VesCache } from "../../layout/ves-cache";
import { useStore } from "../../store/StoreProvider";
import { DIALOG_LABEL_CLASS, DIALOG_NOTE_CLASS, DialogHeader, dialogButtonClass, dialogIconButtonClass } from "../library/dialogStyle";
import { TableFieldChoices } from "../overlay/TableFieldChoices";
import { getToolbarFocusItem, getToolbarFocusPathMaybe } from "./toolbarFocus";
import { closeToolbarDialog, toolbarDialogContentRef, toolbarDialogItemChanged } from "./toolbarDialog";

export const TABLE_COLUMNS_POPUP_WIDTH_PX = 340;
export const TABLE_COLUMNS_POPUP_HEIGHT_PX = 260;

export const TableColumnManager: Component<{ item: () => TableItem | PageItem }> = props => {
  const store = useStore();
  const path = () => getToolbarFocusPathMaybe(store) ?? undefined;
  const columns = createMemo(() => {
    store.touchToolbarDependency();
    const item = props.item();
    const focusPath = path();
    const view = focusPath ? VesCache.current.readNode(focusPath) : null;
    const enabled = item.tableColumns.slice(0, item.numberOfVisibleColumns);
    if (!view || view.displayItem.id != item.id || !isTableView(view)) {
      return { enabled, fit: enabled.length, widthBl: 0 };
    }
    return { enabled, fit: TableFns.visibleColumnCount(view), widthBl: view.tableWidthBl ?? 0 };
  });
  const fitColumns = () => {
    const table = props.item();
    const { enabled, widthBl } = columns();
    if (!itemCanEdit(table) || widthBl < enabled.length) { return; }
    // Keep one block per column, as when dragging a divider. Reduce the extra
    // width proportionally and leave the last column to fill the remaining space.
    const preceding = enabled.slice(0, -1);
    const extra = preceding.reduce((sum, column) => sum + Math.max(0, column.widthGr - GRID_SIZE), 0);
    if (!extra) { return; }
    const scale = (widthBl - enabled.length) * GRID_SIZE / extra;
    for (const column of preceding) {
      column.widthGr = GRID_SIZE + Math.floor(Math.max(0, column.widthGr - GRID_SIZE) * scale);
    }
    toolbarDialogItemChanged(store, table, "toolbar-fit-table-columns");
  };
  const change = (action: ColumnChange) => {
    const table = props.item();
    if (!itemCanEdit(table)) { return; }
    if (action.kind == "remove") {
      const column = table.tableColumns[action.index];
      if (!column || !window.confirm(`Remove the saved column “${column.name}”? Its values stay on the rows.`)) { return; }
    }
    if (changeTableColumns(table, action)) { toolbarDialogItemChanged(store, table, "toolbar-table-columns"); }
  };

  return (
    <div class="p-3 space-y-2">
      <div>
        <div class={DIALOG_LABEL_CLASS}>Column order</div>
        <div class="max-h-[180px] overflow-y-auto">
          <For each={columns().enabled}>{(column, index) =>
            <div class="flex items-center gap-1 min-h-[30px] text-[13px]">
              <span class="min-w-0 flex-1 truncate" title={column.name}>{column.name || "Untitled"}</span>
              <Show when={index() >= columns().fit}><span class="text-[11px] text-amber-800">Out of view</span></Show>
              <Show when={index() > 0} fallback={<span class={DIALOG_NOTE_CLASS}>Row heading</span>}>
                <button type="button" class={dialogIconButtonClass()} title="Move left" aria-label={`Move ${column.name} left`}
                  disabled={index() == 1} onClick={() => change({ kind: "move", index: index(), delta: -1 })}><i class="bi-arrow-up" /></button>
                <button type="button" class={dialogIconButtonClass()} title="Move right" aria-label={`Move ${column.name} right`}
                  disabled={index() == columns().enabled.length - 1} onClick={() => change({ kind: "move", index: index(), delta: 1 })}><i class="bi-arrow-down" /></button>
                <button type="button" class={dialogButtonClass()} aria-label={`Hide ${column.name}`}
                  onClick={() => change({ kind: "hide", index: index() })}>Hide</button>
              </Show>
            </div>
          }</For>
        </div>
        <Show when={columns().fit < columns().enabled.length}>
          <div class="mt-1 flex items-center gap-2 text-[12px] text-amber-800" role="status">
            <Show when={columns().widthBl >= columns().enabled.length}
              fallback="Some columns don’t fit. Move them up, hide others or widen the table.">
              <span class="flex-1">Narrow the earlier columns to show all {columns().enabled.length}.</span>
              <button type="button" class={dialogButtonClass()} onClick={fitColumns}>Fit columns</button>
            </Show>
          </div>
        </Show>
      </div>
      <div class="border-t border-chrome-line pt-2">
        <TableFieldChoices table={props.item()} path={path()} add={name => change({ kind: "add", name })}
          show={index => change({ kind: "show", index })} remove={index => change({ kind: "remove", index })} />
      </div>
    </div>
  );
};

export const Toolbar_TableColumnsPopup: Component = () => {
  const store = useStore();
  return (
    <div ref={el => toolbarDialogContentRef(el)} class="shrink-0 overflow-y-auto" style={{ "max-height": `${store.desktopBoundsPx().h - 16}px` }}
      onKeyDown={ev => { if (ev.key == "Escape") { ev.stopPropagation(); closeToolbarDialog(store); } }}>
      <DialogHeader title="Table columns" description="Hiding or moving columns keeps the values on each row." />
      <TableColumnManager item={() => asTableItem(getToolbarFocusItem(store))} />
    </div>
  );
};

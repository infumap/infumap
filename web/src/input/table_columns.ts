/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { asAttachmentsItem, isAttachmentsItem } from "../items/base/attachments-item";
import { asContainerItem } from "../items/base/container-item";
import { asTabularItem, columnNameProblem, isTabularItem, TabularItem } from "../items/base/tabular-item";
import { fieldKey, fieldName } from "../items/base/table-row";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { itemState } from "../store/ItemState";
import type { Uid } from "../util/uid";
import { remapSortColumn } from "./sort_order";

export type ColumnChange =
  | { kind: "add", name: string, at?: number }
  | { kind: "show", index: number, at?: number }
  | { kind: "hide" | "remove", index: number }
  | { kind: "move", index: number, to: number };

/** Both column menus edit the same ordered list. Hidden columns follow the visible
 * prefix and keep their width and alignment. The row heading always stays first. */
export function changeTableColumns(table: TabularItem, change: ColumnChange): boolean {
  const columns = table.tableColumns;
  const visible = table.numberOfVisibleColumns;
  const before = columns.slice();
  if (change.kind != "add" && (change.index < 1 || change.index >= columns.length)) { return false; }

  switch (change.kind) {
    case "add":
    case "show": {
      const at = change.at ?? visible;
      if (at < 1 || at > visible) { return false; }
      if (change.kind == "show") {
        if (change.index < visible) { return false; }
        columns.splice(at, 0, ...columns.splice(change.index, 1));
      } else {
        if (columnNameProblem(columns, change.name)) { return false; }
        columns.splice(at, 0, { name: fieldName(change.name), widthGr: 120 });
      }
      table.numberOfVisibleColumns++;
      break;
    }
    case "move": {
      const to = change.to;
      if (change.index >= visible || to == change.index || to < 1 || to >= visible) { return false; }
      columns.splice(to, 0, ...columns.splice(change.index, 1));
      break;
    }
    case "hide":
      if (change.index >= visible) { return false; }
      columns.splice(visible - 1, 0, ...columns.splice(change.index, 1));
      table.numberOfVisibleColumns--;
      break;
    case "remove":
      columns.splice(change.index, 1);
      if (change.index < visible) { table.numberOfVisibleColumns--; }
      break;
  }

  // Follow the same column through the move, or clear its sort if it left the view.
  remapSortColumn(asContainerItem(table), old => {
    const index = columns.indexOf(before[old]);
    return index >= 0 && index < table.numberOfVisibleColumns ? index : null;
  });
  return true;
}

/** Apply only the placements the server moved. Trash may not be loaded here,
 * so leave their new locations to container sync. */
export function applyColumnDeletion(tableId: Uid, index: number, name: string, removed: Set<Uid>): void {
  const table = itemState.get(tableId);
  if (table && isTabularItem(table) && asTabularItem(table).tableColumns[index]?.name == name) {
    changeTableColumns(asTabularItem(table), { kind: "remove", index });
  }
  const changed = new Set(removed);
  const key = fieldKey(name);
  for (const id of removed) {
    const value = itemState.get(id);
    if (!value?.field || fieldKey(value.field) != key) { continue; }
    const row = itemState.get(value.parentId);
    if (row?.parentId != tableId || !isAttachmentsItem(row)) { continue; }
    const holder = asAttachmentsItem(row);
    holder.computed_attachments = holder.computed_attachments.filter(a => a != id);
    itemState.pruneRelationshipSubtreeIfCurrent(id, row.id, RelationshipToParent.Attachment);
    changed.add(row.id);
  }
  itemState.sortLinkedContainers(changed);
}

/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { asContainerItem } from "../items/base/container-item";
import { columnNameProblem, TabularItem } from "../items/base/tabular-item";
import { fieldName } from "../items/base/table-row";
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

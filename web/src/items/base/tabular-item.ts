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

import { itemState } from "../../store/ItemState";
import { panic } from "../../util/lang";
import { Uid } from "../../util/uid";
import { Item, ItemTypeMixin, ItemType } from "./item";
import type { AttachmentsItem } from "./attachments-item";
import { fieldKey, fieldName, resolveTableRow, RowAttachment, TableRow } from "./table-row";


const ITEM_TYPES = [ItemType.Table, ItemType.Page];

// Default alignment of cells in a table column. Left is implicit via absence.
export type TableColumnAlign = "center" | "right";

export interface TableColumn {
  /** Row heading at index zero, attachment field name everywhere else. */
  name: string,
  widthGr: number,
  align?: TableColumnAlign,
}

export interface TabularMixin {
  tableColumns: Array<TableColumn>;
  numberOfVisibleColumns: number;
}

export interface TabularItem extends TabularMixin, Item { }


export function isTabularItem(item: ItemTypeMixin | null): boolean {
  if (item == null) { return false; }
  return ITEM_TYPES.find(t => t == item.itemType) != null;
}

export function asTabularItem(item: ItemTypeMixin): TabularItem {
  if (isTabularItem(item)) { return item as TabularItem; }
  panic("not tabular item.");
}

export function columnFingerprint(item: TabularMixin): string {
  return JSON.stringify([item.numberOfVisibleColumns, item.tableColumns]);
}

export function columnField(column: TableColumn, index: number): string | null {
  return index == 0 ? null : column.name;
}

/** Check all columns, including hidden fields. Omit index for an insertion. */
export function columnNameProblem(columns: readonly TableColumn[], name: string, index?: number): string {
  if (index == 0) { return ""; }
  const trimmed = fieldName(name);
  if (!trimmed) { return "Enter a field name."; }
  const key = fieldKey(trimmed);
  const other = columns.findIndex((c, i) => i > 0 && i != index && fieldKey(c.name) == key);
  return other < 0 ? "" : 'Column ' + other + ' already shows “' + columns[other].name + '”.';
}

export function readTableColumns(columns: readonly TableColumn[]): TableColumn[] {
  const seen = new Set<string>();
  return columns.map((c, index) => {
    if ("field" in c) { throw new Error("A column cannot have a separate field binding."); }
    const name = index == 0 ? c.name : fieldName(c.name);
    if (index > 0) {
      if (!name || seen.has(fieldKey(name))) { throw new Error("Expected unique, nonempty column field names."); }
      seen.add(fieldKey(name));
    }
    return { ...c, name };
  });
}

/** Reserve explicit headings before allocating names for duplicate or blank Markdown columns. */
export function generatedColumnNames(headings: readonly string[]): string[] {
  const reserved = new Set(headings.slice(1).map(name => fieldKey(fieldName(name))));
  const seen = new Set<string>();
  return headings.map((heading, index) => {
    if (index == 0) { return heading; }
    const name = fieldName(heading);
    if (name && !seen.has(fieldKey(name))) {
      seen.add(fieldKey(name));
      return name;
    }
    const base = name || 'col ' + index;
    let next = base;
    let suffix = 2;
    while (reserved.has(fieldKey(next))) { next = base + ' (' + suffix++ + ')'; }
    reserved.add(fieldKey(next));
    return next;
  });
}

export function rowAttachments(holder: AttachmentsItem): RowAttachment[] {
  return holder.computed_attachments.map(id => {
    const item = itemState.get(id);
    return { id, field: item?.field ?? null, placeholder: item?.itemType == ItemType.Placeholder };
  });
}

/** Resolve the placement before following a cell's link or substituting a work answer.
 * A saved sort can point beyond the configured columns. Extend only as far as the row could reach. */
export function tabularRow(
  table: TabularMixin | null,
  row: Item,
  holder: AttachmentsItem,
  visibleColumns = table?.numberOfVisibleColumns ?? 0,
  sortColumn = 0,
): TableRow {
  const bindings = table?.tableColumns.map(columnField) ?? [];
  const minColumns = Math.min(sortColumn + 1, Math.max(1, bindings.length) + holder.computed_attachments.length);
  while (bindings.length < minColumns) { bindings.push(null); }
  return resolveTableRow(row.id, holder.id, bindings, visibleColumns, rowAttachments(holder));
}

export const TabularFns = {
  validateNumberOfVisibleColumnsMaybe(id: Uid) {
    const item = itemState.get(id)!;
    if (isTabularItem(item)) {
      const tabularItem = asTabularItem(item);
      if (tabularItem.numberOfVisibleColumns > tabularItem.tableColumns.length) {
        tabularItem.numberOfVisibleColumns = tabularItem.tableColumns.length;
        console.warn(`${item.id} numberOfVisibleColumns > number of table columns. setting equal.`);
      }
    }
  }
}

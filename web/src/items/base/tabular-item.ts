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
import { resolveTableRow, RowAttachment, TableRow } from "./table-row";


const ITEM_TYPES = [ItemType.Table, ItemType.Page];

// Default alignment of cells in a table column. Left is implicit via absence.
export type TableColumnAlign = "center" | "right";

export interface TableColumn {
  name: string,
  /** The caption above is independent of this optional attachment binding. */
  field?: string | null,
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

/** A binding-only sync must replace the cached table even if all captions stayed the same. */
export function bindingFingerprint(item: TabularMixin): string {
  return item.tableColumns.some(column => column.field != null)
    ? JSON.stringify(item.tableColumns.map(column => column.field ?? null))
    : "";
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
  const bindings = table?.tableColumns.map(column => column.field ?? null) ?? [];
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

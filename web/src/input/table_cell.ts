import { type AttachmentsItem, asAttachmentsItem, isAttachmentsItem } from "../items/base/attachments-item";
import type { EmptyCell } from "../items/base/table-row";
import { fieldKey, fieldName } from "../items/base/table-row";
import { asContainerItem } from "../items/base/container-item";
import { rowAttachments, type TabularItem } from "../items/base/tabular-item";
import type { StoreContextModel } from "../store/StoreProvider";
import { getVePropertiesForItem } from "../layout/arrange/util";
import { TableFns } from "../items/table-item";
import { VesCache } from "../layout/ves-cache";
import { isTableView } from "../layout/visual-element";
import { itemState } from "../store/ItemState";

export function fieldOccupied(ids: readonly string[], name: string, except?: string): boolean {
  const key = fieldKey(fieldName(name));
  return ids.some(id => id !== except && fieldKey(fieldName(itemState.get(id)?.field ?? null)) == key);
}

// Column order is local to the view. New fields append without shifting any siblings.
export function cellPlacement(holder: AttachmentsItem, cell: EmptyCell) {
  const field = fieldName(cell.name);
  if (!field || fieldOccupied(holder.computed_attachments, field)) {
    throw new Error("This field already has a value. Choose an empty cell.");
  }
  return { field, ordering: itemState.newOrderingAtEndOfAttachments(holder.id) };
}

// Count placements, including each appearance of a linked holder. A blank note or
// pending work occupies its field just as a completed value does.
export function rowFieldCounts(store: StoreContextModel, table: TabularItem, path?: string) {
  const counts = new Map<string, { name: string, count: number }>();
  const view = path ? VesCache.current.readNode(path) : null;
  const rows = view && isTableView(view) && view.displayItem.id == table.id
    ? TableFns.tableVisibleRows(store, view).map(row => row.displayItem)
    : asContainerItem(table).computed_children.flatMap(id => {
      const row = itemState.get(id);
      return row ? [getVePropertiesForItem(store, row).displayItem] : [];
    });
  for (const displayItem of rows) {
    if (!isAttachmentsItem(displayItem)) { continue; }
    for (const value of rowAttachments(asAttachmentsItem(displayItem))) {
      if (!value.field || value.placeholder) { continue; }
      const key = fieldKey(value.field);
      const entry = counts.get(key);
      if (entry) { ++entry.count; }
      else { counts.set(key, { name: value.field, count: 1 }); }
    }
  }
  return counts;
}

export function changeFieldPreview(counts: ReturnType<typeof rowFieldCounts>, from: string, to: string): string {
  const before = fieldKey(from);
  const after = fieldKey(fieldName(to));
  if (before === after) { return "This keeps the same field."; }
  const values = (key: string) => {
    const count = counts.get(key)?.count ?? 0;
    return count + (count == 1 ? " value" : " values");
  };
  return "In loaded rows, " + values(before) + " will disappear from this column and " +
    values(after) + " will appear. The attachments keep their names.";
}

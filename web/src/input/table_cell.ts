import type { AttachmentsItem } from "../items/base/attachments-item";
import type { EmptyCell } from "../items/base/table-row";
import { fieldKey, fieldName } from "../items/base/table-row";
import { itemState } from "../store/ItemState";

// Column order is local to the view. New fields append without shifting any siblings.
export function cellPlacement(holder: AttachmentsItem, cell: EmptyCell) {
  const key = fieldKey(cell.name);
  if (holder.computed_attachments.some(id => fieldKey(fieldName(itemState.get(id)?.field ?? null)) == key)) {
    throw new Error("This field already has a value. Choose an empty cell.");
  }
  return { field: cell.name, ordering: itemState.newOrderingAtEndOfAttachments(holder.id) };
}

import type { Item } from "../items/base/item";
import type { AttachmentsItem } from "../items/base/attachments-item";
import type { EmptyCell } from "../items/base/table-row";
import { isPlaceholder, PlaceholderFns } from "../items/placeholder-item";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { server } from "../server";
import { itemState } from "../store/ItemState";
import { newOrderingAfter } from "../util/ordering";

// Compute the same placement for creation, uploads and moves. Each caller persists the
// placeholder changes with its own operations so drag rollback can restore them.
export function cellPlacement(holder: AttachmentsItem, cell: EmptyCell) {
  const replaced = cell.kind == "replace" ? itemState.get(cell.id) : null;
  if (cell.kind == "replace" && (!replaced || !isPlaceholder(replaced) || replaced.parentId != holder.id)) {
    throw new Error("This cell changed. Choose an empty cell.");
  }
  let ordering = replaced?.ordering ?? itemState.newOrderingAtEndOfAttachments(holder.id);
  const gaps = [];
  if (cell.kind == "append") {
    for (let i = 0; i < cell.gaps; ++i) {
      gaps.push(PlaceholderFns.create(holder.ownerId, holder.id, RelationshipToParent.Attachment, ordering));
      ordering = newOrderingAfter(ordering);
    }
  }
  return { field: cell.kind == "field" ? cell.name : null, ordering, replaced, gaps };
}

type Placement = ReturnType<typeof cellPlacement>;

// A clipboard text file does not exist on the server until text is pasted.
// Cancelling its editor must leave the original positional gap intact.
const pending = new WeakMap<Item, Placement>();

export function prepareNewCell(placement: Placement, draft?: Item) {
  if (placement.replaced) { itemState.delete(placement.replaced.id); }
  for (const gap of placement.gaps) { itemState.add(gap); }
  if (draft) { pending.set(draft, placement); }
  else { persistPlacement(placement); }
}

function persistPlacement(placement: Placement) {
  if (placement.replaced) { server.deleteItem(placement.replaced.id); }
  for (const gap of placement.gaps) { server.addItem(gap, null); }
}

export function finishClipboardCell(draft: Item, accepted: boolean) {
  const placement = pending.get(draft);
  if (!placement) { return; }
  pending.delete(draft);
  if (accepted) { persistPlacement(placement); return; }
  for (const gap of placement.gaps) {
    if (itemState.get(gap.id)) { itemState.delete(gap.id); }
  }
  if (placement.replaced && !itemState.get(placement.replaced.id)) { itemState.add(placement.replaced); }
}

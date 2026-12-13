/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { AttachmentsItem, asAttachmentsItem, isAttachmentsItem } from "../items/base/attachments-item";
import { itemCanEdit, itemCanEditChildren, itemCanMove } from "../items/base/capabilities-item";
import { isContainer } from "../items/base/container-item";
import { Item } from "../items/base/item";
import { asPositionalItem } from "../items/base/positional-item";
import { fieldKey, fieldName, resolveTableRow, RowAttachment } from "../items/base/table-row";
import { asTabularItem, isTabularItem, rowAttachments, TabularItem } from "../items/base/tabular-item";
import { asTitledItem } from "../items/base/titled-item";
import { asLinkItem, isLink, LinkFns } from "../items/link-item";
import { NoteFns } from "../items/note-item";
import { ArrangeAlgorithm, asPageItem, isPage } from "../items/page-item";
import { isPlaceholder, PlaceholderFns } from "../items/placeholder-item";
import { isTable } from "../items/table-item";
import { asWorkItem, isAnswerOrInAnswer, isWork } from "../items/work-item";
import { requestArrange } from "../layout/arrange";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { CommandFailedError, GET_ITEMS_MODE__ITEM_AND_ATTACHMENTS_ONLY, remote, server } from "../server";
import { itemState, wouldCreateRelationshipCycle } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { AttachmentsPopupInfo } from "../store/StoreProvider_Overlay";
import { cellPlacement } from "./table_cell";
import { attachmentDropTarget } from "../upload";
import { commitActiveTextEdit } from "./edit";
import { commitActiveToolbarTitleEdit } from "./toolbar_title";

export function openAttachments(store: StoreContextModel, info: AttachmentsPopupInfo): void {
  if (!isAttachmentsItem(itemState.get(info.holderId))) { return; }
  commitActiveToolbarTitleEdit(store);
  commitActiveTextEdit(store, true);
  store.overlay.toolbarPopupInfoMaybe.set(null);
  store.overlay.attachmentsPopup.set(info);
}

export function attachmentHolder(id: string): AttachmentsItem | null {
  const item = itemState.get(id);
  return item && isAttachmentsItem(item) ? asAttachmentsItem(item) : null;
}

/** A container snapshot can omit the attachments of an attachment. Read them on demand
 * before treating a nested holder as empty or a field name as available. */
export async function loadNestedAttachments(store: StoreContextModel, holder: AttachmentsItem) {
  if (holder.clientOnly || holder.relationshipToParent != RelationshipToParent.Attachment ||
    holder.computed_attachments.length || isAnswerOrInAnswer(holder)) { return; }
  const result = holder.origin
    ? await remote.fetchItems(holder.origin, holder.id, GET_ITEMS_MODE__ITEM_AND_ATTACHMENTS_ONLY)
    : await server.fetchItems(holder.id, GET_ITEMS_MODE__ITEM_AND_ATTACHMENTS_ONLY);
  if (attachmentHolder(holder.id) !== holder || holder.computed_attachments.length) { return; }
  const attachments = result.attachments[holder.id] ?? [];
  if (attachments.length) {
    itemState.applyAttachmentItemsSnapshotFromServerObjects(holder.id, attachments, holder.origin);
    refresh(store);
  }
}

export function canChangeAttachments(store: StoreContextModel, item: Item): boolean {
  return itemState.get(item.id) === item && !item.clientOnly && !item.origin && item.ownerId == store.user.getUserMaybe()?.userId &&
    itemCanEditChildren(item) && !isAnswerOrInAnswer(item);
}

export function canChangeAttachment(store: StoreContextModel, holder: AttachmentsItem, item: Item, moving: boolean): boolean {
  return canChangeAttachments(store, holder) && itemState.get(item.id) === item && item.parentId == holder.id &&
    item.relationshipToParent == RelationshipToParent.Attachment && !item.clientOnly && !item.origin &&
    item.ownerId == holder.ownerId && !isPlaceholder(item) && (moving ? itemCanMove(item) : itemCanEdit(item));
}

export function attachmentIds(holder: AttachmentsItem, view?: AttachmentsPopupInfo["view"]): string[] {
  const table = view && itemState.get(view.tableId);
  const values = rowAttachments(holder);
  const ids = table && view && isTabularItem(table)
    ? resolveTableRow(holder.id, holder.id, asTabularItem(table).tableColumns.map(c => c.field ?? null),
      view.visibleColumns, values).leftovers
    : values.filter(value => !value.placeholder).map(value => value.id);
  return ids.filter(id => itemState.get(id)?.parentId == holder.id);
}

/** Include loaded tables showing the holder through a link. The popup may have opened from a different view. */
export function attachmentTables(holder: AttachmentsItem, view?: AttachmentsPopupInfo["view"]): TabularItem[] {
  const tables = new Map<string, TabularItem>();
  function include(id: string) {
    const table = itemState.get(id);
    if (table && (isTable(table) || (isPage(table) &&
      (asPageItem(table).arrangeAlgorithm == ArrangeAlgorithm.Table || view?.tableId == id)))) {
      tables.set(id, asTabularItem(table));
    }
  }
  if (view) { include(view.tableId); }
  if (holder.relationshipToParent == RelationshipToParent.Child) { include(holder.parentId); }
  for (const link of itemState.all()) {
    if (isLink(link) && link.relationshipToParent == RelationshipToParent.Child &&
      LinkFns.getLinkToId(asLinkItem(link)) == holder.id) { include(link.parentId); }
  }
  return [...tables.values()];
}

export function fieldConflict(holder: AttachmentsItem, field: string | null, except?: string): string | null {
  if (!field) { return null; }
  const key = fieldKey(fieldName(field));
  const duplicate = holder.computed_attachments.some(id => id != except && fieldKey(fieldName(itemState.get(id)?.field ?? null)) == key);
  return duplicate ? `“${field}” is already in use. Choose a different name or clear it to leave this attachment unnamed.` : null;
}

function needsGap(values: RowAttachment[], id: string): boolean {
  const index = values.findIndex(value => value.id == id);
  return index >= 0 && values[index].field == null && values.slice(index + 1).some(value => !value.field && !value.placeholder);
}

/** Preview the precise mapping, including any positional gap, before accepting a name change. */
export function fieldPreview(holder: AttachmentsItem, tables: TabularItem[], id: string | null, field: string | null, view?: AttachmentsPopupInfo["view"]): string[] {
  const before = rowAttachments(holder);
  const after = [...before];
  const index = before.findIndex(value => value.id == id);
  if (id == null) {
    after.push({ id: "", field, placeholder: false });
  } else if (index >= 0) {
    after[index] = { ...before[index], field };
    if (field && needsGap(before, id)) { after.splice(index, 0, { id: "", field: null, placeholder: true }); }
  }
  const messages: string[] = [];
  const old = before[index]?.field;
  if (old && fieldKey(old) != fieldKey(field ?? "")) {
    // A shared recipe keeps its input name. Only warn about references available
    // locally, including instances whose recipe is loaded on a different page.
    for (const sibling of holder.computed_attachments) {
      const item = itemState.get(sibling);
      if (!item || !isWork(item) || asWorkItem(item).workRecipe) { continue; }
      let source = asWorkItem(item);
      const seen = new Set<string>();
      while (!source.workInputs && source.archetypeId && !seen.has(source.id)) {
        seen.add(source.id);
        const recipe = itemState.get(source.archetypeId);
        if (!recipe || !isWork(recipe)) { break; }
        source = asWorkItem(recipe);
      }
      if (source.workInputs?.some(input => "field" in input && !("children" in input) &&
        typeof input.field == "string" && fieldKey(input.field) == fieldKey(old))) {
        messages.push(`“${asWorkItem(item).title || source.title || "Work item"}” will lose its “${old}” input.`);
      }
    }
  }
  return messages.concat(tables.map(table => {
    const columns = table.tableColumns;
    const map = (values: RowAttachment[]) => resolveTableRow(holder.id, holder.id,
      columns.map(c => c.field ?? null), table.numberOfVisibleColumns, values).cells;
    const was = map(before);
    const now = map(after);
    const column = now.findIndex(cell => cell.kind == "attachment" && cell.id == (id ?? ""));
    const visible = view?.tableId == table.id ? view.visibleColumns : table.numberOfVisibleColumns;
    const destination = column < 0 ? "Outside the columns" :
      `${columns[column].name || "Column " + (column + 1)}${column >= visible ? " (hidden)" : ""}`;
    const shifted = was.filter((cell, i) => {
      const next = now[i];
      return cell.kind == "attachment" && cell.id != id && (next.kind != "attachment" || next.id != cell.id);
    }).length;
    return `${asTitledItem(table).title || "Table"} → ${destination}${shifted ? `. ${shifted} other value${shifted == 1 ? " changes" : "s change"} position.` : ""}`;
  }));
}

function refresh(store: StoreContextModel) {
  store.touchToolbar();
  requestArrange(store, "attachments");
}

export async function addAttachmentNote(store: StoreContextModel, holder: AttachmentsItem, name: string, text: string) {
  if (!canChangeAttachments(store, holder)) { throw new Error("This item is read-only."); }
  const field = fieldName(name) || null;
  const conflict = fieldConflict(holder, field);
  if (conflict) { throw new Error(conflict); }
  const note = NoteFns.create(holder.ownerId, holder.id, RelationshipToParent.Attachment, text,
    itemState.newOrderingAtEndOfAttachments(holder.id));
  note.field = field;
  await server.addItem(note, null);
  if (attachmentHolder(holder.id) && !itemState.get(note.id)) { itemState.add(note); }
  refresh(store);
  return note.id;
}

/** Keep later unnamed values in their columns. The server has separate add/update calls, so
 * compensate a rejected update and never publish a speculative field or move to the scene. */
async function saveChange(store: StoreContextModel, holder: AttachmentsItem, item: Item, next: Item, keepSlot: boolean) {
  const movingWithinRow = next.parentId == holder.id && !item.field && !next.field;
  const gap = keepSlot && (movingWithinRow || (needsGap(rowAttachments(holder), item.id) &&
    attachmentTables(holder, store.overlay.attachmentsPopup.get()?.view).length))
    ? PlaceholderFns.create(holder.ownerId, holder.id, RelationshipToParent.Attachment,
      itemState.newOrderingAtAttachmentsPosition(holder.id, holder.computed_attachments.indexOf(item.id)))
    : null;
  const history = next.parentId == holder.id && next.ordering == item.ordering && next.field != item.field
    ? store.editorHistory.begin([holder.id, item.id, ...(gap ? [gap.id] : [])], next.field ? "Name attachment" : "Clear attachment field")
    : null;
  if (gap) { await server.addItem(gap, null); }
  try {
    await server.updateItem(next);
  } catch (error) {
    if (gap) {
      // A lost acknowledgement can mean the update succeeded. Removing the gap then
      // would shift other values. Let the normal failed-mutation sync reconcile the row.
      if (!(error instanceof CommandFailedError)) {
        throw new Error("The server did not confirm the change. Check this row after reconnecting.");
      }
      try {
        await server.deleteItem(gap.id);
        if (itemState.get(gap.id)) { itemState.delete(gap.id); }
      }
      catch {
        if (attachmentHolder(holder.id) && !itemState.get(gap.id)) { itemState.add(gap); }
        refresh(store);
        throw new Error("The change failed and its empty slot could not be removed. Reload to check the row.");
      }
    }
    throw error;
  }
  const current = itemState.get(item.id);
  if (current && current.parentId == holder.id && attachmentHolder(holder.id)) {
    if (next.parentId != holder.id) {
      current.field = next.field;
      asPositionalItem(current).spatialPositionGr = asPositionalItem(next).spatialPositionGr;
      itemState.moveToNewParent(current, next.parentId, next.relationshipToParent, next.ordering);
    } else {
      current.ordering = next.ordering;
      current.field = next.field;
      itemState.sortAttachments(holder.id);
    }
  }
  if (gap && attachmentHolder(holder.id) && !itemState.get(gap.id)) { itemState.add(gap); }
  refresh(store);
  store.editorHistory.commit(history);
}

export async function renameAttachment(store: StoreContextModel, holder: AttachmentsItem, item: Item, name: string) {
  if (!canChangeAttachment(store, holder, item, false)) { throw new Error("This attachment is read-only."); }
  const field = fieldName(name) || null;
  const conflict = fieldConflict(holder, field, item.id);
  if (conflict) { throw new Error(conflict); }
  if (field != item.field) { await saveChange(store, holder, item, { ...item, field }, field != null); }
}

export async function reorderAttachment(store: StoreContextModel, holder: AttachmentsItem, item: Item, neighbor: string, after: boolean) {
  if (!canChangeAttachment(store, holder, item, true)) { throw new Error("This attachment cannot be moved."); }
  const index = holder.computed_attachments.indexOf(neighbor);
  if (index < 0) { throw new Error("The attachment order changed. Try again."); }
  const ordering = itemState.newOrderingAtAttachmentsPosition(holder.id, index + (after ? 1 : 0));
  await saveChange(store, holder, item, { ...item, ordering }, false);
}

export type AttachmentDrop = NonNullable<ReturnType<typeof attachmentDropTarget>>;

export function dropProblem(store: StoreContextModel, item: Item, drop: AttachmentDrop | null): string | null {
  if (!drop || (drop.parent.id == item.parentId && !drop.cell) || !canChangeAttachments(store, drop.parent) ||
    wouldCreateRelationshipCycle(item.id, drop.parent.id)) { return "Drop on a writable page or another attachment strip."; }
  if (drop.attachment) {
    if (!isAttachmentsItem(drop.parent)) { return "This item cannot hold attachments."; }
    if (drop.cell === null) { return "Choose an empty cell."; }
    const field = drop.cell ? drop.cell.kind == "field" ? drop.cell.name : null : item.field;
    return fieldConflict(asAttachmentsItem(drop.parent), field, item.id);
  }
  return isContainer(drop.parent) ? null : "Choose a container.";
}

export async function moveAttachment(store: StoreContextModel, holder: AttachmentsItem, item: Item, drop: AttachmentDrop) {
  if (!canChangeAttachment(store, holder, item, true)) { throw new Error("This attachment cannot be moved."); }
  const problem = dropProblem(store, item, drop);
  if (problem) { throw new Error(problem); }
  const parentId = drop.parent.id;
  const placement = drop.cell ? cellPlacement(asAttachmentsItem(drop.parent), drop.cell) : null;
  const next = { ...item, parentId, groupId: null, pinnedTo: null,
    field: placement ? placement.field : drop.attachment ? item.field : null,
    relationshipToParent: drop.attachment ? RelationshipToParent.Attachment : RelationshipToParent.Child,
    ordering: placement ? placement.ordering : drop.attachment ? itemState.newOrderingAtAttachmentsPosition(parentId, drop.index!)
      : drop.index == null ? itemState.newOrderingAtEndOfChildren(parentId)
        : itemState.newOrderingAtChildrenPosition(parentId, drop.index, null),
    spatialPositionGr: drop.posGr,
  };
  const added = [];
  let removed = false;
  try {
    for (const gap of placement?.gaps ?? []) {
      await server.addItem(gap, null);
      added.push(gap);
    }
    if (placement?.replaced) {
      await server.deleteItem(placement.replaced.id);
      removed = true;
    }
    await saveChange(store, holder, item, next, true);
  } catch (error) {
    if (error instanceof CommandFailedError) {
      if (removed && placement?.replaced) { await server.addItem(placement.replaced, null); }
      for (const gap of added.reverse()) { await server.deleteItem(gap.id); }
    }
    throw error;
  }
  if (placement?.replaced && itemState.get(placement.replaced.id)) { itemState.delete(placement.replaced.id); }
  for (const gap of added) {
    if (!itemState.get(gap.id)) { itemState.add(gap); }
  }
  if (placement) { refresh(store); }
}

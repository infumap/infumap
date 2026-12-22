/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { VesCache } from "../layout/ves-cache";
import { VeFns, VisualElement, VisualElementFlags } from "../layout/visual-element";
import { AttachmentsItem, asAttachmentsItem, attachmentAnchorRightPxForVe, attachmentBlockSizePxForVe, calcSpatialAttachmentInsertIndex, isAttachmentsItem } from "../items/base/attachments-item";
import { itemCanEdit, itemCanEditChildren } from "../items/base/capabilities-item";
import { Item } from "../items/base/item";
import { fieldKey, fieldName, resolveTableRow } from "../items/base/table-row";
import { asTabularItem, isTabularItem, rowAttachments } from "../items/base/tabular-item";
import { isPlaceholder } from "../items/placeholder-item";
import { TableFns } from "../items/table-item";
import { asWorkItem, isAnswerOrInAnswer, isWork } from "../items/work-item";
import { requestArrange } from "../layout/arrange";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { GET_ITEMS_MODE__ITEM_AND_ATTACHMENTS_ONLY, remote, server } from "../server";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { AttachmentsPopupInfo } from "../store/StoreProvider_Overlay";
import { fieldOccupied } from "./table_cell";
import { commitActiveTextEdit } from "./edit";
import { commitActiveToolbarTitleEdit } from "./toolbar_title";

export function openAttachments(store: StoreContextModel, trigger: HTMLElement, info: Omit<AttachmentsPopupInfo, "anchorXPx">): void {
  if (!isAttachmentsItem(itemState.get(info.holderId))) { return; }
  const anchorXPx = trigger.getBoundingClientRect().x;
  commitActiveToolbarTitleEdit(store);
  commitActiveTextEdit(store, true);
  store.overlay.toolbarPopupInfoMaybe.set(null);
  store.overlay.attachmentsPopup.set({ ...info, anchorXPx });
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

export function canChangeAttachment(store: StoreContextModel, holder: AttachmentsItem, item: Item): boolean {
  return canChangeAttachments(store, holder) && itemState.get(item.id) === item && item.parentId == holder.id &&
    item.relationshipToParent == RelationshipToParent.Attachment && !item.clientOnly && !item.origin &&
    item.ownerId == holder.ownerId && !isPlaceholder(item) && itemCanEdit(item);
}

export function isTableStrip(ve: VisualElement): boolean {
  return !!(ve.flags & VisualElementFlags.InsideTable) && ve.col != null;
}

export function isRowStrip(ve: VisualElement): boolean {
  return isTableStrip(ve) && ve.col === 0;
}

export function attachmentInsertIndex(store: StoreContextModel, ve: VisualElement, desktopX: number): number {
  const bounds = VeFns.veViewportBoundsRelativeToDesktopPx(store, ve);
  const right = attachmentAnchorRightPxForVe(ve, bounds.w);
  const block = attachmentBlockSizePxForVe(ve, bounds.w);
  if (isTableStrip(ve)) {
    // Choose the closest boundary, including after the last tile even on a full strip.
    const tiles = VesCache.render.getAttachments(VeFns.veToPath(ve))().filter(tile => tile.get().col == null);
    return Math.max(0, Math.min(tiles.length, Math.round((bounds.x + right - desktopX) / block)));
  }
  return calcSpatialAttachmentInsertIndex(bounds, right, block, desktopX, asAttachmentsItem(ve.displayItem).computed_attachments.length);
}

/** A strip index counts real unnamed items only. Preserve interleaved fields and gaps. */
export function rowStripInsertionPosition(holder: AttachmentsItem, index: number): number {
  const inline = rowAttachments(holder).filter(item => !item.placeholder && !fieldName(item.field));
  const next = inline[index];
  return next ? holder.computed_attachments.indexOf(next.id) : holder.computed_attachments.length;
}

export function attachmentTableView(tableVe: VisualElement) {
  return { tableId: tableVe.displayItem.id, visibleColumns: TableFns.visibleColumnCount(tableVe) };
}

export function attachmentPopupRows(holder: AttachmentsItem | null, view?: AttachmentsPopupInfo["view"]) {
  const values = holder ? rowAttachments(holder) : [];
  const ids = values.filter(value => !value.placeholder).map(value => value.id);
  const table = view && itemState.get(view.tableId);
  const row = holder && view && table && isTabularItem(table)
    ? resolveTableRow(holder.id, holder.id, asTabularItem(table).tableColumns, view.visibleColumns, values)
    : null;
  return { ids, inline: row?.inline ?? [], hidden: new Set(row?.overflow) };
}

export function fieldConflict(holder: AttachmentsItem, field: string | null, except: string): string | null {
  if (!field) { return null; }
  const duplicate = fieldOccupied(holder.computed_attachments, field, except);
  return duplicate ? `“${field}” is already in use. Choose a different name or clear it to leave this attachment unnamed.` : null;
}

export function workInputWarnings(holder: AttachmentsItem, old: string, field: string | null): string[] {
  const oldKey = fieldKey(old);
  if (oldKey == fieldKey(field ?? "")) { return []; }
  const messages: string[] = [];
  // A shared recipe keeps its input name. Only warn about references available
  // locally, including instances whose recipe is loaded on a different page.
  for (const sibling of holder.computed_attachments) {
    const item = itemState.get(sibling);
    if (!item || !isWork(item) || asWorkItem(item).workRecipe) { continue; }
    let source = asWorkItem(item);
    if (source.archetypeId) {
      const recipe = itemState.get(source.archetypeId);
      if (!recipe || !isWork(recipe) || !asWorkItem(recipe).workRecipe) { continue; }
      source = asWorkItem(recipe);
    }
    if (source.workInputs?.some(input => "field" in input && !("children" in input) &&
      typeof input.field == "string" && fieldKey(input.field) == oldKey)) {
      messages.push(`“${asWorkItem(item).title || source.title || "Work item"}” will lose its “${old}” input.`);
    }
  }
  return messages;
}

function refresh(store: StoreContextModel) {
  store.touchToolbar();
  requestArrange(store, "attachments");
}

export async function renameAttachment(store: StoreContextModel, holder: AttachmentsItem, item: Item, name: string) {
  if (!canChangeAttachment(store, holder, item)) { throw new Error("This attachment is read-only."); }
  const field = fieldName(name) || null;
  const conflict = fieldConflict(holder, field, item.id);
  if (conflict) { throw new Error(conflict); }
  if (field == item.field) { return; }

  const history = store.editorHistory.begin([holder.id, item.id], field ? "Name attachment" : "Clear attachment field");
  await server.updateItem({ ...item, field });
  const current = itemState.get(item.id);
  if (current && current.parentId == holder.id && attachmentHolder(holder.id)) {
    current.field = field;
    itemState.sortAttachments(holder.id);
  }
  refresh(store);
  store.editorHistory.commit(history);
}

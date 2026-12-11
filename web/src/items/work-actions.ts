/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { RelationshipToParent } from "../layout/relationship-to-parent";
import { requestContainerSyncSoon, server } from "../server";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import { isContainer } from "./base/container-item";
import { isTable } from "./table-item";
import { WorkItem, workItemIsPending } from "./work-item";
import { ItemFns } from "./base/item-polymorphism";
import { asContainerItem } from "./base/container-item";
import { markChildrenLoadAsInitiatedOrComplete } from "../layout/load";
import { requestArrange } from "../layout/arrange";


/**
 * What filling from a work item would fill, as a menu names it, or null where it can't fill from. The server decides
 * the same way (`fill-work-item`): a table cell fills its column; an attachment of anything else fills every item in
 * the container that thing is in.
 */
export function workItemFillLabel(work: WorkItem): string | null {
  if (work.relationshipToParent != RelationshipToParent.Attachment) { return null; }
  const holder = itemState.get(work.parentId);
  if (holder == null || holder.relationshipToParent != RelationshipToParent.Child) { return null; }
  const container = itemState.get(holder.parentId);
  if (container == null || !isContainer(container)) { return null; }
  return isTable(container) ? "Fill this column" : "Fill every item here";
}

const MESSAGE_MS = 3000;

export function showWorkItemMessage(store: StoreContextModel, text: string, type: TransientMessageType): void {
  store.overlay.toolbarTransientMessage.set({ text, type });
  setTimeout(() => {
    if (store.overlay.toolbarTransientMessage.get()?.text == text) { store.overlay.toolbarTransientMessage.set(null); }
  }, MESSAGE_MS);
}

/** Fills from a work item, and says how many were added. They arrive through container sync, asked for at once. */
export async function fillFromWorkItem(store: StoreContextModel, work: WorkItem): Promise<void> {
  try {
    const { count, skipped } = await server.fillWorkItem({ id: work.id });
    requestContainerSyncSoon(store);
    const already = skipped == 0 ? "" : ` ${skipped} already had one.`;
    showWorkItemMessage(store,
      count == 0 ? `Nothing to fill.${already}` : `Added ${count} work item${count == 1 ? "" : "s"}.${already}`,
      TransientMessageType.Info);
  } catch (e) {
    console.error("Could not fill from work item:", e);
    showWorkItemMessage(store, "Could not fill from this work item.", TransientMessageType.Error);
  }
}

/**
 * The container a work item is in, as "Run stale" takes it: a table cell's table, an attachment's holder's container,
 * otherwise its parent. Null when that isn't loaded here or isn't a container.
 */
function workItemContainer(work: WorkItem): { id: string, isTable: boolean } | null {
  let parent = itemState.get(work.parentId);
  if (parent != null && work.relationshipToParent == RelationshipToParent.Attachment) {
    parent = itemState.get(parent.parentId);
  }
  if (parent == null || !isContainer(parent)) { return null; }
  return { id: parent.id, isTable: isTable(parent) };
}

/** What "Run stale" from this work item would run, as its button names it, or null where there's no container. */
export function workItemRunStaleLabel(work: WorkItem): string | null {
  const container = workItemContainer(work);
  if (container == null) { return null; }
  return `Run every out-of-date work item in this ${container.isTable ? "table" : "page"}`;
}

/**
 * Queues every out-of-date work item under the container this one is in, and says how many. Their new states arrive
 * through container sync, asked for at once.
 */
export async function runStaleWorkItems(store: StoreContextModel, work: WorkItem): Promise<void> {
  const container = workItemContainer(work);
  if (container == null) { return; }
  try {
    const { count } = await server.runWorkItems({ containerId: container.id, stale: true });
    requestContainerSyncSoon(store);
    showWorkItemMessage(store,
      count == 0 ? "Nothing out of date to run." : `Queued ${count} work item${count == 1 ? "" : "s"}.`,
      TransientMessageType.Info);
  } catch (e) {
    console.error("Could not run out-of-date work items:", e);
    showWorkItemMessage(store, "Could not run the out-of-date work items.", TransientMessageType.Error);
  }
}

/**
 * Whether a work item's answer can replace it, as far as the client knows: a run gave one, and it isn't being run. A
 * failed re-run keeps the answer before it. The server refuses one with no answer, and an archetype others inherit
 * from, and says so.
 */
export function workItemCanDetachResult(work: WorkItem): boolean {
  const run = work.workRun;
  return run != null && !workItemIsPending(work) && (run.status == "done" || (run.status == "failed" && run.ranAt != null));
}

/**
 * Replaces a work item with its answer (paste-as-value): the answer's item in its place, or, for a composite answer
 * inside a composite, its notes. The item keeps the work item's id, so its focus and anything linking to it stay.
 */
export async function detachWorkItemResult(store: StoreContextModel, work: WorkItem): Promise<void> {
  let response;
  try {
    response = await server.detachWorkItemResult(work.id);
  } catch (e) {
    console.error("Could not detach the result of a work item:", e);
    showWorkItemMessage(store, "Could not replace the work item with its answer.", TransientMessageType.Error);
    return;
  }
  if ("refused" in response) {
    showWorkItemMessage(store, response.refused, TransientMessageType.Error);
    return;
  }
  const replacement = itemState.upsertItemFromServerObject(response.item, null);
  if (isContainer(replacement)) {
    // A new composite or table: its children come with it, so it needn't ask the server for them.
    const container = asContainerItem(replacement);
    container.computed_children = [];
    itemState.setChildItemsFromServerObjects(replacement.id, response.children, null);
    // A table's rows come with their cells.
    for (const [rowId, cells] of Object.entries(response.attachments)) {
      itemState.setAttachmentItemsFromServerObjects(rowId, cells, null);
    }
    container.childrenLoaded = true;
    markChildrenLoadAsInitiatedOrComplete(replacement.id);
  }
  for (const sibling of response.siblings) {
    itemState.add(ItemFns.fromObject(sibling, null));
  }
  store.touchToolbar();
  requestArrange(store, "work-item-detach-result");
}

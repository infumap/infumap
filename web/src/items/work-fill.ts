/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { RelationshipToParent } from "../layout/relationship-to-parent";
import { requestContainerSyncSoon, server } from "../server";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import { isContainer } from "./base/container-item";
import { isTable } from "./table-item";
import { WorkItem } from "./work-item";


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

function showMessage(store: StoreContextModel, text: string, type: TransientMessageType): void {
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
    showMessage(store,
      count == 0 ? `Nothing to fill.${already}` : `Added ${count} work item${count == 1 ? "" : "s"}.${already}`,
      TransientMessageType.Info);
  } catch (e) {
    console.error("Could not fill from work item:", e);
    showMessage(store, "Could not fill from this work item.", TransientMessageType.Error);
  }
}

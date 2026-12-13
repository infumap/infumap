/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { RelationshipToParent } from "../layout/relationship-to-parent";
import { requestContainerSyncSoon, server } from "../server";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import { isContainer } from "./base/container-item";
import { isTable } from "./table-item";
import { ArrangeAlgorithm, asPageItem, isPage } from "./page-item";
import { Item } from "./base/item";
import { asAttachmentsItem, isAttachmentsItem } from "./base/attachments-item";
import { ApplyRecipeTarget, WorkPlacementResult } from "../server";
import { asWorkItem, isWork, WorkItem, workItemIsPending } from "./work-item";
import { ItemFns } from "./base/item-polymorphism";
import { asContainerItem } from "./base/container-item";
import { markChildrenLoadAsInitiatedOrComplete } from "../layout/load";
import { requestArrange } from "../layout/arrange";
import { VeFns, Veid } from "../layout/visual-element";
import { Uid } from "../util/uid";


/**
 * Whether "Fill like this one" is offered for a work item: one attached to an item in a container, as the server
 * requires (`fill-like`). Named work fills its field wherever missing. Unnamed work uses the table column
 * or the rest of the container. Recipes have a separate Apply action.
 */
export function workItemCanFillLike(work: WorkItem): boolean {
  if (work.workRecipe || work.relationshipToParent != RelationshipToParent.Attachment) { return false; }
  const holder = itemState.get(work.parentId);
  if (holder == null || holder.relationshipToParent != RelationshipToParent.Child) { return false; }
  const container = itemState.get(holder.parentId);
  return container != null && isContainer(container);
}

/** Whether `item` lays out its children as rows, with their attachments as cells: a table, or a table-layout page. */
export function isTabularContainer(item: Item | null): boolean {
  return item != null && (isTable(item) || (isPage(item) && asPageItem(item).arrangeAlgorithm == ArrangeAlgorithm.Table));
}

const MESSAGE_MS = 3000;

export function showWorkItemMessage(store: StoreContextModel, text: string, type: TransientMessageType): void {
  store.overlay.toolbarTransientMessage.set({ text, type });
  setTimeout(() => {
    if (store.overlay.toolbarTransientMessage.get()?.text == text) { store.overlay.toolbarTransientMessage.set(null); }
  }, MESSAGE_MS);
}

function madeMessage(result: WorkPlacementResult, column: boolean, field?: string | null): string {
  const { count, queued, skipped, ineligible, unwritable } = result;
  const messages = [count ? `Added ${count} work item${count == 1 ? "" : "s"}.` : "Nothing to add."];
  if (queued) { messages.push(`Queued ${queued}.`); }
  if (skipped) {
    messages.push(field ? `Skipped ${skipped} already holding “${field}”.`
      : column ? `Skipped ${skipped} occupied cell${skipped == 1 ? "" : "s"}.`
      : `Skipped ${skipped} that already had one.`);
  }
  if (ineligible) { messages.push(`${ineligible} cannot hold attachments.`); }
  if (unwritable) { messages.push(`${unwritable} read-only.`); }
  return messages.join(" ");
}

/** Fills like a work item, and says how many were added. They arrive through container sync, asked for at once. */
export async function fillLikeWorkItem(store: StoreContextModel, work: WorkItem, run: boolean = false): Promise<void> {
  try {
    const result = await server.fillLike({ id: work.id, run });
    requestContainerSyncSoon(store);
    const holder = itemState.get(work.parentId);
    const column = holder != null && isTabularContainer(itemState.get(holder.parentId));
    showWorkItemMessage(store, madeMessage(result, column, work.field), TransientMessageType.Info);
  } catch (e) {
    console.error("Could not fill like a work item:", e);
    showWorkItemMessage(store, e instanceof Error ? e.message : "Could not fill like this work item.", TransientMessageType.Error);
  }
}

/**
 * Applies a recipe to a target, running what it made if asked, and says how many were added. Making and running are
 * separate steps on the server; `run` asks for both. Returns the new work item ids on success.
 */
export async function applyRecipe(store: StoreContextModel, recipeId: Uid, target: ApplyRecipeTarget, run: boolean): Promise<Uid[] | null> {
  try {
    const result = await server.applyRecipe({ recipeId, target, run });
    requestContainerSyncSoon(store);
    showWorkItemMessage(store, madeMessage(result, "tableId" in target, "field" in target ? target.field : null), TransientMessageType.Info);
    return result.ids;
  } catch (e: any) {
    console.error("Could not apply a recipe:", e);
    showWorkItemMessage(store, `Could not apply the recipe${e?.message ? `: ${e.message}` : "."}`, TransientMessageType.Error);
    return null;
  }
}

/** Queues a recipe's work items: those never run, out of date, or failed. */
export async function runRecipeInstances(store: StoreContextModel, recipeId: Uid, which: "unrun" | "stale" | "failed"): Promise<void> {
  try {
    const { count } = await server.runWorkItems({ recipeId, stale: which == "stale", failed: which == "failed" });
    requestContainerSyncSoon(store);
    showWorkItemMessage(store, count == 0 ? "Nothing to run." : `Queued ${count} work item${count == 1 ? "" : "s"}.`,
      TransientMessageType.Info);
  } catch (e) {
    console.error("Could not run a recipe's work items:", e);
    showWorkItemMessage(store, "Could not run the recipe's work items.", TransientMessageType.Error);
  }
}

/**
 * Replaces each work item using a recipe with its answer, wherever it is: "Detach all". Those without an answer, or
 * running, are left, and the message says how many. Whether it was done.
 */
export async function detachAllOfRecipe(store: StoreContextModel, recipeId: Uid): Promise<boolean> {
  try {
    const { summary } = await server.detachWorkItems({ recipeId });
    requestContainerSyncSoon(store);
    showWorkItemMessage(store, summary, TransientMessageType.Info);
    return true;
  } catch (e) {
    console.error("Could not detach a recipe's work items:", e);
    showWorkItemMessage(store, "Could not replace the recipe's work items with their answers.", TransientMessageType.Error);
    return false;
  }
}

/**
 * Gives each work item inheriting from a recipe a copy of what it takes from it, so it no longer needs it: "Detach
 * recipes". Whether it was done.
 */
export async function detachRecipeFromInstances(store: StoreContextModel, recipeId: Uid): Promise<boolean> {
  try {
    await server.detachRecipe(recipeId);
    requestContainerSyncSoon(store);
    return true;
  } catch (e) {
    console.error("Could not detach a recipe's work items from it:", e);
    showWorkItemMessage(store, "Could not copy the recipe into its work items.", TransientMessageType.Error);
    return false;
  }
}

/** The recipes attached to an item, in order: those a table's or page's work is usually applied from. */
export function attachedRecipes(item: Item | null): Array<WorkItem> {
  if (item == null || !isAttachmentsItem(item)) { return []; }
  return asAttachmentsItem(item).computed_attachments
    .map(id => itemState.get(id))
    .filter((attachment): attachment is Item => attachment != null && isWork(attachment) && asWorkItem(attachment).workRecipe)
    .map(attachment => asWorkItem(attachment));
}

/** A recipe's name as menus and messages give it. */
export function recipeName(recipe: WorkItem): string {
  const name = recipe.title.trim() || recipe.instruction?.trim() || "Recipe";
  return name.length > 40 ? `${name.slice(0, 39)}…` : name;
}

/** A change to a table's columns that moved its cells, counted as column inputs count (the row items are 0). */
export type ColumnChange = { permutation: number[] } | { inserted: number } | { deleted: number, deletedName: string };

/**
 * After Insert column or Delete column moved a table's cells, the work items reading its columns follow them. The
 * server remaps every one, loaded here or not, and carries their runs' stamps over, so an answer that read the same
 * cells stays up to date; a deleted column's readers say it was deleted rather than read a neighbour. The loaded ones
 * are remapped here as well, without saving, so a change made to one before the server's arrives doesn't send its old
 * inputs back.
 */
export function remapColumnInputs(store: StoreContextModel, tableId: Uid, change: ColumnChange): void {
  const map = (column: number): number | null => "permutation" in change ? change.permutation[column] ?? column
    : "inserted" in change
    ? (column >= change.inserted ? column + 1 : column)
    : (column == change.deleted ? null : column > change.deleted ? column - 1 : column);
  for (const item of itemState.all()) {
    if (!isWork(item)) { continue; }
    const work = asWorkItem(item);
    if (work.workInputs == null) { continue; }
    let changed = false;
    const next = work.workInputs.map((input: any) => {
      if (input.column != tableId || "deleted" in input) { return input; }
      const now = map(input.index);
      if (now == input.index) { return input; }
      changed = true;
      // Keys in the order the server writes them (sorted), as the work item dialog compares references by their JSON.
      return now == null
        ? { column: tableId, deleted: "deletedName" in change ? change.deletedName.trim() : "", index: input.index }
        : { column: tableId, index: now };
    });
    if (changed) { work.workInputs = next; }
  }
  server.remapColumnInputs({ tableId, ...change })
    .then(({ count }) => { if (count > 0) { requestContainerSyncSoon(store); } })
    .catch(e => {
      console.error("Could not remap the work items reading a table's columns:", e);
      showWorkItemMessage(store, "Work items reading this table's columns could not be updated.", TransientMessageType.Error);
    });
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
 * Whether it was replaced: if not, the user has been told why.
 */
export async function detachWorkItemResult(store: StoreContextModel, work: WorkItem): Promise<boolean> {
  let response;
  try {
    response = await server.detachWorkItemResult(work.id);
  } catch (e) {
    console.error("Could not detach the result of a work item:", e);
    showWorkItemMessage(store, "Could not replace the work item with its answer.", TransientMessageType.Error);
    return false;
  }
  if ("refused" in response) {
    showWorkItemMessage(store, response.refused, TransientMessageType.Error);
    return false;
  }
  const answerId = work.computed_answerId;
  const replacement = itemState.upsertItemFromServerObject(response.item, null);
  if (answerId != null) { moveOffDetachedAnswer(store, answerId, work.id); }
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
  return true;
}

/**
 * What was focused or selected through a work item's answer, or in it, is now so through what replaced the work item.
 * Its veid was {answer, work item} (or {answer, link} through a link), and the replacement's is {work item} (or
 * {work item, link}): the work item's id. The answer's visual element is gone, and with it what was in it, so focus
 * there goes to the replacement as a whole. Left alone, focus would name an item that no longer exists.
 */
function moveOffDetachedAnswer(store: StoreContextModel, answerId: Uid, workId: Uid): void {
  const replacementVeid = (veid: Veid): Veid => ({ itemId: workId, linkIdMaybe: veid.linkIdMaybe == workId ? null : veid.linkIdMaybe });
  const focusPath = store.history.getFocusPathMaybe();
  for (let path = focusPath; path != null && path != ""; path = VeFns.parentPath(path)) {
    const veid = VeFns.veidFromPath(path);
    if (veid.itemId != answerId) { continue; }
    store.history.setFocus(VeFns.addVeidToPath(replacementVeid(veid), VeFns.parentPath(path)));
    break;
  }
  const selected = store.overlay.selectedVeids.get();
  if (selected.some(veid => veid.itemId == answerId)) {
    store.overlay.selectedVeids.set(selected.map(veid => veid.itemId == answerId ? replacementVeid(veid) : veid));
  }
}

/**
 * Runs a work item, unless it's already queued or running. The server writes the new status, which container sync
 * brings back within seconds. It's shown at once here, so Run doesn't seem to do nothing meanwhile; sync then replaces
 * it with the server's.
 */
export async function runWorkItem(store: StoreContextModel, work: WorkItem): Promise<void> {
  if (workItemIsPending(work)) { return; }
  work.workRun = { ...(work.workRun ?? {}), status: "queued", error: undefined };
  store.touchToolbar();
  requestArrange(store, "work-item-run");
  try {
    await server.runWorkItems({ ids: [work.id] });
  } catch (e) {
    console.error("Could not run work item:", e);
  }
}

/** Stops a queued or running work item, shown at once as runWorkItem shows a run. */
export async function stopWorkItem(store: StoreContextModel, work: WorkItem): Promise<void> {
  if (!workItemIsPending(work)) { return; }
  work.workRun = { ...work.workRun!, status: "failed", error: "Cancelled." };
  store.touchToolbar();
  requestArrange(store, "work-item-stop");
  try {
    await server.cancelWorkItems({ ids: [work.id] });
  } catch (e) {
    console.error("Could not stop work item:", e);
  }
}

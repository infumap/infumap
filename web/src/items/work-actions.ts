/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { RelationshipToParent } from "../layout/relationship-to-parent";
import { failReasonText } from "../components/toolbar/networkStatusSummary";
import { networkFailureReason, requestContainerSyncSoon, requestItemReconciliation, server } from "../server";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import { isContainer } from "./base/container-item";
import { isTable } from "./table-item";
import { ArrangeAlgorithm, asPageItem, isPage } from "./page-item";
import { Item } from "./base/item";
import { asAttachmentsItem, isAttachmentsItem } from "./base/attachments-item";
import { fieldName } from "./base/table-row";
import { ApplyRecipeTarget, WorkPlacementPreview, WorkPlacementResult } from "../server";
import { asWorkItem, isWork, WorkItem, workItemDisplayName, workItemIsPending, WorkRun } from "./work-item";
import { ItemFns } from "./base/item-polymorphism";
import { asContainerItem } from "./base/container-item";
import { markChildrenLoadAsInitiatedOrComplete } from "../layout/load";
import { requestArrange } from "../layout/arrange";
import { VeFns, Veid } from "../layout/visual-element";
import { Uid } from "../util/uid";


export function workRunUrl(id: Uid): string {
  return `/files/${id}/work-run`;
}

/**
 * Whether "Fill like this one" is offered for a work item: one attached to an item in a container, as the server
 * requires. Copies go to a field on peers. The source retains its name, if any.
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

export function workActionErrorText(message: string, error: unknown): string {
  const reason = networkFailureReason(error);
  return reason == "unknown"
    ? `${message}. ${error instanceof Error ? error.message : ""}`.trim()
    : `${message} because ${failReasonText(reason)}.`;
}

function confirmPlacement(store: StoreContextModel, preview: WorkPlacementPreview, run: boolean, sourceUnnamed = false): boolean {
  const { field, added, skipped, ineligible, unwritable, outsideView } = preview;
  const action = run ? "Add and run" : "Add";
  const lines = [action + " " + added + " work item" + (added == 1 ? "" : "s") + " in “" + field + "”?"];
  if (sourceUnnamed) { lines.push("Only copies get this field. The original stays unnamed."); }
  if (skipped) { lines.push(skipped + " already have this field."); }
  if (ineligible) { lines.push(ineligible + " links or other items cannot receive work."); }
  if (unwritable) { lines.push(unwritable + " are read-only."); }
  if (outsideView) { lines.push("This field is outside the visible columns. Open ▸N or add the field to the view."); }
  if (!added) {
    showWorkItemMessage(store, ["Nothing to add.", ...lines.slice(1)].join(" "), TransientMessageType.Info);
    return false;
  }
  return window.confirm(lines.join("\n"));
}

function madeMessage(result: WorkPlacementResult, field: string): string {
  const { count, queued, skipped, ineligible, unwritable } = result;
  const messages = [count ? 'Added ' + count + ' work item' + (count == 1 ? '' : 's') + ' in “' + field + '”.' : "Nothing to add."];
  if (queued) { messages.push('Queued ' + queued + '.'); }
  if (skipped) { messages.push('Skipped ' + skipped + ' already holding “' + field + '”.'); }
  if (ineligible) { messages.push(`${ineligible} cannot hold attachments.`); }
  if (unwritable) { messages.push(`${unwritable} read-only.`); }
  return messages.join(" ");
}

/** Fills like a work item, and says how many were added. They arrive through container sync, asked for at once. */
export async function fillLikeWorkItem(store: StoreContextModel, work: WorkItem, run: boolean = false): Promise<void> {
  try {
    const requested = work.field ?? window.prompt("Which output field should the copies fill?");
    if (requested == null) { return; }
    const field = fieldName(requested);
    if (!field) { showWorkItemMessage(store, "Enter an output field name.", TransientMessageType.Error); return; }
    const preview = await server.previewFillLike(work.id, field);
    if (!confirmPlacement(store, preview, run, !work.field)) { return; }
    const result = await server.fillLike({ id: work.id, field, run });
    requestContainerSyncSoon(store);
    showWorkItemMessage(store, madeMessage(result, field), TransientMessageType.Info);
  } catch (e) {
    console.error("Could not fill like a work item:", e);
    showWorkItemMessage(store, e instanceof Error ? e.message : "Could not fill like this work item.", TransientMessageType.Error);
  }
}

/** Fills missing values with work items. Running the column is a separate menu action. */
export async function fillFromRecipe(store: StoreContextModel, recipeId: Uid, target: ApplyRecipeTarget): Promise<void> {
  try {
    const preview = await server.previewApplyRecipe(recipeId, target);
    if (!confirmPlacement(store, preview, false)) { return; }
    const result = await server.applyRecipe({ recipeId, target });
    requestContainerSyncSoon(store);
    showWorkItemMessage(store, madeMessage(result, target.field), TransientMessageType.Info);
  } catch (e: any) {
    console.error("Could not fill the column:", e);
    showWorkItemMessage(store, `Could not fill the column${e?.message ? `: ${e.message}` : "."}`, TransientMessageType.Error);
  }
}

/** Without a status filter the server selects only work items that have never run. */
export async function runColumnWorkItems(store: StoreContextModel, containerId: Uid, field: string): Promise<void> {
  try {
    const { count } = await server.runWorkItems({ containerId, field });
    requestContainerSyncSoon(store);
    const message = count == 0 ? `Nothing to run in “${field}”.` : `Queued ${count} work item${count == 1 ? "" : "s"} in “${field}”.`;
    showWorkItemMessage(store, message, TransientMessageType.Info);
  } catch (e) {
    console.error("Could not run the column's work items:", e);
    showWorkItemMessage(store, e instanceof Error ? e.message : "Could not run the column's work items.", TransientMessageType.Error);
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

/** Make every instance independent while keeping each answer. */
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
  const name = workItemDisplayName(recipe);
  return name.length > 40 ? `${name.slice(0, 39)}…` : name;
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
 * failed re-run keeps the previous answer.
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

// The command queue sends Run and Stop in order, but both clicks can happen before the first reply.
// If both fail, Stop must restore the state before Run.
const pendingRunChanges = new WeakMap<WorkRun, { confirmed: WorkRun | null }>();

async function changeWorkRun(store: StoreContextModel, work: WorkItem, action: "run" | "stop"): Promise<void> {
  const previous = work.workRun;
  const state = (previous && pendingRunChanges.get(previous)) ?? { confirmed: previous };
  const optimistic: WorkRun = action == "run"
    ? { ...previous, status: "queued", error: undefined }
    : { ...previous, status: "failed", error: "Cancelled." };
  pendingRunChanges.set(optimistic, state);
  work.workRun = optimistic;
  store.touchToolbar();
  requestArrange(store, `work-item-${action}`);
  try {
    const request = { ids: [work.id] };
    const { count } = await (action == "run" ? server.runWorkItems(request) : server.cancelWorkItems(request));
    if (count > 0) {
      state.confirmed = optimistic;
      requestContainerSyncSoon(store);
      return;
    }
    showWorkItemMessage(store, action == "run" ? "No work was queued." : "No work was stopped.", TransientMessageType.Info);
  } catch (e) {
    console.error(`Could not ${action} work item:`, e);
    showWorkItemMessage(store, workActionErrorText(`Could not ${action} the work item`, e), TransientMessageType.Error);
  } finally {
    pendingRunChanges.delete(optimistic);
  }

  // A later click or a sync may already have supplied a newer run or replaced the item.
  if (work.workRun === optimistic && itemState.get(work.id) === work) {
    work.workRun = state.confirmed;
    store.touchToolbar();
    requestArrange(store, `work-item-${action}-rejected`);
    requestItemReconciliation(store, work.id);
  }
}

export async function runWorkItem(store: StoreContextModel, work: WorkItem): Promise<void> {
  if (workItemIsPending(work)) { return; }
  await changeWorkRun(store, work, "run");
}

export async function stopWorkItem(store: StoreContextModel, work: WorkItem): Promise<void> {
  if (!workItemIsPending(work)) { return; }
  await changeWorkRun(store, work, "stop");
}

export async function stopWorkBatch(store: StoreContextModel, batchId: Uid): Promise<number> {
  try {
    const { count } = await server.cancelWorkItems({ batchId });
    return count;
  } finally {
    // Even if the reply was lost, the server may have stopped some or all of the batch.
    requestContainerSyncSoon(store);
  }
}

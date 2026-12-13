/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import type { Item } from "../items/base/item";
import { ItemFns } from "../items/base/item-polymorphism";
import { CommandFailedError, GET_ITEMS_MODE__ITEM_AND_ATTACHMENTS_ONLY, server } from "../server";

export interface ParagraphEdit {
  add?: Item[],
  update?: Item,
  remove?: string[],
}

type Step = { kind: "add", item: Item } | { kind: "update", item: Item } | { kind: "remove", id: string };

function snapshot(item: Item): Item {
  return ItemFns.fromObject(JSON.parse(JSON.stringify(ItemFns.toObject(item))), item.origin);
}

/**
 * A split must have somewhere durable for the suffix before shortening the original. A join must
 * save the survivor before removing any source. Freeze each edit separately so that a second Enter
 * while the first add is in flight can't shorten the text sent by the first edit.
 */
export function paragraphSteps(edit: ParagraphEdit): Step[] {
  const steps: Step[] = [];
  for (const item of edit.add ?? []) { steps.push({ kind: "add", item: snapshot(item) }); }
  if (edit.update) { steps.push({ kind: "update", item: snapshot(edit.update) }); }
  for (const id of edit.remove ?? []) { steps.push({ kind: "remove", id }); }
  return steps;
}

/** A lost add response can mean the new paragraph is already there. Only accept our own saved content. */
async function alreadyAdded(item: Item): Promise<boolean> {
  try {
    const fetched = await server.fetchItems(item.id, GET_ITEMS_MODE__ITEM_AND_ATTACHMENTS_ONLY);
    const actual = ItemFns.fromObject(fetched.item, null);
    const expected = ItemFns.toObject(item);
    const saved = ItemFns.toObject(actual) as Record<string, unknown>;
    if (Object.entries(expected).some(([key, value]) =>
      key != "lastModifiedDate" && key != "creationDate" && JSON.stringify(saved[key]) != JSON.stringify(value))) {
      throw new CommandFailedError("add-item", "client");
    }
    return true;
  } catch (error) {
    if (error instanceof CommandFailedError && error.failReason == "not-found") { return false; }
    throw error;
  }
}

export async function saveParagraphStep(step: Step, retry: boolean, stillPending: () => boolean): Promise<void> {
  if (step.kind == "add") {
    // The user can discard pending saves while the lookup is in flight.
    if (retry && (await alreadyAdded(step.item) || !stillPending())) { return; }
    await server.addItem(step.item, null);
  } else if (step.kind == "update") {
    await server.updateItem(step.item, "paragraph");
  } else {
    try {
      await server.deleteItem(step.id, "paragraph");
    } catch (error) {
      if (!retry || !(error instanceof CommandFailedError) || error.failReason != "not-found") { throw error; }
    }
  }
}

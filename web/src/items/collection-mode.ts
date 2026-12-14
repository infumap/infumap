/*
  Copyright (C) The Infumap Authors
  This file is part of Infumap.

  This program is free software: you can redistribute it and/or modify
  it under the terms of the GNU Affero General Public License as
  published by the Free Software Foundation, either version 3 of the
  License, or (at your option) any later version.

  This program is distributed in the hope that it will be useful,
  but WITHOUT ANY WARRANTY; without even the implied warranty of
  MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
  GNU Affero General Public License for more details.

  You should have received a copy of the GNU Affero General Public License
  along with this program.  If not, see <https://www.gnu.org/licenses/>.
*/

import { createSignal } from "solid-js";
import { CollectionAddResponse, CollectionRemoveResponse, CollectionSummary, ItemCoverage, server } from "../server";
import { itemState } from "../store/ItemState";
import type { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import type { Uid } from "../util/uid";
import {
  collectionMark, collectionMemberCount, resetCollectionMarks, settleCollectionMarks, showUnsavedCollectionMarks,
} from "./collection-marks";
import { queryCollections, refreshQueryCollections } from "./query-scope";

/**
 * Collection mode: the collection being curated, while the user moves about Infumap. It is application interaction
 * state, kept here rather than on a page or link, and is not persisted, so a reload leaves the mode.
 *
 * The summary is as it was when the mode was entered. The collection list is fetched again whenever a picker opens,
 * and `collectionModeSummary` prefers that newer entry.
 */
const [collectionModeEntry, setCollectionModeEntry] = createSignal<CollectionSummary | null>(null);

export function collectionModeCollectionId(): Uid | null {
  return collectionModeEntry()?.id ?? null;
}

export function collectionModeActive(): boolean {
  return collectionModeEntry() != null;
}

/**
 * The collection being curated, with the latest listed title and path. Coverage checks and membership edits
 * refresh the count between picker openings.
 */
export function collectionModeSummary(): CollectionSummary | null {
  const entry = collectionModeEntry();
  if (entry == null) { return null; }
  const listed = queryCollections()?.find(collection => collection.id == entry.id) ?? entry;
  return { ...listed, memberCount: collectionMemberCount() ?? entry.memberCount };
}

/** False once a fetched collection list no longer has it: deleted, trashed or made an ordinary page meanwhile. */
export function collectionModeCollectionListed(): boolean {
  const entry = collectionModeEntry();
  const list = queryCollections();
  return entry == null || list == null || list.some(collection => collection.id == entry.id);
}

/** Enters the mode for the collection, or switches to it. The user stays where they are. */
export function enterCollectionMode(collection: CollectionSummary): void {
  if (collection.id != collectionModeCollectionId()) { resetCollectionMarks(collection.id); }
  setCollectionModeEntry(collection);
}

export function exitCollectionMode(): void {
  if (!collectionModeActive()) { return; }
  setCollectionModeEntry(null);
  resetCollectionMarks(null);
}

/** On logout or account change. */
export function clearCollectionMode(): void {
  exitCollectionMode();
}


// ---- Adding and removing ----
//
// Only Cmd/Ctrl-click edits membership. A drag or Shift-click could otherwise change many items by accident,
// and each edit saves immediately.

/**
 * Says something the marks can't, in the toolbar's passing message: what was skipped and why, an item still included
 * through a member above it, a failed save. The marks themselves show what was added or removed. A failed save puts
 * its marks back, so clicking again is the retry.
 */
function say(store: StoreContextModel, text: string, type: TransientMessageType = TransientMessageType.Info): void {
  const message = { text, type };
  store.overlay.toolbarTransientMessage.set(message);
  // By identity, so the timer of an earlier message doesn't cut a later one short.
  setTimeout(() => {
    if (store.overlay.toolbarTransientMessage.get() === message) { store.overlay.toolbarTransientMessage.set(null); }
  }, type == TransientMessageType.Error ? 6000 : 4000);
}

function quoted(title: string | null): string {
  return title == null || title.trim() == "" ? "An item" : `\u201c${title.trim()}\u201d`;
}

function itemDescription(itemId: Uid): string {
  // A composite or other untitled item has only a stand-in such as "[composite]", which reads oddly in quotes.
  const title = (itemState.get(itemId) as { title?: unknown } | undefined)?.title;
  return typeof title == "string" && title.trim() != "" ? quoted(title) : "1 item";
}

/** Removes a direct member or makes the clicked item a direct member. */
export function toggleCollectionMember(store: StoreContextModel, itemId: Uid): void {
  const collectionId = collectionModeCollectionId();
  if (collectionId == null) { return; }
  if (!collectionModeCollectionListed()) {
    say(store, "Nothing was changed: it is no longer a collection.", TransientMessageType.Error);
    return;
  }
  const ids = [itemId];
  if (collectionMark(itemId)?.kind != "direct") {
    void save(store, collectionId, `Could not add ${itemDescription(itemId)}`,
      () => showUnsavedCollectionMarks(ids, { kind: "direct" }),
      () => server.collectionAdd(collectionId, ids),
      (response: CollectionAddResponse, seq) => {
        const saved = new Map<Uid, ItemCoverage | null>();
        for (const id of [...response.added, ...response.alreadyMembers]) { saved.set(id, { kind: "direct" }); }
        settleCollectionMarks(seq, { marks: saved, memberCount: response.memberCount });
        const skipped = response.skipped[0];
        if (skipped) { say(store, `${quoted(skipped.title)} was not added: ${skipped.reason}`); }
      });
  } else {
    void save(store, collectionId, `Could not remove ${itemDescription(itemId)}`,
      () => showUnsavedCollectionMarks(ids, null),
      () => server.collectionRemove(collectionId, ids),
      (response: CollectionRemoveResponse, seq) => {
        const inherited = response.inherited[0];
        const saved = new Map<Uid, ItemCoverage | null>();
        saved.set(itemId, inherited
          ? { kind: "inherited", viaId: inherited.viaId, viaTitle: inherited.viaTitle }
          : null);
        settleCollectionMarks(seq, { marks: saved, memberCount: response.memberCount });
        if (inherited && response.removed.length > 0) {
          say(store, `${itemDescription(itemId)} is still included via ${inherited.viaTitle ?? "an untitled page"}.`);
        }
      });
  }
}

async function save<T>(
  store: StoreContextModel,
  collectionId: Uid,
  failureText: string,
  showUnsaved: () => number,
  request: () => Promise<T>,
  done: (response: T, seq: number) => void,
): Promise<void> {
  const seq = showUnsaved();
  try {
    const response = await request();
    // A switch to another collection meanwhile keeps the save, but its result is about the earlier one, and the
    // switch dropped the unsaved marks.
    if (collectionModeCollectionId() != collectionId) { return; }
    done(response, seq);
  } catch (e) {
    console.error(`${failureText}:`, e);
    if (collectionModeCollectionId() != collectionId) { return; }
    settleCollectionMarks(seq, null);
    // The server's reason does not reach the client. The commonest one, a collection deleted or unflagged meanwhile,
    // shows on the toolbar button once the list is fetched again.
    void refreshQueryCollections(store);
    say(store, `${failureText}. Try again.`, TransientMessageType.Error);
  }
}

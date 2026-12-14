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

import { Accessor, createSignal, onCleanup, Setter } from "solid-js";
import { server, whenLocalMutationsSettled } from "../server";
import type { Uid } from "../util/uid";

// Only the signed-in user's local targets are checked. Keep answers across navigation, but retain
// reactive state only while at least one triangle for that target is on screen.
const cached = new Map<Uid, boolean>();
const visible = new Map<Uid, { read: Accessor<boolean>, write: Setter<boolean>, count: number }>();
const pending = new Set<Uid>();
let revision: string | null = null;
let generation = 0;
let timer: ReturnType<typeof setTimeout> | null = null;
let fetching = false;
let retryOnSync = false;

export function clearLinkTargetTrash(): void {
  generation++;
  revision = null;
  cached.clear();
  visible.clear();
  pending.clear();
  if (timer != null) { clearTimeout(timer); timer = null; }
  retryOnSync = false;
}

function remember(id: Uid, trashed: boolean): void {
  pending.delete(id);
  cached.set(id, trashed);
  visible.get(id)?.write(trashed);
}

// An item load can race a sync. Never let a late response replace a known revision.
export function rememberLoadedTarget(id: Uid, token: string, trashed: boolean): void {
  revision ??= token;
  if (token == revision) { remember(id, trashed); }
}

/** Returns true on a change, including a restore in another tab outside all subscribed containers. */
export function observeTrashRevision(token: string): boolean {
  const changed = revision != null && revision != token;
  revision = token;
  if (changed) {
    generation++;
    cached.clear();
    pending.clear();
    for (const id of visible.keys()) { pending.add(id); }
  }
  if (changed || retryOnSync) {
    retryOnSync = false;
    scheduleFetch();
  }
  return changed;
}

/** Called inside a reactive owner so retargeting or hiding a link releases its previous target. */
export function watchLinkTargetTrash(id: Uid): Accessor<boolean> {
  let entry = visible.get(id);
  if (!entry) {
    const [read, write] = createSignal(cached.get(id) ?? false);
    entry = { read, write, count: 0 };
    visible.set(id, entry);
    if (!cached.has(id)) {
      pending.add(id);
      scheduleFetch();
    }
  }
  entry.count++;
  onCleanup(() => {
    if (visible.get(id) !== entry || --entry.count > 0) { return; }
    visible.delete(id);
    pending.delete(id);
  });
  return entry.read;
}

function scheduleFetch(): void {
  if (timer != null || fetching || pending.size == 0 || retryOnSync) { return; }
  timer = setTimeout(() => { timer = null; void fetchPending(); }, 30);
}

async function fetchPending(): Promise<void> {
  fetching = true;
  try {
    while (pending.size > 0) {
      // A bulk move sends a series of individual updates. Check the final revision once the
      // whole group settles, without inserting reads ahead of the remaining writes.
      await whenLocalMutationsSettled();
      if (pending.size == 0) { return; }
      const requested = generation;
      const ids: Uid[] = [];
      for (const id of pending) {
        ids.push(id);
        if (ids.length == 2000) { break; }
      }
      try {
        const result = await server.linkTargetTrash(ids);
        if (requested != generation) { continue; }
        observeTrashRevision(result.trashRevision);
        const trashed = new Set(result.trashed);
        for (const id of ids) { remember(id, trashed.has(id)); }
      } catch (error) {
        if (requested != generation) { continue; }
        // Preserve the last known indicators on network failure. Retry with the next successful sync.
        retryOnSync = true;
        console.error("Could not check link targets in Trash:", error);
        return;
      }
    }
  } finally {
    fetching = false;
  }
}

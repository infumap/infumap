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

/**
 * A chat's context: what the model has been given in the chat so far, as a list of items, worked out from the chat as
 * loaded. A chat is an append-only log, so whatever was sent stays in front of the model: an entry can't be removed,
 * only left out of a new chat. The list has no state of its own and changes nothing the model is sent.
 *
 * Only completed turns count, as only they are in the model history, and the turn running, whose message the model
 * has. An item whose text was attached is listed once, under the last message it came with. An item the model read
 * with a tool is listed apart, as its read is usually partial, and not at all if its text was also attached. Search
 * results are not listed: the model saw only their titles and snippets.
 */

import { server, type LoadChatAttachment } from "../server";
import type { StoreContextModel } from "../store/StoreProvider";
import type { QueryChatActivityToolCall } from "../store/StoreProvider_PerItem";
import { itemState } from "../store/ItemState";
import { newUid, type Uid } from "../util/uid";
import { CHAT_ATTACHMENTS_MAX_COUNT, pastedItemAttachment, type ChatDraftAttachment } from "./chat-attachment";
import { getQueryRuntime, type QueryItem } from "./query-item";

export interface ChatContextEntry {
  /** Unique in the list: the item, or for text the user attached, the attachment. */
  key: string,
  kind: "attached" | "read",
  /** Null for text the user attached. */
  itemId: Uid | null,
  title: string,
  /** The message it came with, or the turn it was read in, from 1. */
  turn: number,
  /** For text the user attached: its attachment in the transcript, to load its text from. */
  attachment: LoadChatAttachment | null,
  /** For a read: how many of the item's fragments were read, and its last fragment's ordinal, if known. */
  fragmentsRead: number,
  lastFragment: number | null,
}

const GET_FRAGMENT_TOOL = "infumap_get_fragment";

/** The first 32 hex digits in a row, as the server reads an item id from a tool's link argument. */
function itemIdInText(text: string): Uid | null {
  const match = /(?:^|[^0-9a-fA-F])([0-9a-fA-F]{32})(?![0-9a-fA-F])/.exec(text);
  return match == null ? null : match[1].toLowerCase();
}

function objectOf(value: unknown): Record<string, unknown> | null {
  if (typeof value == "string") {
    try { value = JSON.parse(value); } catch { return null; }
  }
  return typeof value == "object" && value != null && !Array.isArray(value) ? value as Record<string, unknown> : null;
}

function itemTitle(itemId: Uid): string | null {
  const title = (itemState.get(itemId) as { title?: string } | undefined)?.title?.trim() ?? "";
  return title == "" ? null : title;
}

/**
 * The item and fragment a completed read got. Its result preview says, from the fragment's header; reads recorded
 * before it did fall back to the call's arguments, without the item's length.
 */
function fragmentRead(call: QueryChatActivityToolCall): { itemId: Uid, title: string | null, fragment: number, lastFragment: number | null } | null {
  if (call.name != GET_FRAGMENT_TOOL || call.status != "complete") { return null; }
  const preview = objectOf(call.resultPreview);
  if (preview == null || preview.error != null) { return null; }
  const args = objectOf(call.arguments);
  const itemId = typeof preview.itemId == "string" ? preview.itemId
    : typeof args?.link == "string" ? itemIdInText(args.link) : null;
  if (itemId == null) { return null; }
  const fragment = typeof preview.fragment == "number" ? preview.fragment
    : typeof args?.fragmentOrdinal == "number" ? args.fragmentOrdinal : 0;
  const lastFragment = typeof preview.lastFragment == "number" ? preview.lastFragment : null;
  return { itemId, title: typeof preview.title == "string" ? preview.title : null, fragment, lastFragment };
}

/** The chat's context, attachments first, each in the order it entered the chat. */
export function chatContextEntries(store: StoreContextModel, queryItem: QueryItem): Array<ChatContextEntry> {
  const chat = getQueryRuntime(store, queryItem).chat;
  const answeredBy = new Map<Uid, number>();
  chat.completedActivities.forEach((activity, index) => {
    for (const rootId of activity.assistantRootIds) { answeredBy.set(rootId, index); }
  });
  const userRootIndexes = chat.rootItemIds
    .map((rootId, index) => chat.userTurnAttachments[rootId] != null ? index : -1)
    .filter(index => index >= 0);
  const running = chat.requestId != null || chat.runningElsewhere;

  const attached = new Map<string, ChatContextEntry>();
  const reads = new Map<string, ChatContextEntry & { fragments: Set<number> }>();
  userRootIndexes.forEach((rootIndex, n) => {
    const turn = n + 1;
    const nextRootIndex = userRootIndexes[n + 1] ?? chat.rootItemIds.length;
    const answers = chat.rootItemIds.slice(rootIndex + 1, nextRootIndex)
      .map(rootId => answeredBy.get(rootId)).filter((index): index is number => index != null);
    const isLast = n == userRootIndexes.length - 1;
    if (answers.length == 0 && !(isLast && running)) { return; }

    for (const attachment of chat.userTurnAttachments[chat.rootItemIds[rootIndex]]) {
      if (attachment.skill == true) { continue; }
      const key = attachment.itemId != null ? `item:${attachment.itemId}` : `attachment:${attachment.id}`;
      attached.delete(key);
      attached.set(key, {
        key, kind: "attached", itemId: attachment.itemId ?? null, title: attachment.title, turn,
        attachment: attachment.itemId == null ? attachment : null, fragmentsRead: 0, lastFragment: null,
      });
    }

    for (const index of new Set(answers)) {
      for (const round of chat.completedActivities[index].rounds) {
        for (const call of round.toolCalls) {
          const read = fragmentRead(call);
          if (read == null) { continue; }
          const key = `item:${read.itemId}`;
          const entry = reads.get(key) ?? {
            key, kind: "read" as const, itemId: read.itemId, title: "", turn, attachment: null,
            fragmentsRead: 0, lastFragment: null, fragments: new Set<number>(),
          };
          entry.fragments.add(read.fragment);
          entry.fragmentsRead = entry.fragments.size;
          entry.lastFragment = read.lastFragment ?? entry.lastFragment;
          entry.title = read.title ?? (entry.title || itemTitle(read.itemId) || "Untitled");
          reads.set(key, entry);
        }
      }
    }
  });

  const readEntries = [...reads.values()]
    .filter(entry => !attached.has(entry.key))
    .map(({ fragments: _, ...entry }) => entry);
  return [...[...attached.values()].sort((a, b) => a.turn - b.turn), ...readEntries];
}

/** The items whose text has been sent in the chat, or is being sent with the turn running. */
export function chatAttachedItemIds(store: StoreContextModel, queryItem: QueryItem): Set<Uid> {
  return new Set(chatContextEntries(store, queryItem)
    .filter(entry => entry.kind == "attached" && entry.itemId != null)
    .map(entry => entry.itemId!));
}

/** How much of an item the model read, for its line in the list. */
export function chatContextReadExtent(entry: ChatContextEntry): string {
  if (entry.lastFragment == null || entry.lastFragment == 0) { return "read"; }
  const parts = entry.lastFragment + 1;
  return entry.fragmentsRead >= parts ? `all ${parts} parts` : `${entry.fragmentsRead} of ${parts} parts`;
}

/**
 * Attachments for a new chat with these entries: each item read again now, in full, and text the user attached loaded
 * from this chat. Errors say what could not be attached; the rest still are.
 */
export async function chatContextAttachments(
  store: StoreContextModel, queryItem: QueryItem, entries: Array<ChatContextEntry>,
): Promise<{ attachments: Array<ChatDraftAttachment>, errors: Array<string> }> {
  const userId = store.user.getUserMaybe()?.userId;
  if (userId == null) { return { attachments: [], errors: [] }; }
  const results = await Promise.all(entries.slice(0, CHAT_ATTACHMENTS_MAX_COUNT).map(async (entry): Promise<ChatDraftAttachment | string> => {
    if (entry.itemId != null) { return pastedItemAttachment(entry.itemId, userId); }
    const attachment = entry.attachment!;
    try {
      const text = await server.loadChatAttachment({ queryItemId: queryItem.id }, attachment.id);
      return { id: newUid(), title: attachment.title, mimeType: attachment.mimeType, text };
    } catch (error) {
      console.error("Could not load a chat attachment:", error);
      return `Could not load ${attachment.title}.`;
    }
  }));
  return {
    attachments: results.filter((result): result is ChatDraftAttachment => typeof result != "string"),
    errors: results.filter((result): result is string => typeof result == "string"),
  };
}

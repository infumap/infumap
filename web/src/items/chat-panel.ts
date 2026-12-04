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
 * The pinned chat: any chat in the Queries page can be pinned, one at a time, and then stays with the user on other
 * pages, in the chat panel, so they can bring it things from wherever they are. It is a view of an ordinary chat, not a
 * second kind of chat: the same transcript and setup. The Queries page stays the place to read a whole chat and to
 * change its setup.
 *
 * Pinned and shown are separate: hiding the panel keeps the pin, and the toolbar keeps naming the chat, so it can be
 * shown again with one click. Unpinning ends it.
 *
 * The chat is not told where the user is. An earlier version sent the page and selection with every message, which
 * added a second way of giving the chat context, beside attachments, and still left the model unable to read a page
 * outside the chat's scope. Context is attached instead, by dropping, pasting or the panel's attach menu, and is then
 * readable whatever the scope, as attachments are.
 *
 * Its state is here, not in the component, so the draft and the pinned chat survive navigation, and the toolbar
 * button and item drops can reach it.
 */

import { createSignal } from "solid-js";
import { VeFns } from "../layout/visual-element";
import { ensureQueryItemUnderQueries, navigateToQueries, preloadQueries } from "../layout/navigation";
import { arrangeNow } from "../layout/arrange";
import { PinnedTo } from "./base/item";
import { itemState } from "../store/ItemState";
import type { StoreContextModel } from "../store/StoreProvider";
import type { Uid } from "../util/uid";
import {
  chatStreamingStateForQuery, clearQueryChat, ensureQueryChatLoaded, ensureTemporaryQueryChatPage, isLiveQueryChat,
  queryChatHasContent, submitQueryChatMessage,
} from "./chat";
import {
  CHAT_ATTACHMENTS_MAX_COUNT, ChatDraftAttachment, pastedItemAttachment, pastedTextAttachment,
} from "./chat-attachment";
import { asPageItem, isPage } from "./page-item";
import { asQueryItem, getQueryRuntime, isQueryItem, isQueryResearchRun, setQueryMode, type QueryItem } from "./query-item";
import { asCompositeItem, isComposite } from "./composite-item";
import { asNoteItem, isNote } from "./note-item";
import { ensureQueryConfigurationReady } from "./query-configuration-state";
import { isLink, asLinkItem } from "./link-item";

/** How many recent chats the panel's chooser lists before "All chats in Queries". */
const RECENT_CHATS_SHOWN = 8;

const ATTACHMENT_LIMIT_MESSAGE = `A message can have at most ${CHAT_ATTACHMENTS_MAX_COUNT} attachments.`;

const [activeChatId, setActiveChatId] = createSignal<Uid | null>(null);
const [panelOpen, setPanelOpen] = createSignal(false);
const [draftText, setDraftText] = createSignal("");
const [draftAttachments, setDraftAttachments] = createSignal<Array<ChatDraftAttachment>>([]);
const [pendingAttachments, setPendingAttachments] = createSignal(0);
const [attachmentError, setAttachmentError] = createSignal<string | null>(null);
/** Whether the panel is on screen now: pinned, shown, and on a page where it is drawn. */
const [panelVisible, setPanelVisible] = createSignal(false);
/** An answer finished while the panel was not on screen. */
const [unseenAnswer, setUnseenAnswer] = createSignal(false);
const [starting, setStarting] = createSignal(false);
/** Bumped when the user opens the panel to type in it. Not when it reappears after leaving Queries: taking the
 *  keyboard then would stop the page's keys working. */
const [focusRequest, setFocusRequest] = createSignal(0);
let panelElement: HTMLElement | null = null;
/** Item state is not reactive: bumped when something the panel reads from it has changed, such as Queries loading. */
const [revision, setRevision] = createSignal(0);
/** Bumped to drop attachments still loading for a draft that has been sent or reset. */
let draftGeneration = 0;
let attachmentQueue = Promise.resolve();
let restoredForUserId: Uid | null = null;

export {
  activeChatId as chatPanelActiveChatId,
  panelOpen as chatPanelOpen,
  draftText as chatPanelDraftText,
  setDraftText as setChatPanelDraftText,
  draftAttachments as chatPanelDraftAttachments,
  pendingAttachments as chatPanelPendingAttachments,
  attachmentError as chatPanelAttachmentError,
  unseenAnswer as chatPanelUnseenAnswer,
  starting as chatPanelStarting,
  focusRequest as chatPanelFocusRequest,
};

export function setChatPanelElement(el: HTMLElement | null): void {
  panelElement = el;
}

/** Whether a point (client px) is over the shown panel, where a dragged item is attached instead of moved. */
export function chatPanelContainsClientPoint(px: { x: number, y: number }): boolean {
  if (panelElement == null || !panelElement.isConnected) { return false; }
  const r = panelElement.getBoundingClientRect();
  return px.x >= r.left && px.x <= r.right && px.y >= r.top && px.y <= r.bottom;
}


// ---- Persistence --------------------------------------------------------------------------------------------------

interface StoredChatPanelState {
  chatId: Uid | null,
  open: boolean,
}

const storageKey = (userId: Uid) => `infumap.chatPanel.${userId}`;

/**
 * Restores the panel as this user left it in this browser. The draft is not kept: it is per tab, like the other
 * composers' drafts. Called when the signed-in user changes, so another account never sees the panel of the last.
 */
export function restoreChatPanelState(userId: Uid | null): void {
  if (userId == restoredForUserId) { return; }
  restoredForUserId = userId;
  resetDraft();
  let stored: Partial<StoredChatPanelState> = {};
  if (userId != null) {
    try { stored = JSON.parse(localStorage.getItem(storageKey(userId)) ?? "{}"); } catch { stored = {}; }
  }
  setActiveChatId(typeof stored.chatId == "string" ? stored.chatId : null);
  setPanelOpen(stored.open == true);
  setUnseenAnswer(false);
}

function saveChatPanelState(): void {
  if (restoredForUserId == null) { return; }
  const state: StoredChatPanelState = { chatId: activeChatId(), open: panelOpen() };
  try { localStorage.setItem(storageKey(restoredForUserId), JSON.stringify(state)); } catch { /* storage full or off */ }
}


// ---- The pinned chat ----------------------------------------------------------------------------------------------

/**
 * The pinned chat, while it is still a chat in the Queries page. Kept chats (`.chat` items) and research runs are not;
 * the panel then offers a new chat. A chat started in the panel is New Query until its first answer, and is shown.
 */
export function chatPanelChatItem(store: StoreContextModel): QueryItem | null {
  store.touchToolbarDependency();
  store.history.currentPageVeid();
  revision();
  const id = activeChatId();
  const item = id == null ? null : itemState.get(id);
  if (item == null || !isQueryItem(item)) { return null; }
  const queryItem = asQueryItem(item);
  if (!isLiveQueryChat(store, queryItem) || isQueryResearchRun(queryItem)) { return null; }
  return queryItem;
}

/** The text of a "You" turn in a chat's page, and how many attachments it had. Null for any other root. */
export function userTurnText(rootId: Uid): { text: string, attachmentCount: number } | null {
  const root = itemState.get(rootId);
  if (root == null || !isComposite(root) || asCompositeItem(root).title != "You") { return null; }
  let text = "";
  let attachmentCount = 0;
  for (const childId of asCompositeItem(root).computed_children) {
    const child = itemState.get(childId);
    if (child != null && isNote(child)) { text = asNoteItem(child).title; } else { attachmentCount++; }
  }
  return { text, attachmentCount };
}

/**
 * The panel's chat's title. A new chat's title is set by the server and reaches this tab later; until then its first
 * message names it, as the server will.
 */
export function chatPanelChatTitle(store: StoreContextModel): string {
  const item = chatPanelChatItem(store);
  if (item == null) { return ""; }
  const title = item.title.trim();
  if (title != "") { return title; }
  for (const rootId of getQueryRuntime(store, item).chat.rootItemIds) {
    const line = userTurnText(rootId)?.text.split("\n").find(line => line.trim() != "")?.trim();
    if (line != null) { return line; }
  }
  return "Chat";
}

/**
 * Whether a chat can be pinned: a chat in the Queries page, not a research run. An earlier chat is one whatever is
 * loaded of it; New Query is one once it has a message.
 */
export function canPinChat(store: StoreContextModel, queryItem: QueryItem): boolean {
  return isLiveQueryChat(store, queryItem) && !isQueryResearchRun(queryItem) &&
    (queryItem.pinnedTo != PinnedTo.Top || queryChatHasContent(store, queryItem));
}

/**
 * Pins this chat and shows the panel, focused to type, when the user is on a page where it is drawn. The draft stays:
 * it was written for whatever chat comes next.
 */
export function pinChat(store: StoreContextModel, queryItem: QueryItem): void {
  if (activeChatId() != queryItem.id) { setUnseenAnswer(false); }
  setActiveChatId(queryItem.id);
  setPanelOpen(true);
  setFocusRequest(focusRequest() + 1);
  saveChatPanelState();
  void ensureQueryChatLoaded(store, queryItem);
}

/** Unpins the chat, which stays where it is in the Queries page, and hides the panel. The draft stays. */
export function unpinChat(): void {
  setActiveChatId(null);
  setUnseenAnswer(false);
  setPanelOpen(false);
  saveChatPanelState();
}

/**
 * Earlier chats to pin, in the Queries page's order (newest first unless the user reordered them), without the
 * pinned one. More is the number left out, which "All chats in Queries" leads to.
 */
export function recentChatsToPin(store: StoreContextModel): { chats: Array<QueryItem>, more: number } {
  const user = store.user.getUserMaybe();
  store.touchToolbarDependency();
  revision();
  if (user == null) { return { chats: [], more: 0 }; }
  const queriesPage = itemState.get(user.queriesPageId);
  if (queriesPage == null || !isPage(queriesPage)) { return { chats: [], more: 0 }; }
  const chats: Array<QueryItem> = [];
  for (const childId of asPageItem(queriesPage).computed_children) {
    const child = itemState.get(childId);
    if (child == null || !isQueryItem(child) || child.id == activeChatId()) { continue; }
    const queryItem = asQueryItem(child);
    if (queryItem.pinnedTo != PinnedTo.Top && canPinChat(store, queryItem)) { chats.push(queryItem); }
  }
  return { chats: chats.slice(0, RECENT_CHATS_SHOWN), more: Math.max(0, chats.length - RECENT_CHATS_SHOWN) };
}

/** Loads the Queries page for the chooser, which lists its chats, and redraws once they are there. */
export async function loadChatsToPin(store: StoreContextModel): Promise<void> {
  await preloadQueries(store);
  setRevision(revision() + 1);
}

/**
 * New Query as it is in the Queries page, before its first message: the setup a chat started in the panel gets. Null
 * when Queries is not loaded yet.
 */
export function newQueryItemMaybe(store: StoreContextModel): QueryItem | null {
  const user = store.user.getUserMaybe();
  revision();
  if (user == null) { return null; }
  const queriesPage = itemState.get(user.queriesPageId);
  if (queriesPage == null || !isPage(queriesPage)) { return null; }
  for (const childId of asPageItem(queriesPage).computed_children) {
    const child = itemState.get(childId);
    if (child != null && isQueryItem(child) && child.pinnedTo == PinnedTo.Top) {
      return queryChatHasContent(store, asQueryItem(child)) ? null : asQueryItem(child);
    }
  }
  return null;
}

/** What the toolbar shows about the pinned chat while the panel may be hidden. */
export type PinnedChatStatus = "approval" | "running" | "unseen" | null;

export function pinnedChatStatus(store: StoreContextModel): PinnedChatStatus {
  const item = chatPanelChatItem(store);
  if (item == null) { return null; }
  const streaming = chatStreamingStateForQuery(item.id);
  if ((streaming?.pendingApprovals?.length ?? 0) > 0) { return "approval"; }
  const runtime = getQueryRuntime(store, item).chat;
  if (runtime.requestId != null || runtime.runningElsewhere) { return "running"; }
  return unseenAnswer() ? "unseen" : null;
}

/**
 * Told by the panel whether it is on screen, and when a response of its chat ends: one that ends while the panel is
 * not on screen is marked unseen in the toolbar until the panel is shown.
 */
export function setChatPanelVisible(visible: boolean): void {
  setPanelVisible(visible);
  if (visible) { setUnseenAnswer(false); }
}

export function noteChatPanelResponseEnded(): void {
  if (!panelVisible()) { setUnseenAnswer(true); }
}

export function openChatPanel(focus: boolean = true): void {
  setPanelOpen(true);
  if (focus) { setFocusRequest(focusRequest() + 1); }
  saveChatPanelState();
}

export function closeChatPanel(): void {
  setPanelOpen(false);
  saveChatPanelState();
}

export function toggleChatPanel(): void {
  if (panelOpen()) { closeChatPanel(); } else { openChatPanel(); }
}

/**
 * Unpins the chat, which stays where it is in the Queries page, and leaves the panel shown with an empty composer: the
 * next message starts a new chat, which is pinned.
 */
export function startNewChatInPanel(): void {
  setActiveChatId(null);
  setUnseenAnswer(false);
  openChatPanel();
}

/**
 * Loads the Queries page if the panel's chat is not loaded yet, as after a reload on another page, then drops the chat
 * if it is gone (kept as a `.chat` item, deleted), so the panel and the toolbar stop naming it.
 */
export async function ensureChatPanelChatLoaded(store: StoreContextModel): Promise<void> {
  const user = store.user.getUserMaybe();
  const id = activeChatId();
  if (user == null || id == null || itemState.get(id) != null) { return; }
  await preloadQueries(store);
  if (store.user.getUserMaybe()?.userId != user.userId || activeChatId() != id) { return; }
  if (itemState.get(id) != null) {
    setRevision(revision() + 1);
    return;
  }
  // Only once Queries is known to be loaded: before that, every chat looks missing. A failed load leaves it be.
  const queriesPage = itemState.get(user.queriesPageId);
  if (queriesPage != null && isPage(queriesPage) && asPageItem(queriesPage).childrenLoaded) {
    setActiveChatId(null);
    saveChatPanelState();
  }
}

/** Opens the panel's chat in the Queries page, where the whole conversation and its setup are. */
export async function openChatPanelChatInQueries(store: StoreContextModel): Promise<void> {
  const user = store.user.getUserMaybe();
  const queryItem = chatPanelChatItem(store);
  if (user == null) { return; }
  await navigateToQueries(store);
  if (queryItem == null) { return; }
  store.perItem.setSelectedListPageItem(
    { itemId: user.queriesPageId, linkIdMaybe: null },
    { itemId: queryItem.id, linkIdMaybe: null },
  );
  arrangeNow(store, "chat-panel-open-in-queries");
}


// ---- Attaching what the user is looking at -----------------------------------------------------------------------

/** The page the user is looking at: a page in a popup, else the innermost page titled in the toolbar. */
function currentPageId(store: StoreContextModel): Uid | null {
  const popup = store.history.currentPopupSpec();
  if (popup != null) {
    const item = itemState.get(popup.actualVeid.itemId);
    if (item != null && isPage(item)) { return item.id; }
  }
  const titled = store.topTitledPages.get();
  if (titled.length > 0) { return VeFns.veidFromPath(titled[titled.length - 1]).itemId; }
  return store.history.currentPageVeid()?.itemId ?? null;
}

/** The item a placement shows: a link's target, as a dropped link is attached as what it links to. */
function shownItemId(id: Uid): Uid {
  const item = itemState.get(id);
  return item != null && isLink(item) ? asLinkItem(item).linkTo : id;
}

/**
 * What the panel's attach menu offers: the page the user is on and the items selected in it. Without a selection, the
 * focused item stands in for one, as it is what toolbar actions act on.
 */
export function chatPanelAttachTargets(store: StoreContextModel): { pageId: Uid | null, selectedIds: Array<Uid> } {
  const pageId = currentPageId(store);
  let selected = store.overlay.selectedVeids.get().map(veid => veid.itemId);
  if (selected.length == 0) {
    const focusPath = store.history.getFocusPathMaybe();
    const focusVeid = focusPath == null ? null : VeFns.veidFromPath(focusPath);
    // Focus on a page the user is in, rather than on an item in it, is not a selection.
    const pagesIn = new Set([pageId, store.history.currentPageVeid()?.itemId,
      ...store.topTitledPages.get().map(path => VeFns.veidFromPath(path).itemId)]);
    if (focusVeid != null && itemState.get(focusVeid.itemId) != null && !pagesIn.has(focusVeid.itemId)) {
      selected = [focusVeid.itemId];
    }
  }
  return { pageId, selectedIds: [...new Set(selected.map(shownItemId))] };
}


// ---- Draft --------------------------------------------------------------------------------------------------------

function resetDraft(): void {
  draftGeneration++;
  setDraftText("");
  setDraftAttachments([]);
  setPendingAttachments(0);
  setAttachmentError(null);
}

const attachmentLimitReached = () => draftAttachments().length + pendingAttachments() >= CHAT_ATTACHMENTS_MAX_COUNT;

export function removeChatPanelAttachment(attachment: ChatDraftAttachment): void {
  setDraftAttachments(draftAttachments().filter(a => a.id != attachment.id));
  setAttachmentError(null);
}

export function clearChatPanelAttachmentError(): void {
  setAttachmentError(null);
}

/** Attaches long pasted text as the chat composer does, or says in the panel why it could not. */
export function attachChatPanelPastedText(text: string): void {
  const attachment = pastedTextAttachment(draftAttachments(), text);
  if (typeof attachment == "string") {
    setAttachmentError(attachment);
    return;
  }
  setDraftAttachments([...draftAttachments(), attachment]);
}

/**
 * Attaches items to the draft, in order, as pasting their IDs into a chat composer does: their text is read now and
 * sent with the message. Opens the panel, so a drop or paste is seen to land.
 */
export function attachItemsToChatPanel(store: StoreContextModel, itemIds: Array<Uid>): void {
  const userId = store.user.getUserMaybe()?.userId;
  if (userId == null || itemIds.length == 0) { return; }
  // A drop leaves the keyboard where it was; a paste was already in the panel.
  openChatPanel(false);
  if (pendingAttachments() == 0) { setAttachmentError(null); }
  const generation = draftGeneration;
  for (const itemId of itemIds) {
    if (attachmentLimitReached()) {
      setAttachmentError(ATTACHMENT_LIMIT_MESSAGE);
      return;
    }
    setPendingAttachments(count => count + 1);
    // In order, and Enter waits for them: a message must not go without an attachment the user saw being added.
    attachmentQueue = attachmentQueue.then(async () => {
      const isCurrent = () => generation == draftGeneration && userId == store.user.getUserMaybe()?.userId;
      const attachment = isCurrent() ? await pastedItemAttachment(itemId, userId) : null;
      if (generation != draftGeneration) { return; }
      setPendingAttachments(count => count - 1);
      if (attachment == null || !isCurrent()) { return; }
      if (typeof attachment == "string") {
        setAttachmentError(attachment);
      } else {
        setDraftAttachments([...draftAttachments(), attachment]);
      }
    });
  }
}


// ---- Sending ------------------------------------------------------------------------------------------------------

/**
 * New Query, ready to start a chat from the panel with the setup chosen there (the default profile unless changed).
 * Starting it makes it an earlier chat, as starting it in the Queries page does, and the panel keeps showing it.
 */
async function newQueryForPanel(store: StoreContextModel): Promise<QueryItem | null> {
  const user = store.user.getUserMaybe();
  if (user == null) { return null; }
  const queryItemId = await ensureQueryItemUnderQueries(store, user.queriesPageId);
  const item = queryItemId == null ? null : itemState.get(queryItemId);
  if (item == null || !isQueryItem(item)) { return null; }
  const queryItem = asQueryItem(item);
  await ensureQueryConfigurationReady(store, queryItem);
  clearQueryChat(store, queryItem);
  ensureTemporaryQueryChatPage(store, queryItem);
  setQueryMode(store, queryItem, "chat");
  return queryItem;
}

/**
 * Sends the draft to the panel's chat, or starts a new chat with it. The draft is cleared as it goes and given back if
 * the message is not recorded, as in the chat view.
 */
export async function submitChatPanelMessage(store: StoreContextModel): Promise<void> {
  const text = draftText().trim();
  const attachments = draftAttachments();
  if ((text == "" && attachments.length == 0) || pendingAttachments() > 0 || starting()) { return; }
  let queryItem = chatPanelChatItem(store);
  if (queryItem == null) {
    setStarting(true);
    try {
      queryItem = await newQueryForPanel(store);
    } finally {
      setStarting(false);
    }
    if (queryItem == null) {
      setAttachmentError("Could not start a chat. Try again, or start it from the Queries page.");
      return;
    }
    setActiveChatId(queryItem.id);
    saveChatPanelState();
  }

  const accountId = store.user.getUserMaybe()?.userId;
  draftGeneration++;
  setDraftText("");
  setDraftAttachments([]);
  setAttachmentError(null);
  const recorded = await submitQueryChatMessage(store, queryItem, text, false, attachments, []);
  if (!recorded && accountId == store.user.getUserMaybe()?.userId &&
    draftText() == "" && draftAttachments().length == 0) {
    setDraftText(text);
    setDraftAttachments(attachments);
  }
}

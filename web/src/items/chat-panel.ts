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
 * Pinned and shown are the same: hiding the panel, from the toolbar's chat button or the panel's close button, unpins
 * the chat, which stays in the Queries page. Showing it again starts with a new chat. An earlier version kept the pin
 * while hidden, so the panel needed an unpin control and the toolbar had to name the hidden chat and say how it was
 * doing; making hiding the same as unpinning replaced all of that.
 *
 * Each message names the page it was sent from (`sentFromPageId`), unless that is the Queries page: with the chat open
 * on a page, the user asks about it and expects the model to know which page they mean, even after removing the page
 * chip. An earlier version sent the page and selection with every message and was dropped, before the panel had been
 * used much: it was a second context channel, and the model could not read a page outside the chat's scope. Use showed
 * the page is needed, so it is back as a field of the user's turn, separate from attachments, and it lets the chat read
 * and change that page whatever its scope, so the scope no longer gets in the way. The selection is not sent.
 *
 * The page's contents are a separate matter: offered as an attachment of the next message (the implicit page chip),
 * which the user can remove to send the message without them. Other items are dropped or pasted on the panel. An
 * attach menu (this page, or the selection) was replaced by the implicit chip: it was a step for the common case, and
 * drops already cover the selection.
 *
 * Its state is here, not in the component, so the draft and the pinned chat survive navigation, and the toolbar
 * button and item drops can reach it.
 */

import { createSignal } from "solid-js";
import { VeFns } from "../layout/visual-element";
import { ensureQueryItemUnderQueries, navigateToQueries, preloadQueries, showQueryEntry } from "../layout/navigation";
import { ATTACHMENT_LIMIT_MESSAGE, createChatDraft } from "./chat-draft";
import { selectedDraftSkills, updateDraftSkillSelection } from "./query-skill";
import { PinnedTo } from "./base/item";
import { itemState } from "../store/ItemState";
import type { StoreContextModel } from "../store/StoreProvider";
import type { Uid } from "../util/uid";
import {
  clearQueryChat, ensureQueryChatLoaded, ensureTemporaryQueryChatPage, isLiveQueryChat,
  isQueryChatSentFromNote, queryChatHasContent, submitQueryChatMessage,
} from "./chat";
import {
  CHAT_ATTACHMENTS_MAX_COUNT, ChatDraftAttachment, pastedItemAttachment, pastedTextAttachment,
} from "./chat-attachment";
import { chatAttachedItemIds } from "./chat-context";
import { asPageItem, isPage } from "./page-item";
import { asQueryItem, getQueryMode, getQueryRuntime, isQueryItem, isQueryResearchRun, setQueryMode, type QueryItem } from "./query-item";
import { asCompositeItem, isComposite } from "./composite-item";
import { asNoteItem, isNote } from "./note-item";
import { ensureQueryConfigurationReady } from "./query-configuration-state";

/** How many recent chats the panel's chooser lists before "All chats in Queries". */
const RECENT_CHATS_SHOWN = 8;

const panelDraft = createChatDraft();
const {
  text: draftText, setText: setDraftText, attachments: draftAttachments, setAttachments: setDraftAttachments,
  pending: pendingAttachments, setPending: setPendingAttachments, error: attachmentError, setError: setAttachmentError,
} = panelDraft;
// Only an explicit expansion shares the draft. Visiting Queries via Search must never attach the current page.
const [expanded, setExpanded] = createSignal<{ queryId: Uid, pageId: Uid | null } | null>(null);

const [activeChatId, setActiveChatId] = createSignal<Uid | null>(null);
const [panelOpen, setPanelOpen] = createSignal(false);
/** The page whose implicit chip the user removed, until they go to another page. */
const [dismissedPageId, setDismissedPageId] = createSignal<Uid | null>(null);
const [starting, setStarting] = createSignal(false);
/** Bumped when the user opens the panel to type in it. Not when it reappears after leaving Queries: taking the
 *  keyboard then would stop the page's keys working. */
const [focusRequest, setFocusRequest] = createSignal(0);
let panelElement: HTMLElement | null = null;
/** Item state is not reactive: bumped when something the panel reads from it has changed, such as Queries loading. */
const [revision, setRevision] = createSignal(0);
let restoredForUserId: Uid | null = null;

export {
  activeChatId as chatPanelActiveChatId,
  panelOpen as chatPanelOpen,
  draftText as chatPanelDraftText,
  draftAttachments as chatPanelDraftAttachments,
  pendingAttachments as chatPanelPendingAttachments,
  attachmentError as chatPanelAttachmentError,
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
  panelDraft.reset();
  setExpanded(null);
  setDismissedPageId(null);
  let stored: Partial<StoredChatPanelState> = {};
  if (userId != null) {
    try { stored = JSON.parse(localStorage.getItem(storageKey(userId)) ?? "{}"); } catch { stored = {}; }
  }
  setPanelOpen(stored.open == true);
  setActiveChatId(stored.open == true && typeof stored.chatId == "string" ? stored.chatId : null);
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
    if (child == null || isQueryChatSentFromNote(child.id)) { continue; }
    if (isNote(child)) { text = asNoteItem(child).title; } else { attachmentCount++; }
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
  setActiveChatId(queryItem.id);
  setPanelOpen(true);
  setFocusRequest(focusRequest() + 1);
  saveChatPanelState();
  void ensureQueryChatLoaded(store, queryItem);
}

/** Unpins the chat, which stays where it is in the Queries page, and hides the panel: the same as hiding it. */
export function unpinChat(): void {
  closeChatPanel();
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

export function openChatPanel(focus: boolean = true): void {
  setPanelOpen(true);
  if (focus) { setFocusRequest(focusRequest() + 1); }
  saveChatPanelState();
}

/**
 * Hides the panel and unpins its chat, which stays in the Queries page, along with a response still running in it.
 * The draft stays, so an accidental toggle loses no typing; it goes to the new chat the panel shows next.
 */
export function closeChatPanel(): void {
  setActiveChatId(null);
  setPanelOpen(false);
  saveChatPanelState();
}

/**
 * Unpins the chat, which stays in the Queries page, and leaves the panel shown, empty: the next message starts a new
 * chat. Offered in the chooser beside the recent chats; the panel has no separate new-chat button, as toggling the
 * panel also starts one.
 */
export function startNewChatInPanel(): void {
  setActiveChatId(null);
  openChatPanel();
}

export function toggleChatPanel(): void {
  if (panelOpen()) { closeChatPanel(); } else { openChatPanel(); }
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

/** On Queries itself the shortcut returns the keyboard to the current conversation. */
export async function openFullChat(store: StoreContextModel): Promise<void> {
  const user = store.user.getUserMaybe();
  if (user == null) { return; }
  const page = store.history.currentPageVeid();
  if (page?.itemId == user.queriesPageId && store.history.currentPopupSpec() == null) {
    const item = itemState.get(store.perItem.getSelectedListPageItem(page).itemId);
    if (item != null && isQueryItem(item) && !isQueryResearchRun(item) && getQueryRuntime(store, item).chat.research == null &&
        getQueryMode(store, item) != "search") {
      store.overlay.autoFocusChatInput.set(true);
      return;
    }
  } else if (panelOpen() && !store.smallScreenMode()) {
    await openChatPanelChatInQueries(store);
    return;
  }
  await navigateToQueries(store, true, id => {
    // Discarding search results normally keeps the search terms. A direct chat shortcut starts a fresh message.
    if (getQueryMode(store, id) == "search") { store.perItem.setSearchQuery(id, ""); }
    store.general.setQueryInputMode("chat");
  });
}

/** Select the target before mounting the composer, so New Query never takes focus on the way to an earlier chat. */
export async function openChatPanelChatInQueries(store: StoreContextModel): Promise<void> {
  const user = store.user.getUserMaybe();
  if (user == null) { return; }
  const onQueries = store.history.currentPageVeid()?.itemId == user.queriesPageId;
  const pageId = sentFromPage(store);
  if (activeChatId() != null && chatPanelChatItem(store) == null) {
    const request = store.history.beginNavigationRequest();
    await ensureChatPanelChatLoaded(store);
    if (!store.history.isNavigationRequestCurrent(request) || store.user.getUserMaybe()?.userId != user.userId) { return; }
  }
  const item = chatPanelChatItem(store);
  if (item != null) {
    if (!onQueries) { setExpanded({ queryId: item.id, pageId }); }
    showQueryEntry(store, user.queriesPageId, item.id, false);
    return;
  }
  await navigateToQueries(store, true, id => {
    store.general.setQueryInputMode("chat");
    setExpanded({ queryId: id, pageId });
  });
}

export function expandedChatDraft(queryId: Uid) {
  return expanded()?.queryId == queryId ? panelDraft : null;
}

/** A new chat started after expanding should still be the panel's chat on Back. */
export function startExpandedChat(queryId: Uid): void {
  if (expanded()?.queryId != queryId || !panelOpen()) { return; }
  setActiveChatId(queryId);
  saveChatPanelState();
}

export function expandedChatPageId(queryId: Uid): Uid | null {
  const current = expanded();
  return current?.queryId == queryId ? current.pageId : null;
}

export function clearExpandedChatPage(queryId: Uid): void {
  setExpanded(current => current?.queryId == queryId ? { queryId, pageId: null } : current);
}

// ---- The implicit page ---------------------------------------------------------------------------------------------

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

/**
 * The page the implicit chip offers: the one the user is on, sent with the next message unless they remove the chip.
 * Not the Queries page, and not a page the chat already has: its text is in the chat, and sending it again would
 * repeat it. A change made to the page since is not looked for: the chat keeps the copy it was given. Null when there
 * is nothing to offer.
 */
export function chatPanelImplicitPageId(store: StoreContextModel): Uid | null {
  const user = store.user.getUserMaybe();
  const current = expanded();
  const pageId = current == null ? currentPageId(store) : current.pageId;
  if (user == null || pageId == null || pageId == user.queriesPageId || pageId == dismissedPageId()) { return null; }
  if (draftAttachments().some(attachment => attachment.itemId == pageId)) { return null; }
  const chat = chatPanelChatItem(store);
  if (chat != null && chatAttachedItemIds(store, chat).has(pageId)) { return null; }
  return pageId;
}

/** The page a message sent now is sent from, named in it as context: the page the user is on, unless that is Queries. */
function sentFromPage(store: StoreContextModel): Uid | null {
  const pageId = currentPageId(store);
  return pageId == null || pageId == store.user.getUserMaybe()?.queriesPageId ? null : pageId;
}

/** Removes the implicit chip, until the user goes to another page: coming back offers the page again. */
export function dismissChatPanelImplicitPage(store: StoreContextModel): void {
  setDismissedPageId(expanded()?.pageId ?? currentPageId(store));
}

/** Called as the user moves between pages, to end a removal of the implicit chip once they leave its page. */
export function noteChatPanelPage(store: StoreContextModel): void {
  const page = store.history.currentPageVeid();
  if (page != null && page.itemId == store.user.getUserMaybe()?.queriesPageId) {
    // A different row can fill New Query with its own draft, for example via Run again.
    const selected = store.perItem.getSelectedListPageItem(page);
    setExpanded(current => current?.queryId == selected.itemId ? current : null);
    return;
  }
  setExpanded(null);
  const dismissed = dismissedPageId();
  if (dismissed != null && dismissed != currentPageId(store)) { setDismissedPageId(null); }
}


// ---- Draft --------------------------------------------------------------------------------------------------------

export function setChatPanelDraftText(text: string, caret: number): void {
  panelDraft.setSkills(skills => updateDraftSkillSelection(skills, text, caret));
  setDraftText(text);
}

export function removeChatPanelAttachment(attachment: ChatDraftAttachment): void {
  setDraftAttachments(draftAttachments().filter(a => a.id != attachment.id));
  setAttachmentError(null);
}

export function clearChatPanelAttachmentError(): void {
  setAttachmentError(null);
}

/** Attaches long pasted text as the chat composer does, or says in the panel why it could not. */
export function attachChatPanelPastedText(text: string): void {
  if (panelDraft.atLimit()) { setAttachmentError(ATTACHMENT_LIMIT_MESSAGE); return; }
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
  panelDraft.attachItems(store, itemIds);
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
 * The implicit page's attachment, read now: null when there is none, false when the message should not be sent, the
 * page being unreadable or the draft gone. Its text is read on sending rather than as the user moves, which would
 * read every page they pass. While it is read the draft counts as attaching, so it can't be sent twice.
 */
export async function readImplicitPage(store: StoreContextModel): Promise<ChatDraftAttachment | null | false> {
  const pageId = chatPanelImplicitPageId(store);
  const userId = store.user.getUserMaybe()?.userId;
  if (pageId == null || userId == null) { return null; }
  if (draftAttachments().length >= CHAT_ATTACHMENTS_MAX_COUNT) {
    setAttachmentError(`${ATTACHMENT_LIMIT_MESSAGE} Remove this page or another attachment.`);
    return false;
  }
  const generation = panelDraft.generation();
  setPendingAttachments(count => count + 1);
  const page = await pastedItemAttachment(pageId, userId);
  if (generation != panelDraft.generation()) { return false; }
  setPendingAttachments(count => count - 1);
  if (dismissedPageId() == pageId) { return false; }
  if (typeof page == "string") {
    setAttachmentError(`${page} Remove the page to send without it.`);
    return false;
  }
  return page;
}

/**
 * Sends the draft to the panel's chat, or starts a new chat with it, with the implicit page first. The draft is
 * cleared as it goes and given back if the message is not recorded, as in the chat view. The implicit page alone is
 * not a message: it goes with what the user wrote or attached.
 */
export async function submitChatPanelMessage(store: StoreContextModel): Promise<void> {
  if ((draftText().trim() == "" && draftAttachments().length == 0) || pendingAttachments() > 0 || starting()) { return; }
  // Where the user is when they press Send, before anything is awaited: moving on while the page is read must not
  // change the page the message was sent from.
  const sentFromPageId = sentFromPage(store);
  const page = await readImplicitPage(store);
  if (page === false) { return; }
  const text = draftText().trim();
  const ownAttachments = draftAttachments();
  if (text == "" && ownAttachments.length == 0) { return; }
  const attachments = page == null ? ownAttachments : [page, ...ownAttachments];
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
  const skills = updateDraftSkillSelection(panelDraft.skills(), text);
  const expansionAtSend = expanded();
  panelDraft.reset();
  const recorded = await submitQueryChatMessage(store, queryItem, text, false, attachments, selectedDraftSkills(skills), sentFromPageId);
  // An expansion during streaming can have a different page and a new draft of its own.
  if (recorded && expansionAtSend != null && expansionAtSend == expanded()) { clearExpandedChatPage(queryItem.id); }
  // The implicit page is not given back as an attachment: it is offered again, as the page the user is on.
  if (!recorded && accountId == store.user.getUserMaybe()?.userId &&
    draftText() == "" && draftAttachments().length == 0) {
    setDraftText(text);
    panelDraft.setSkills(skills);
    setDraftAttachments(ownAttachments);
  }
}

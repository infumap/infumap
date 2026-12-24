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
 * The panel shares a transcript and setup with the full chat. It stays on the page where it was opened unless
 * pinned. A pinned panel can collect attachments across pages even before the user starts a chat.
 *
 * Each message names the page it was sent from (`sentFromPageId`), unless that is the Chats page: with the chat open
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
import { initiateLoadItemMaybe } from "../layout/load";
import { VeFns } from "../layout/visual-element";
import { ensureQueryItemUnderQueries, navigateToQueries, preloadQueries, showQueryEntry } from "../layout/navigation";
import { ATTACHMENT_LIMIT_MESSAGE, createChatDraft } from "./chat-draft";
import { createChatPanelState } from "./chat-panel-state";
import { selectedDraftSkills, updateDraftSkillSelection } from "./query-skill";
import { PinnedTo } from "./base/item";
import { itemState } from "../store/ItemState";
import type { StoreContextModel } from "../store/StoreProvider";
import { SOLO_ITEM_HOLDER_PAGE_UID, type Uid } from "../util/uid";
import {
  ensureQueryChatLoaded, prepareNewChat, canContinueQueryChat,
  queryChatHasContent, submitQueryChatMessage,
} from "./chat";
import {
  CHAT_ATTACHMENTS_MAX_COUNT, ChatDraftAttachment, pastedItemAttachment, pastedTextAttachment,
} from "./chat-attachment";
import { chatAttachedItemIds } from "./chat-context";
import { asPageItem, isPage } from "./page-item";
import { asQueryItem, isQueryItem, openQueryAsRoot, type QueryItem } from "./query-item";
import { getChatRuntime } from "./chat-runtime";
import { ensureQueryConfigurationReady } from "./query-configuration-state";

/** How many recent chats the panel's chooser lists before "All chats". */
const RECENT_CHATS_SHOWN = 8;

export const panelDraft = createChatDraft();
const {
  text: draftText, setText: setDraftText, attachments: draftAttachments, setAttachments: setDraftAttachments,
  pending: pendingAttachments, setPending: setPendingAttachments, error: attachmentError, setError: setAttachmentError,
} = panelDraft;
// Only an explicit expansion shares the draft. Opening Chats with its shortcut must never attach the current page.
const [expanded, setExpanded] = createSignal<{ queryId: Uid, pageId: Uid | null } | null>(null);

const panel = createChatPanelState();
const { chatId: activeChatId, isOpen: panelOpen, pinned: chatPanelPinned, close: closeChatPanel } = panel;
/** The page whose implicit chip the user removed, until they go to another page. */
const [dismissedPageId, setDismissedPageId] = createSignal<Uid | null>(null);
const [starting, setStarting] = createSignal(false);
/** Bumped when the user opens the panel to type in it. Not when it reappears after leaving Chats: taking the
 *  keyboard then would stop the page's keys working. */
const [focusRequest, setFocusRequest] = createSignal(0);
let panelElement: HTMLElement | null = null;
/** Item state is not reactive: bumped when something the panel reads from it has changed, such as Chats loading. */
const [revision, setRevision] = createSignal(0);
let restoredForUserId: Uid | null = null;

export {
  activeChatId as chatPanelActiveChatId,
  chatPanelPinned, closeChatPanel,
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


/** Drafts and pins belong to the signed-in user in this tab. */
export function restoreChatPanelState(userId: Uid | null): void {
  if (userId == restoredForUserId) { return; }
  restoredForUserId = userId;
  panel.reset(userId);
  panelDraft.reset();
  setExpanded(null);
  setDismissedPageId(null);
}

// ---- The selected chat ---------------------------------------------------------------------------------------------

export function chatPanelChatItem(store: StoreContextModel): QueryItem | null {
  store.touchToolbarDependency();
  store.history.currentPageVeid();
  revision();
  const id = activeChatId();
  const item = id == null ? null : itemState.get(id);
  if (item == null || !isQueryItem(item)) { return null; }
  const queryItem = asQueryItem(item);
  if (!canContinueQueryChat(store, queryItem)) { return null; }
  return queryItem;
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
  const { rootItemIds, userTurns } = getChatRuntime(store, item).transcript;
  for (const rootId of rootItemIds) {
    const line = userTurns[rootId]?.text.split("\n").find(line => line.trim() != "")?.trim();
    if (line != null) { return line; }
  }
  return "Chat";
}

/**
 * Earlier chats can always be pinned. New Chat can be pinned once it has a message.
 */
export function canPinChat(store: StoreContextModel, queryItem: QueryItem): boolean {
  return canContinueQueryChat(store, queryItem) &&
    (queryItem.pinnedTo != PinnedTo.Top || queryChatHasContent(store, queryItem));
}

/** Choosing from the panel keeps its pin setting. The explicit pin in the full chat opens a pinned panel. */
export async function showChatInPanel(store: StoreContextModel, queryItem: QueryItem, pin = false): Promise<void> {
  if (pin) { panel.pin(queryItem.id); } else { panel.select(queryItem.id); }
  setFocusRequest(n => n + 1);
  await ensureQueryChatLoaded(store, queryItem);
  if (activeChatId() != queryItem.id) { return; }
  const { rootItemIds, userTurns } = getChatRuntime(store, queryItem).transcript;
  const pageId = userTurns[rootItemIds[0]]?.sourcePageId;
  panel.remember(pageId == null ? null : { chatId: queryItem.id, pageId });
}

export function toggleChatPanelPin(store: StoreContextModel): void {
  panel.togglePin(currentPageId(store));
}

/** The most recent chats in the Chats page's order, excluding the selected one. */
export function recentPanelChats(store: StoreContextModel): { chats: Array<QueryItem>, more: number } {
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

/** Loads the Chats page for the chooser, which lists its chats, and redraws once they are there. */
export async function loadPanelChats(store: StoreContextModel): Promise<void> {
  await preloadQueries(store);
  setRevision(revision() + 1);
}

/**
 * New Chat as it is in the Chats page, before its first message: the setup a chat started in the panel gets. Null
 * when Chats is not loaded yet.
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

export function openChatPanel(store: StoreContextModel, focus: boolean = true): void {
  panel.open(currentPageId(store));
  if (focus) { setFocusRequest(n => n + 1); }
}

/** An explicit New Chat takes precedence over resuming the previous chat on this page. */
export function startNewChatInPanel(): void {
  panel.newChat();
  setFocusRequest(n => n + 1);
}

export function toggleChatPanel(store: StoreContextModel): void {
  if (panelOpen()) { closeChatPanel(); } else { openChatPanel(store); }
}

/** A remembered chat can live on any page. After a reload, fetch just that item by its stable ID. */
export async function ensureChatPanelChatLoaded(store: StoreContextModel): Promise<void> {
  const user = store.user.getUserMaybe();
  const id = activeChatId();
  if (user == null || id == null) { return; }
  if (itemState.get(id) == null) { await initiateLoadItemMaybe(store, id); }
  if (store.user.getUserMaybe()?.userId != user.userId || activeChatId() != id) { return; }
  if (chatPanelChatItem(store) == null) { panel.newChat(); }
  setRevision(revision() + 1);
}

/** Select the target before mounting the composer, so New Chat never takes focus on the way to an earlier chat. */
export async function expandChatPanelChat(store: StoreContextModel): Promise<void> {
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
    if (item.parentId == user.queriesPageId) {
      showQueryEntry(store, user.queriesPageId, item.id);
    } else {
      openQueryAsRoot(store, item);
    }
    return;
  }
  await navigateToQueries(store, id => {
    setExpanded({ queryId: id, pageId });
  });
}

export function expandedChatDraft(queryId: Uid) {
  return expanded()?.queryId == queryId ? panelDraft : null;
}

/** The first send fixes the page used for resuming, even if later turns come from other pages. */
export function startWorkspaceChat(queryId: Uid, pageId: Uid | null): void {
  if (expanded()?.queryId == queryId) { panel.startChat(queryId, pageId); }
  else { panel.remember(null); }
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
  // The single-item holder exists only in the browser and cannot be sent as page context.
  if (store.history.currentPageVeid()?.itemId == SOLO_ITEM_HOLDER_PAGE_UID) { return null; }
  const titled = store.topTitledPages.get();
  if (titled.length > 0) { return VeFns.veidFromPath(titled[titled.length - 1]).itemId; }
  return store.history.currentPageVeid()?.itemId ?? null;
}

/**
 * The page the implicit chip offers: the one the user is on, sent with the next message unless they remove the chip.
 * Not the Chats page, and not a page the chat already has: its text is in the chat, and sending it again would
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

/** The page a message sent now is sent from, named in it as context: the page the user is on, unless that is Chats. */
function sentFromPage(store: StoreContextModel): Uid | null {
  const pageId = currentPageId(store);
  return pageId == null || pageId == store.user.getUserMaybe()?.queriesPageId ? null : pageId;
}

/** Removes the implicit chip, until the user goes to another page: coming back offers the page again. */
export function dismissChatPanelImplicitPage(store: StoreContextModel): void {
  setDismissedPageId(expanded()?.pageId ?? currentPageId(store));
}

/** Expanding is a round trip to the full chat. Back should show the same panel on its original page. */
export function noteChatPanelPage(store: StoreContextModel): void {
  const page = store.history.currentPageVeid();
  if (page?.itemId == SOLO_ITEM_HOLDER_PAGE_UID && store.history.currentRootItemId() == expanded()?.queryId) { return; }
  if (page != null && page.itemId == store.user.getUserMaybe()?.queriesPageId) {
    // A different row can fill New Chat with its own draft, for example via Run again.
    const selected = store.perItem.getSelectedListPageItem(page);
    setExpanded(current => current?.queryId == selected.itemId ? current : null);
    if (expanded() != null) { return; }
  } else {
    setExpanded(null);
  }
  const pageId = currentPageId(store);
  // History changes before the layout publishes the new toolbar titles. Wait for both when returning from Chats.
  if (panelOpen() && !chatPanelPinned()) {
    queueMicrotask(() => { if (expanded() == null) { panel.changePage(currentPageId(store)); } });
  }
  const dismissed = dismissedPageId();
  if (dismissed != null && dismissed != pageId) { setDismissedPageId(null); }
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
  openChatPanel(store, false);
  panelDraft.attachItems(store, itemIds);
}


// ---- Sending ------------------------------------------------------------------------------------------------------

/**
 * New Chat, ready to start a chat from the panel with the setup chosen there (the default profile unless changed).
 * Starting it makes it an earlier chat, as starting it in the Chats page does, and the panel keeps showing it.
 */
async function newQueryForPanel(store: StoreContextModel): Promise<QueryItem | null> {
  const user = store.user.getUserMaybe();
  if (user == null) { return null; }
  const queryItemId = await ensureQueryItemUnderQueries(store, user.queriesPageId);
  const item = queryItemId == null ? null : itemState.get(queryItemId);
  if (item == null || !isQueryItem(item)) { return null; }
  const queryItem = asQueryItem(item);
  await ensureQueryConfigurationReady(store, queryItem);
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
  // A page change or right-click can close the panel while the attachment loads. Keep both the destination
  // and the source from when Send was pressed, or a follow-up could start a different conversation.
  let queryItem = chatPanelChatItem(store);
  if (activeChatId() != null && queryItem == null) { return; }
  const accountId = store.user.getUserMaybe()?.userId;
  const sentFromPageId = sentFromPage(store);
  const text = draftText().trim();
  const ownAttachments = draftAttachments();
  const draftChanged = () => accountId != store.user.getUserMaybe()?.userId ||
    draftText().trim() != text || draftAttachments() != ownAttachments;
  const page = await readImplicitPage(store);
  if (page === false || draftChanged()) { return; }
  const attachments = page == null ? ownAttachments : [page, ...ownAttachments];
  if (queryItem == null) {
    setStarting(true);
    try {
      queryItem = await newQueryForPanel(store);
    } finally {
      setStarting(false);
    }
    if (draftChanged()) { return; }
    if (queryItem == null) {
      setAttachmentError("Could not start a chat. Try again, or start it from the Chats page.");
      return;
    }
    prepareNewChat(store, queryItem);
    panel.startChat(queryItem.id, sentFromPageId);
  }

  const skills = updateDraftSkillSelection(panelDraft.skills(), text);
  const expansionAtSend = expanded();
  panelDraft.reset();
  const recorded = await submitQueryChatMessage(store, queryItem, text, attachments, selectedDraftSkills(skills), sentFromPageId);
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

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

import { Component, For, Show, createEffect, createSignal, on, onCleanup } from "solid-js";
import { Z_INDEX_GLOBAL_POPUP } from "../constants";
import { MOUSE_RIGHT } from "../input/mouse_down";
import {
  cancelQueryChatRequest, chatStreamingStateForQuery, ensureQueryChatLoaded, queryChatHasContent,
  queryChatUsesInfumapData, refreshQueryChatRunningElsewhere,
} from "../items/chat";
import { pastedChatItemId, pastedTextIsAttachment } from "../items/chat-attachment";
import {
  attachChatPanelPastedText, attachItemsToChatPanel, chatPanelActiveChatId, chatPanelAttachTargets,
  chatPanelAttachmentError, chatPanelChatItem, chatPanelChatTitle, chatPanelDraftAttachments, chatPanelDraftText,
  chatPanelFocusRequest, chatPanelOpen, chatPanelPendingAttachments, chatPanelStarting, clearChatPanelAttachmentError,
  closeChatPanel, ensureChatPanelChatLoaded, loadChatsToPin, newQueryItemMaybe, openChatPanelChatInQueries, pinChat, recentChatsToPin,
  removeChatPanelAttachment, restoreChatPanelState, setChatPanelDraftText, setChatPanelElement, startNewChatInPanel,
  submitChatPanelMessage,
  userTurnText,
} from "../items/chat-panel";
import { navigateToQueries } from "../layout/navigation";
import { asNoteItem, isNote } from "../items/note-item";
import { getQueryRuntime, type QueryItem } from "../items/query-item";
import { queryConfigurationSummary } from "../items/query-configuration-labels";
import {
  appliedSavedProfile, applyQueryProfile, ensureQueryConfigurationReady, isQueryConfigurationModified,
  queryConfigurationChangeBlockedReason,
} from "../items/query-configuration-state";
import type { QueryProfile } from "../items/query-configuration";
import { itemState } from "../store/ItemState";
import { useStore } from "../store/StoreProvider";
import type { Uid } from "../util/uid";
import { ChatPanelMarkdown } from "./items/ChatPanelMarkdown";
import { QueryChatActivityRounds, queryChatActivityIsRunning } from "./items/QueryChatActivity";
import { QueryPickerPopover } from "./items/QueryPickerPopover";
import { QueryModelPicker } from "./items/QueryModelPicker";
import { QueryScopePicker } from "./items/QueryScopePicker";
import { QueryToolsPicker } from "./items/QueryToolsPicker";
import {
  FLOATING_DIALOG_SURFACE_CLASS, MENU_ITEM_DISABLED_CLASS, MENU_SEPARATOR_CLASS, dialogIconButtonClass, menuItemClass,
} from "./library/dialogStyle";

const PANEL_WIDTH_PX = 420;
const PANEL_MARGIN_PX = 12;
const COMPOSER_MAX_HEIGHT_PX = 132;

/** A page's or item's title for a menu. */
function itemTitle(id: Uid): string {
  const title = (itemState.get(id) as { title?: string } | undefined)?.title?.trim() ?? "";
  return title == "" ? "Untitled" : title;
}

const chatTitle = (queryItem: QueryItem) => queryItem.title.trim() == "" ? "Untitled chat" : queryItem.title.trim();

/** The icon-only look of a QueryPickerPopover button among the panel's icon buttons. */
const ICON_POPOVER_APPEARANCE = {
  class: `${dialogIconButtonClass()} border-transparent disabled:cursor-default disabled:opacity-50`,
  style: "",
};

/**
 * The chat panel, which shows the pinned chat: its latest exchange and a composer, over the bottom right of the window
 * on every page but Queries, where the chat is shown whole. It shows only the latest exchange, not the conversation: a whole chat is
 * the size of a page, and the panel has to leave the page usable. "Open in Queries" goes to the rest.
 *
 * It floats over the page rather than taking space from it, because the page's layout depends on the window size and
 * would rearrange every time the panel opened. Its close button and the toolbar's chat button both hide it, and
 * hiding it unpins the chat.
 */
export const ChatPanel: Component = () => {
  const store = useStore();
  let textarea: HTMLTextAreaElement | undefined;
  let scrollBody: HTMLDivElement | undefined;
  const [dropHover, setDropHover] = createSignal(false);
  const [activityOpen, setActivityOpen] = createSignal(false);

  createEffect(() => restoreChatPanelState(store.user.getUserMaybe()?.userId ?? null));

  const user = () => store.user.getUserMaybe();
  const onQueriesPage = () => {
    const u = user();
    return u != null && store.history.currentPageVeid()?.itemId == u.queriesPageId;
  };
  const visible = () => chatPanelOpen() && user() != null && !store.smallScreenMode() && !onQueriesPage();

  const chatItem = () => chatPanelChatItem(store);
  const chat = () => { const item = chatItem(); return item == null ? null : getQueryRuntime(store, item).chat; };
  const streaming = () => { const item = chatItem(); return item == null ? null : chatStreamingStateForQuery(item.id); };
  const running = () => {
    const state = streaming();
    return state != null && queryChatActivityIsRunning(state.phase);
  };
  const busy = () => running() || chat()?.requestId != null || chat()?.runningElsewhere == true ||
    chat()?.loadState == "loading" || chatPanelStarting();

  // A chat started here gets New Query's setup, which is shown in the composer until the first message.
  const newQuery = () => chatItem() == null ? newQueryItemMaybe(store) : null;
  createEffect(() => {
    if (visible() && chatItem() == null && newQuery() == null) { void loadChatsToPin(store); }
  });
  createEffect(() => {
    const item = newQuery();
    if (visible() && item != null && !getQueryRuntime(store, item).configurationInitialized) {
      void ensureQueryConfigurationReady(store, item).catch(() => { /* the chip stays empty until it loads */ });
    }
  });

  // After a reload on another page the Queries page, which holds the chat, may not be loaded yet.
  createEffect(() => {
    if (user() != null && chatPanelActiveChatId() != null && chatItem() == null) { void ensureChatPanelChatLoaded(store); }
  });

  createEffect(() => {
    const item = chatItem();
    if (visible() && item != null && chat()?.loadState == "unloaded") { void ensureQueryChatLoaded(store, item); }
  });

  // As in the chat view: a response running in another tab is followed by polling until it ends.
  createEffect(() => {
    const item = chatItem();
    const state = chat();
    if (item == null || state == null || !state.runningElsewhere || state.requestId != null) { return; }
    let refreshing = false;
    const interval = window.setInterval(() => {
      if (refreshing) { return; }
      refreshing = true;
      void refreshQueryChatRunningElsewhere(store, item).finally(() => { refreshing = false; });
    }, 2000);
    onCleanup(() => window.clearInterval(interval));
  });

  /** The latest exchange: the last message, then its answer, the response running, or how it ended. */
  const latest = () => {
    const state = chat();
    if (state == null) { return null; }
    const roots = state.rootItemIds;
    let prompt: { text: string, attachmentCount: number } | null = null;
    let promptIndex = -1;
    for (let i = roots.length - 1; i >= 0; --i) {
      prompt = userTurnText(roots[i]);
      if (prompt != null) { promptIndex = i; break; }
    }
    const lastRoot = roots[roots.length - 1];
    const outcomeId = lastRoot != null && state.outcomeRootIds.includes(lastRoot) && roots.length - 1 > promptIndex
      ? lastRoot : null;
    const outcome = outcomeId == null ? null : itemState.get(outcomeId);
    const activities = state.completedActivities;
    const lastActivity = activities[activities.length - 1] ?? null;
    // The answer belongs to the latest message only if it came after it.
    const answered = lastActivity != null && promptIndex >= 0 &&
      roots.slice(promptIndex + 1).some(id => lastActivity.assistantRootIds.includes(id));
    return {
      prompt,
      answer: answered && !running() ? lastActivity!.assistantText : null,
      outcome: outcome != null && isNote(outcome) ? asNoteItem(outcome).title : null,
    };
  };

  // Keep the newest text in view as it streams in, as the chat view does.
  createEffect(() => {
    streaming()?.answerPreview;
    latest()?.answer;
    if (scrollBody != null) { scrollBody.scrollTop = scrollBody.scrollHeight; }
  });

  const resizeTextarea = () => {
    if (textarea == null) { return; }
    textarea.style.height = "auto";
    textarea.style.height = `${Math.min(textarea.scrollHeight, COMPOSER_MAX_HEIGHT_PX)}px`;
  };
  createEffect(() => { chatPanelDraftText(); queueMicrotask(resizeTextarea); });
  createEffect(on(chatPanelFocusRequest, () => queueMicrotask(() => textarea?.focus()), { defer: true }));

  // The page's keys go to the focused element, and a click on the page does not take focus from a text box: without
  // this, typing after clicking an item would go on into the composer.
  const blurOnOutsidePress = (ev: MouseEvent) => {
    if (textarea != null && document.activeElement == textarea && ev.target instanceof Node &&
      !textarea.closest("[role='dialog']")?.contains(ev.target)) {
      textarea.blur();
    }
  };
  window.addEventListener("mousedown", blurOnOutsidePress, true);
  onCleanup(() => window.removeEventListener("mousedown", blurOnOutsidePress, true));

  const send = () => {
    if (busy()) { return; }
    void submitChatPanelMessage(store);
  };

  const keyDown = (ev: KeyboardEvent) => {
    if (ev.isComposing) { return; }
    if (ev.key == "Enter" && !ev.shiftKey && !ev.altKey && !ev.ctrlKey && !ev.metaKey) {
      ev.preventDefault();
      send();
      return;
    }
    if (ev.key == "Escape") {
      ev.preventDefault();
      textarea?.blur();
    }
  };

  const paste = (ev: ClipboardEvent) => {
    const text = ev.clipboardData?.getData("text/plain") ?? "";
    const itemId = pastedChatItemId(text);
    if (itemId != null) {
      ev.preventDefault();
      attachItemsToChatPanel(store, [itemId]);
      return;
    }
    if (pastedTextIsAttachment(text)) {
      ev.preventDefault();
      attachChatPanelPastedText(text);
    }
  };

  // Clicks in the panel are the panel's, not the page's: they must not start a selection or drag on the page under
  // it. Right click still goes back, as it does everywhere, and a drag of an item from the page ends here, which is
  // how an item is attached.
  const stopMouse = (ev: MouseEvent) => {
    if (ev.button == MOUSE_RIGHT) { return; }
    if (ev.type == "mouseup" && store.anItemIsMoving.get()) { return; }
    ev.stopPropagation();
  };

  const headerTitle = () => chatItem() == null ? "New chat" : chatPanelChatTitle(store);
  const dropping = () => store.anItemIsMoving.get() && dropHover();

  const recent = () => recentChatsToPin(store);
  const goToQueries = () => void navigateToQueries(store);

  /** One of the recent chats, as a menu entry that pins it. */
  const recentChatEntry = (queryItem: QueryItem, close?: () => void) =>
    <button type="button" class={`${menuItemClass()} flex items-center gap-1.5`}
      title={`Pin ${chatTitle(queryItem)}`}
      onClick={() => { close?.(); pinChat(store, queryItem); }}>
      <i class="far fa-comment w-[14px] shrink-0 text-center text-[12px] text-neutral-500" aria-hidden="true" />
      <span class="min-w-0 truncate">{chatTitle(queryItem)}</span>
    </button>;

  const allChatsEntry = (close?: () => void) =>
    <button type="button" class={`${menuItemClass()} flex items-center gap-1.5`}
      onClick={() => { close?.(); goToQueries(); }}>
      <i class="bi-arrow-right w-[14px] shrink-0 text-center text-[12px] text-neutral-500" aria-hidden="true" />
      <span class="min-w-0 truncate">
        All chats in Queries{recent().more > 0 ? ` (${recent().more} more)` : ""}
      </span>
    </button>;

  // The setup a chat started here gets: New Query's, as the profile chips in the Queries page set it.
  const newQuerySetupLabel = (item: QueryItem) => {
    const applied = getQueryRuntime(store, item).appliedProfile;
    if (applied == null) { return "Custom setup"; }
    const name = appliedSavedProfile(store, item)?.name ?? applied.name;
    return isQueryConfigurationModified(store, item) ? `${name} · modified` : name;
  };
  const newQuerySetupTitle = (item: QueryItem) =>
    `A new chat starts with New Query's setup: ${queryConfigurationSummary(store, getQueryRuntime(store, item).configuration)}. ` +
    "It is fixed by the first message.";
  const profiles = () => store.general.queryProfiles.collection()?.profiles ?? [];
  const applyProfile = (item: QueryItem, profile: QueryProfile, close: () => void) => {
    if (queryConfigurationChangeBlockedReason(store, item) != null) { return; }
    applyQueryProfile(store, item, profile);
    close();
  };

  const attachTargets = () => chatPanelAttachTargets(store);

  /** The query whose setup the panel's pickers change: the panel's chat, or New Query for a chat not started yet. */
  const setupItem = () => chatItem() ?? newQuery();
  const setupDisabled = () => {
    const item = setupItem();
    return item == null || busy() || queryConfigurationChangeBlockedReason(store, item) != null;
  };
  const setupNote = () => chatItem() != null && queryChatHasContent(store, chatItem()!)
    ? "Changes apply from your next message." : null;

  const headerButton = (icon: string, title: string, onClick: () => void) =>
    <button type="button" class={`${dialogIconButtonClass()} border-transparent`} title={title} aria-label={title}
      onClick={onClick}>
      <i class={`${icon} text-[13px]`} aria-hidden="true" />
    </button>;

  return (
    <Show when={visible()}>
      {/* cursor-default: the page sets its hover cursor on the body, which the panel would otherwise inherit. */}
      <div ref={el => { setChatPanelElement(el); onCleanup(() => setChatPanelElement(null)); }}
        class={`${FLOATING_DIALOG_SURFACE_CLASS} fixed flex cursor-default flex-col overflow-hidden print:hidden ` +
          (dropping() ? "outline outline-2 outline-focus" : "")}
        style={`right: ${PANEL_MARGIN_PX}px; bottom: ${PANEL_MARGIN_PX}px; width: ${PANEL_WIDTH_PX}px; ` +
          `max-height: calc(100vh - ${store.topToolbarHeightPx() + PANEL_MARGIN_PX * 2}px); ` +
          `z-index: ${Z_INDEX_GLOBAL_POPUP + 1};`}
        role="dialog" aria-label="Chat panel"
        onMouseDown={stopMouse} onMouseUp={stopMouse} onDblClick={ev => ev.stopPropagation()}
        onMouseEnter={() => setDropHover(true)} onMouseLeave={() => setDropHover(false)}>

        <div class="flex h-[32px] shrink-0 items-center gap-1 border-b border-chrome-line pl-1 pr-1">
          {/* The title chooses the chat: a new one or a recent one. */}
          <div class="flex min-w-0 grow">
            <QueryPickerPopover width={300} ariaLabel="Choose the pinned chat"
              title={chatItem() == null ? "Pin a recent chat" : `${headerTitle()}: start a new chat or pin another`}
              buttonAppearance={{
                class: "flex h-[24px] min-w-0 max-w-full cursor-pointer items-center gap-1.5 rounded-control px-1 text-neutral-800 hover:bg-control-hover",
                style: "",
              }}
              onOpen={() => void loadChatsToPin(store)}
              label={<>
                <i class={`${chatItem() == null ? "bi-chat-dots" : "bi-pin-angle-fill"} shrink-0 text-[12px] text-neutral-600`}
                  aria-hidden="true" />
                <span class="min-w-0 truncate text-[13px] font-medium">{headerTitle()}</span>
                <i class="bi-chevron-down shrink-0 text-[10px] text-neutral-500" aria-hidden="true" />
              </>}>
              {close => <div class="min-h-0 overflow-y-auto p-[3px]" role="menu">
                <Show when={chatItem() != null}>
                  <button type="button" class={`${menuItemClass()} flex items-center gap-1.5`}
                    onClick={() => { close(); startNewChatInPanel(); }}>
                    <i class="bi-plus-lg w-[14px] shrink-0 text-center text-[12px] text-neutral-500" aria-hidden="true" />
                    <span>New chat</span>
                  </button>
                  <div class={MENU_SEPARATOR_CLASS} />
                </Show>
                <For each={recent().chats} fallback={<div class={MENU_ITEM_DISABLED_CLASS}>No other chats</div>}>
                  {queryItem => recentChatEntry(queryItem, close)}
                </For>
                {allChatsEntry(close)}
              </div>}
            </QueryPickerPopover>
          </div>
          <Show when={chatItem() != null}>
            {headerButton("bi-box-arrow-up-right", "Open the whole chat in Queries", () => void openChatPanelChatInQueries(store))}
          </Show>
          {/* The same as the toolbar's chat button: hiding unpins the chat, which stays in the Queries page. */}
          {headerButton("bi-x-lg", "Close. The chat stays in the Queries page.", closeChatPanel)}
        </div>

        {/* The dragged item is drawn under the panel, so the panel says what a drop will do. */}
        <Show when={dropping()}>
          <div class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center bg-white/85 text-[13px] font-medium text-neutral-700">
            <i class="bi-paperclip mr-1" aria-hidden="true" />Drop to attach to the message
          </div>
        </Show>

        <div ref={scrollBody} class="min-h-0 grow overflow-y-auto px-3 py-2">
          <Show when={chatItem() != null} fallback={
            <div class="text-[12px] leading-[17px] text-neutral-500">
              A message here starts a new chat, pinned so it stays with you as you move between pages. Drag items here,
              or paste their links, to attach them.
              <Show when={recent().chats.length > 0}>
                <div class="mb-0.5 mt-2 text-neutral-600">Or pin a recent chat:</div>
                <div class="-mx-[3px]">
                  <For each={recent().chats}>{queryItem => recentChatEntry(queryItem)}</For>
                  {allChatsEntry()}
                </div>
              </Show>
            </div>
          }>
            <Show when={chat()?.loadState == "loading"}>
              <div class="text-[12px] text-neutral-500">Loading…</div>
            </Show>
            <Show when={latest()?.prompt}>{prompt =>
              <div class="mb-2 rounded-control bg-neutral-50 px-2 py-1 text-[12px] leading-[17px] text-neutral-600">
                <div class="line-clamp-3 whitespace-pre-wrap" style="overflow-wrap: anywhere;">{prompt().text}</div>
                <Show when={prompt().attachmentCount > 0}>
                  <div class="text-neutral-400">
                    {prompt().attachmentCount} attachment{prompt().attachmentCount == 1 ? "" : "s"}
                  </div>
                </Show>
              </div>
            }</Show>
            <Show when={running() && streaming()}>{state =>
              <>
                <div class="mb-1 flex items-center gap-1.5 text-[12px] text-neutral-500">
                  <i class="bi-arrow-repeat animate-spin" aria-hidden="true" />
                  <span class="min-w-0 grow truncate">{state().statusText || "Responding…"}</span>
                  <button type="button" class="cursor-pointer text-[12px] text-blue-700 hover:underline"
                    onClick={() => setActivityOpen(!activityOpen())}>
                    {activityOpen() ? "Hide activity" : "Activity"}
                  </button>
                </div>
                {/* Tool approvals are asked for in the activity, so it opens by itself when one is waiting. */}
                <Show when={activityOpen() || (state().pendingApprovals?.length ?? 0) > 0}>
                  <div class="mb-2 rounded-control border border-chrome-line p-2 text-[12px]">
                    <QueryChatActivityRounds rounds={() => state().rounds} running={running}
                      errorMessage={() => state().errorMessage} requestId={() => state().requestId}
                      pendingApprovals={() => state().pendingApprovals} />
                  </div>
                </Show>
                <Show when={state().answerPreview.trim() != ""}>
                  <ChatPanelMarkdown text={state().answerPreview} />
                </Show>
              </>
            }</Show>
            <Show when={!running() && chat()?.runningElsewhere}>
              <div class="text-[12px] text-neutral-500">A response is running in another window or tab.</div>
            </Show>
            <Show when={latest()?.answer}>{answer => <ChatPanelMarkdown text={answer()} />}</Show>
            <Show when={!running() && latest()?.outcome}>{outcome =>
              <div class="text-[12px] text-neutral-500">{outcome()}</div>
            }</Show>
          </Show>
        </div>

        <div class="shrink-0 border-t border-chrome-line px-2 pb-2 pt-1.5">
          <Show when={chatPanelDraftAttachments().length > 0 || chatPanelPendingAttachments() > 0}>
            <div class="mb-1.5 flex flex-wrap gap-1">
              <For each={chatPanelDraftAttachments()}>{attachment =>
                <span class="inline-flex max-w-[180px] items-center gap-1 rounded-control border border-control-border bg-white px-1.5 text-[12px] leading-[20px]">
                  <i class="bi-file-earmark-text text-neutral-500" aria-hidden="true" />
                  <span class="min-w-0 truncate" title={attachment.title}>{attachment.title}</span>
                  <button type="button" class="cursor-pointer text-neutral-500 hover:text-neutral-900"
                    title="Remove" aria-label={`Remove ${attachment.title}`}
                    onClick={() => removeChatPanelAttachment(attachment)}>×</button>
                </span>
              }</For>
              <Show when={chatPanelPendingAttachments() > 0}>
                <span class="text-[12px] leading-[22px] text-neutral-500">Attaching…</span>
              </Show>
            </div>
          </Show>
          <Show when={chatPanelAttachmentError()}>{error =>
            <div class="mb-1 flex items-start gap-1 text-[12px] leading-[17px] text-red-700">
              <span class="grow">{error()}</span>
              <button type="button" class="cursor-pointer text-neutral-500" aria-label="Dismiss"
                onClick={clearChatPanelAttachmentError}>×</button>
            </div>
          }</Show>
          <div class="mb-1 flex min-w-0 items-center gap-1">
            <QueryPickerPopover width={280} ariaLabel="Attach" title="Attach this page or the selected items"
              buttonAppearance={ICON_POPOVER_APPEARANCE}
              label={<i class="bi-paperclip text-[13px]" aria-hidden="true" />}>
              {close => <div class="p-[3px]" role="menu">
                <Show when={attachTargets().pageId} fallback={<div class={MENU_ITEM_DISABLED_CLASS}>No page to attach</div>}>
                  {pageId =>
                    <button type="button" class={`${menuItemClass()} flex items-center gap-1.5`}
                      onClick={() => { close(); attachItemsToChatPanel(store, [pageId()]); }}>
                      <i class="bi-file-earmark w-[14px] shrink-0 text-center text-[12px] text-neutral-500" aria-hidden="true" />
                      <span class="min-w-0 truncate">This page: {itemTitle(pageId())}</span>
                    </button>}
                </Show>
                <Show when={attachTargets().selectedIds.length > 0}
                  fallback={<div class={MENU_ITEM_DISABLED_CLASS}>No items selected</div>}>
                  <button type="button" class={`${menuItemClass()} flex items-center gap-1.5`}
                    onClick={() => { close(); attachItemsToChatPanel(store, attachTargets().selectedIds); }}>
                    <i class="bi-check2-square w-[14px] shrink-0 text-center text-[12px] text-neutral-500" aria-hidden="true" />
                    <span class="min-w-0 truncate">
                      {attachTargets().selectedIds.length == 1
                        ? `Selected: ${itemTitle(attachTargets().selectedIds[0])}`
                        : `${attachTargets().selectedIds.length} selected items`}
                    </span>
                  </button>
                </Show>
              </div>}
            </QueryPickerPopover>
            <Show when={newQuery()}>{item =>
              <Show when={getQueryRuntime(store, item()).configurationInitialized}>
                <QueryPickerPopover width={320} ariaLabel="Setup for the new chat" title={newQuerySetupTitle(item())}
                  disabled={queryConfigurationChangeBlockedReason(store, item()) != null}
                  onOpen={() => void store.general.queryProfiles.refresh()}
                  label={<span class="min-w-0 truncate">{newQuerySetupLabel(item())}</span>}>
                  {close => <div class="min-h-0 overflow-y-auto p-[3px]" role="menu">
                    <For each={profiles()} fallback={<div class={MENU_ITEM_DISABLED_CLASS}>No saved profiles</div>}>
                      {profile =>
                        <button type="button"
                          class={`${menuItemClass(getQueryRuntime(store, item()).appliedProfile?.id == profile.id)} block`}
                          onClick={() => applyProfile(item(), profile, close)}>
                          <div class="truncate">{profile.name}</div>
                          <div class="truncate text-[11px] leading-[15px] text-neutral-500">
                            {queryConfigurationSummary(store, profile.configuration)}
                          </div>
                        </button>}
                    </For>
                  </div>}
                </QueryPickerPopover>
              </Show>
            }</Show>
          </div>
          <div class="flex items-end gap-1.5">
            <textarea ref={textarea} rows={1}
              class="min-h-[28px] grow resize-none rounded-control border border-control-border bg-white px-2 py-[4px] text-[13px] leading-[18px] text-black placeholder:text-neutral-400 focus:border-focus focus:outline-1 focus:outline-focus"
              placeholder={chatItem() == null ? "Start a chat…" : "Message…"}
              value={chatPanelDraftText()}
              onInput={ev => setChatPanelDraftText(ev.currentTarget.value)}
              onKeyDown={keyDown}
              onPaste={paste} />
            <Show when={running()} fallback={
              <button type="button" class={dialogIconButtonClass()} style="height: 28px; width: 28px;"
                title="Send (Enter)" aria-label="Send"
                disabled={busy() || chatPanelPendingAttachments() > 0 ||
                  (chatPanelDraftText().trim() == "" && chatPanelDraftAttachments().length == 0)}
                onClick={send}>
                <i class="bi-arrow-up" aria-hidden="true" />
              </button>
            }>
              <button type="button" class={dialogIconButtonClass()} style="height: 28px; width: 28px;"
                title="Stop" aria-label="Stop"
                disabled={streaming()?.cancellationRequested == true}
                onClick={() => { const item = chatItem(); if (item != null) { cancelQueryChatRequest(item.id); } }}>
                <i class="bi-stop-fill" aria-hidden="true" />
              </button>
            </Show>
          </div>
          {/* The chat's scope, model and tools, as under the Queries page's composer. For a new chat they are New
              Query's, which the first message starts. An earlier version sent the user to the Queries page to change
              them, which lost the panel's draft and landed wherever that page was left. */}
          <Show when={setupItem()}>{item =>
            <div class="mt-1 flex min-w-0 items-center justify-end gap-1.5 text-control-text"
              style="font-size: 13px; line-height: 20px;">
              <QueryScopePicker queryItem={item} disabled={setupDisabled} note={setupNote}
                inUse={() => queryChatUsesInfumapData(store, item())} />
              <QueryModelPicker queryItem={item} disabled={setupDisabled} note={setupNote} />
              <QueryToolsPicker queryItem={item} locked={setupDisabled} note={setupNote}
                lockedReason={queryConfigurationChangeBlockedReason(store, item()) ?? "Wait for the current response to finish."} />
            </div>
          }</Show>
        </div>
      </div>
    </Show>
  );
};

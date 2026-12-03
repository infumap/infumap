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
  cancelQueryChatRequest, chatStreamingStateForQuery, ensureQueryChatLoaded, refreshQueryChatRunningElsewhere,
} from "../items/chat";
import { pastedChatItemId, pastedTextIsAttachment } from "../items/chat-attachment";
import {
  attachChatPanelPastedText, attachItemsToChatPanel, chatPanelActiveChatId, chatPanelAttachmentError,
  chatPanelChatItem, chatPanelChatTitle, chatPanelDraftAttachments, chatPanelDraftText, chatPanelFocusRequest, chatPanelLocation, chatPanelOpen,
  chatPanelPendingAttachments, chatPanelSendsLocation, chatPanelStarting, clearChatPanelAttachmentError, closeChatPanel,
  ensureChatPanelChatLoaded, openChatPanelChatInQueries, removeChatPanelAttachment, restoreChatPanelState,
  setChatPanelDraftText, setChatPanelElement, setChatPanelSendsLocation, startNewChatInPanel, submitChatPanelMessage,
  userTurnText,
} from "../items/chat-panel";
import { asNoteItem, isNote } from "../items/note-item";
import { getQueryRuntime } from "../items/query-item";
import { itemState } from "../store/ItemState";
import { useStore } from "../store/StoreProvider";
import { ChatPanelMarkdown } from "./items/ChatPanelMarkdown";
import { QueryChatActivityRounds, queryChatActivityIsRunning } from "./items/QueryChatActivity";
import { FLOATING_DIALOG_SURFACE_CLASS, dialogIconButtonClass } from "./library/dialogStyle";

const PANEL_WIDTH_PX = 420;
const PANEL_MARGIN_PX = 12;
const COMPOSER_MAX_HEIGHT_PX = 132;

/**
 * The chat panel: the latest exchange of one chat and a composer, over the bottom right of the window on every page
 * but Queries, where the chat is shown whole. It shows only the latest exchange, not the conversation: a whole chat is
 * the size of a page, and the panel has to leave the page usable. "Open in Queries" goes to the rest.
 *
 * It floats over the page rather than taking space from it, because the page's layout depends on the window size and
 * would rearrange every time the panel opened. Hidden, it is only the toolbar's chat button.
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
  const location = () => chatPanelLocation(store);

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
    if (!visible() || item == null || state == null || !state.runningElsewhere || state.requestId != null) { return; }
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

  const locationTitle = () => {
    const l = location();
    if (l == null) { return ""; }
    const selected = l.selectedTitles.length == 0 ? "" :
      `\nSelected: ${l.selectedTitles.join(", ")}${l.selectedOmitted > 0 ? ` (and ${l.selectedOmitted} more, not sent)` : ""}`;
    return chatPanelSendsLocation()
      ? `Sent with your message, so the chat knows where you are: ${l.pageTitle}.${selected}\n` +
        "Only titles and links, and only when it changed. Click to stop sending it."
      : "Where you are is not sent. Click to send it with your messages.";
  };

  const headerButton = (icon: string, title: string, onClick: () => void) =>
    <button type="button" class={`${dialogIconButtonClass()} border-transparent`} title={title} aria-label={title}
      onClick={onClick}>
      <i class={`${icon} text-[13px]`} aria-hidden="true" />
    </button>;

  return (
    <Show when={visible()}>
      <div ref={el => { setChatPanelElement(el); onCleanup(() => setChatPanelElement(null)); }}
        class={`${FLOATING_DIALOG_SURFACE_CLASS} fixed flex flex-col overflow-hidden print:hidden ` +
          (dropping() ? "outline outline-2 outline-focus" : "")}
        style={`right: ${PANEL_MARGIN_PX}px; bottom: ${PANEL_MARGIN_PX}px; width: ${PANEL_WIDTH_PX}px; ` +
          `max-height: calc(100vh - ${store.topToolbarHeightPx() + PANEL_MARGIN_PX * 2}px); ` +
          `z-index: ${Z_INDEX_GLOBAL_POPUP + 1};`}
        role="dialog" aria-label="Chat panel"
        onMouseDown={stopMouse} onMouseUp={stopMouse} onDblClick={ev => ev.stopPropagation()}
        onMouseEnter={() => setDropHover(true)} onMouseLeave={() => setDropHover(false)}>

        <div class="flex h-[32px] shrink-0 items-center gap-1 border-b border-chrome-line pl-2 pr-1">
          <i class="bi-chat-dots text-[13px] text-neutral-600" aria-hidden="true" />
          <span class="min-w-0 grow truncate text-[13px] font-medium text-neutral-800" title={headerTitle()}>
            {headerTitle()}
          </span>
          <Show when={chatItem() != null}>
            {headerButton("bi-box-arrow-up-right", "Open the whole chat in Queries", () => void openChatPanelChatInQueries(store))}
            {headerButton("bi-plus-lg", "New chat", startNewChatInPanel)}
          </Show>
          {headerButton("bi-dash-lg", "Hide (the toolbar's chat button shows it again)", closeChatPanel)}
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
              Ask about the page you're on: the chat is told the page and what you have selected. Drag items here, or
              paste their links, to attach them. It stays open as you move between pages.
              <div class="mt-1">The chat starts with New Query's scope, model and tools.</div>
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
          <Show when={location()}>{l =>
            <button type="button"
              class={"mb-1 flex max-w-full cursor-pointer items-center gap-1 rounded-control px-1 text-[12px] leading-[20px] hover:bg-control-hover " +
                (chatPanelSendsLocation() ? "text-neutral-600" : "text-neutral-400 line-through")}
              title={locationTitle()} aria-pressed={chatPanelSendsLocation()}
              onClick={() => setChatPanelSendsLocation(!chatPanelSendsLocation())}>
              <i class="bi-geo-alt shrink-0" aria-hidden="true" />
              <span class="min-w-0 truncate">{l().pageTitle}</span>
              <Show when={l().selectedTitles.length > 0}>
                <span class="shrink-0">· {l().selectedTitles.length + l().selectedOmitted} selected</span>
              </Show>
            </button>
          }</Show>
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
        </div>
      </div>
    </Show>
  );
};

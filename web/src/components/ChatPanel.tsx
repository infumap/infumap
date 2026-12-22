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

import { Component, For, Show, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { Z_INDEX_GLOBAL_POPUP } from "../constants";
import { MOUSE_RIGHT } from "../input/mouse_down";
import {
  cancelQueryChatRequest, chatStreamingStateForQuery, ensureQueryChatLoaded, queryChatHasContent,
  queryChatUsesInfumapData, refreshQueryChatRunningElsewhere,
} from "../items/chat";
import { pastedTextIsAttachment } from "../items/chat-attachment";
import {
  attachChatPanelPastedText, attachItemsToChatPanel, chatPanelActiveChatId, chatPanelAttachmentError,
  chatPanelChatItem, chatPanelChatTitle, chatPanelDraftAttachments, chatPanelDraftText, chatPanelFocusRequest,
  chatPanelImplicitPageId, chatPanelOpen, chatPanelPendingAttachments, chatPanelStarting, clearChatPanelAttachmentError,
  closeChatPanel, ensureChatPanelChatLoaded, loadChatsToPin, newQueryItemMaybe,
  noteChatPanelPage, expandChatPanelChat, pinChat, recentChatsToPin, removeChatPanelAttachment,
  restoreChatPanelState, setChatPanelDraftText, setChatPanelElement, startNewChatInPanel, submitChatPanelMessage,
  userTurnText,
} from "../items/chat-panel";
import { chatContextEntries } from "../items/chat-context";
import { navigateToQueries, pastedItemId } from "../layout/navigation";
import { type QueryItem } from "../items/query-item";
import { getChatRuntime } from "../items/chat-runtime";
import { ensureQueryConfigurationReady, queryConfigurationChangeBlockedReason } from "../items/query-configuration-state";
import { useStore } from "../store/StoreProvider";
import { ChatPageAttachment } from "./items/ChatPageAttachment";
import { ChatContextPicker } from "./items/ChatContextPicker";
import { ChatPanelMarkdown } from "./items/ChatPanelMarkdown";
import { ChatDraftAttachmentButton } from "./items/ChatDraftAttachmentButton";
import { ChatSkillText, chatPromptSkills } from "./items/ChatSkillText";
import { QueryChatActivityRounds, queryChatActivityIsRunning, formatChatActivityElapsed } from "./items/QueryChatActivity";
import { createChatPanelGeometry } from "./chatPanelGeometry";
import { QueryPickerPopover } from "./items/QueryPickerPopover";
import { QueryModelPicker } from "./items/QueryModelPicker";
import { QueryProfilePicker } from "./items/QueryProfilePicker";
import { ChatScopePicker } from "./items/QueryScopePicker";
import { QueryToolsPicker } from "./items/QueryToolsPicker";
import {
  FLOATING_DIALOG_SURFACE_CLASS, MENU_ITEM_DISABLED_CLASS, MENU_SEPARATOR_CLASS, dialogIconButtonClass, menuItemClass,
} from "./library/dialogStyle";

const COMPOSER_MAX_HEIGHT_PX = 132;

const chatTitle = (queryItem: QueryItem) => queryItem.title.trim() == "" ? "Untitled chat" : queryItem.title.trim();

/**
 * The chat panel, which shows the pinned chat: its latest exchange and a composer, over the bottom right of the window
 * on every page but Chats, where the chat is shown whole. It shows only the latest exchange, not the conversation: a whole chat is
 * the size of a page, and the panel has to leave the page usable. "Expand chat" shows the whole conversation.
 *
 * It floats over the page rather than taking space from it, because the page's layout depends on the window size and
 * would rearrange every time the panel opened. Its close button and the toolbar's chat button both hide it, and
 * hiding it unpins the chat.
 */
export const ChatPanel: Component = () => {
  const store = useStore();
  let textarea: HTMLTextAreaElement | undefined;
  let scrollBody: HTMLDivElement | undefined;
  let panelElement: HTMLDivElement | undefined;
  const [dropHover, setDropHover] = createSignal(false);
  const [activityOpen, setActivityOpen] = createSignal(false);

  createEffect(() => restoreChatPanelState(store.user.getUserMaybe()?.userId ?? null));
  createEffect(() => noteChatPanelPage(store));

  const user = () => store.user.getUserMaybe();
  const onQueriesPage = () => {
    const u = user();
    return u != null && store.history.currentPageVeid()?.itemId == u.queriesPageId;
  };
  const visible = () => chatPanelOpen() && user() != null && !store.smallScreenMode() && !onQueriesPage() &&
    (chatPanelActiveChatId() == null || (store.history.currentRootItemId() != chatPanelActiveChatId() &&
      store.history.currentPopupSpec()?.actualVeid.itemId != chatPanelActiveChatId()));

  const chatItem = () => chatPanelChatItem(store);
  const chat = () => { const item = chatItem(); return item == null ? null : getChatRuntime(store, item).transcript; };
  const streaming = () => { const item = chatItem(); return item == null ? null : chatStreamingStateForQuery(item.id); };
  const running = () => {
    const state = streaming();
    return state != null && queryChatActivityIsRunning(state.phase);
  };
  const busy = () => running() || chat()?.requestId != null || chat()?.runningElsewhere == true ||
    chat()?.loadState == "loading" || chatPanelStarting();

  // A chat started here gets New Chat's setup, which is shown in the composer until the first message.
  const newQuery = () => chatItem() == null ? newQueryItemMaybe(store) : null;
  createEffect(() => {
    if (visible() && chatItem() == null && newQuery() == null) { void loadChatsToPin(store); }
  });
  createEffect(() => {
    const item = newQuery();
    if (visible() && item != null && !getChatRuntime(store, item).configurationInitialized) {
      void ensureQueryConfigurationReady(store, item).catch(() => { /* the chip stays empty until it loads */ });
    }
  });

  // After a reload on another page the Chats page, which holds the chat, may not be loaded yet.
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
    const latestActivity = state.turnActivities.at(-1);
    const promptId = promptIndex >= 0 ? roots[promptIndex] : null;
    const requestId = promptId ? state.userTurns[promptId]?.requestId : null;
    const skills = promptId ? chatPromptSkills(store, promptId) : null;
    return { promptId, prompt, skills, activity: latestActivity?.requestId == requestId && !running() ? latestActivity : null };
  };

  const [promptExpanded, setPromptExpanded] = createSignal(false);
  const [promptOverflows, setPromptOverflows] = createSignal(false);
  const observePrompt = (el: HTMLDivElement) => {
    // Two different messages can both measure three lines when clamped. Measure each new one and any panel resize.
    const promptId = createMemo(() => latest()?.promptId);
    createEffect(on(promptId, () => {
      setPromptExpanded(false);
      const observer = new ResizeObserver(() => {
        const overflows = el.scrollHeight > 3 * parseFloat(getComputedStyle(el).lineHeight);
        setPromptOverflows(overflows);
        if (!overflows) { setPromptExpanded(false); }
      });
      observer.observe(el);
      onCleanup(() => observer.disconnect());
    }));
  };
  const canTogglePrompt = () => promptOverflows() && !latest()?.skills;
  const togglePrompt = () => {
    setPromptExpanded(!promptExpanded());
    if (scrollBody) { scrollBody.scrollTop = 0; }
  };

  // Keep the newest text in view unless the user is reading the expanded message.
  createEffect(on([() => streaming()?.answerPreview, () => latest()?.activity?.requestId], () => {
    if (scrollBody && !promptExpanded()) { scrollBody.scrollTop = scrollBody.scrollHeight; }
  }));

  const resizeTextarea = () => {
    if (textarea == null) { return; }
    textarea.style.height = "auto";
    textarea.style.height = `${Math.min(textarea.scrollHeight, COMPOSER_MAX_HEIGHT_PX)}px`;
  };
  createEffect(() => { chatPanelDraftText(); if (visible()) { queueMicrotask(resizeTextarea); } });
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
    const itemId = pastedItemId(text);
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

  const headerTitle = () => chatItem() == null ? "New Chat" : chatPanelChatTitle(store);
  const dropping = () => store.anItemIsMoving.get() && dropHover();

  const recent = () => recentChatsToPin(store);
  const goToQueries = () => void navigateToQueries(store);

  /** One of the recent chats, as a menu entry that pins it. */
  const recentChatEntry = (queryItem: QueryItem, close: () => void) =>
    <button type="button" class={`${menuItemClass()} flex items-center gap-1.5`}
      title={`Pin ${chatTitle(queryItem)}`}
      onClick={() => { close(); pinChat(store, queryItem); }}>
      <i class="far fa-comment w-[14px] shrink-0 text-center text-[12px] text-neutral-500" aria-hidden="true" />
      <span class="min-w-0 truncate">{chatTitle(queryItem)}</span>
    </button>;

  const allChatsEntry = (close: () => void) =>
    <button type="button" class={`${menuItemClass()} flex items-center gap-1.5`}
      onClick={() => { close(); goToQueries(); }}>
      <i class="bi-arrow-right w-[14px] shrink-0 text-center text-[12px] text-neutral-500" aria-hidden="true" />
      <span class="min-w-0 truncate">
        All chats{recent().more > 0 ? ` (${recent().more} more)` : ""}
      </span>
    </button>;

  const implicitPageId = () => chatPanelImplicitPageId(store);
  const hasContext = () => { const item = chatItem(); return item != null && chatContextEntries(store, item).length > 0; };

  /** The query whose setup the panel's pickers change: the panel's chat, or New Chat for a chat not started yet. */
  const setupItem = () => chatItem() ?? newQuery();

  // Moved by its header to any corner, and resized by its edges away from that corner.
  const geometry = createChatPanelGeometry(store, () => panelElement, () => chatItem() != null);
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
      {geometry.gestureOverlay(Z_INDEX_GLOBAL_POPUP + 2)}
      <div ref={el => { panelElement = el; setChatPanelElement(el); onCleanup(() => setChatPanelElement(null)); }}
        class={`${FLOATING_DIALOG_SURFACE_CLASS} fixed flex cursor-default flex-col overflow-hidden print:hidden ` +
          (dropping() ? "outline outline-2 outline-focus" : "")}
        style={`${geometry.style()} z-index: ${Z_INDEX_GLOBAL_POPUP + 1};`}
        role="dialog" aria-label="Chat panel"
        onMouseDown={stopMouse} onMouseUp={stopMouse} onDblClick={ev => ev.stopPropagation()}
        onMouseEnter={() => setDropHover(true)} onMouseLeave={() => setDropHover(false)}>

        {geometry.resizeHandles()}

        {/* Dragging the header, outside its buttons, moves the panel. */}
        <div class="flex h-[32px] shrink-0 items-center gap-1 border-b border-chrome-line pl-1 pr-1"
          onMouseDown={geometry.headerMouseDown}>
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
                    <span>New Chat</span>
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
          {headerButton("bi-box-arrow-up-right", "Expand chat",
            () => void expandChatPanelChat(store))}
          {headerButton("bi-x-lg", "Close and unpin this chat", closeChatPanel)}
        </div>

        {/* The dragged item is drawn under the panel, so the panel says what a drop will do. */}
        <Show when={dropping()}>
          <div class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center bg-white/85 text-[13px] font-medium text-neutral-700">
            <i class="bi-paperclip mr-1" aria-hidden="true" />Drop to attach to the message
          </div>
        </Show>

        {/* With no chat yet there is nothing to show: the composer starts one, and the title's menu pins another. */}
        <Show when={chatItem() != null}>
          <div ref={scrollBody} class="min-h-0 grow overflow-y-auto px-3 py-2">
            <Show when={chat()?.loadState == "loading"}>
              <div class="text-[12px] text-neutral-500">Loading…</div>
            </Show>
            <Show when={latest()?.prompt}>{prompt =>
              <div class="mb-2 rounded-control bg-neutral-50 px-2 py-1 text-[12px] leading-[17px] text-neutral-600">
                <div ref={observePrompt} class="select-text whitespace-pre-wrap wrap-anywhere"
                  classList={{ "line-clamp-3": !latest()?.skills && !promptExpanded(), "cursor-pointer": canTogglePrompt() }}
                  onClick={() => {
                    if (canTogglePrompt() && window.getSelection()?.isCollapsed !== false) { togglePrompt(); }
                  }}>
                  <Show when={latest()?.skills} fallback={prompt().text}>
                    {skills => <ChatSkillText text={prompt().text} skills={skills()} />}
                  </Show>
                </div>
                <Show when={canTogglePrompt()}>
                  <button type="button" class="cursor-pointer text-blue-700 hover:underline"
                    aria-expanded={promptExpanded()} onClick={togglePrompt}>
                    {promptExpanded() ? "Show less" : "Show more"}
                  </button>
                </Show>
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
                    aria-expanded={activityOpen() || (state().pendingApprovals?.length ?? 0) > 0}
                    onClick={() => setActivityOpen(!activityOpen())}>
                    <i class="bi-info-circle mr-1" aria-hidden="true" />{activityOpen() ? "Hide activity" : "Activity"}
                  </button>
                </div>
                {/* Tool approvals are asked for in the activity, so it opens by itself when one is waiting. */}
                <Show when={activityOpen() || (state().pendingApprovals?.length ?? 0) > 0}>
                  <div class="mb-2 rounded-control border border-chrome-line p-2 text-[12px]">
                    <QueryChatActivityRounds rounds={() => state().rounds} running={running}
                      chatTurn={{ queryId: chatItem()!.id, requestId: state().requestId }}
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
            <Show when={latest()?.activity} keyed>{activity => <>
              {activity.assistantText == null
                ? <div class="wrap-anywhere text-[12px] text-neutral-500">{activity.outcome}</div>
                : <ChatPanelMarkdown text={activity.assistantText} />}
              <details class="mt-2 text-[12px] text-neutral-600">
                <summary class="cursor-pointer select-none hover:text-neutral-900">
                  <i class="bi-info-circle mx-1" aria-hidden="true" />
                  Response info{activity.completedAt != null && " · " + formatChatActivityElapsed(activity.startedAt, activity.completedAt)}
                </summary>
                <div class="mt-2">
                  <QueryChatActivityRounds rounds={() => activity.rounds} running={() => false}
                    responseInfo={activity.assistantText == null ? "unsuccessful" : "completed"}
                    chatTurn={{ queryId: chatItem()!.id, requestId: activity.requestId }} />
                </div>
              </details>
            </>}</Show>
          </div>
        </Show>

        {/* With no body, the header's bottom border already separates the composer. */}
        <div class={`shrink-0 border-chrome-line px-2 pb-2 pt-1.5 ${chatItem() != null ? "border-t" : ""}`}>
          {/* What goes with the message: the chat's context so far, the page the user is on, and attachments. The
              Chats page has its context list in the settings row, which is too narrow here. */}
          <Show when={hasContext() || implicitPageId() != null || chatPanelDraftAttachments().length > 0 || chatPanelPendingAttachments() > 0}>
            <div class="mb-1.5 flex flex-wrap items-center gap-1">
              <Show when={chatItem()}>{item => <ChatContextPicker queryItem={item} />}</Show>
              <Show when={implicitPageId()}>{id => <ChatPageAttachment pageId={id()} />}</Show>
              <For each={chatPanelDraftAttachments()}>{attachment =>
                <span class="inline-flex max-w-[180px] items-center gap-1 rounded-control border border-control-border bg-white px-1.5 text-[12px] leading-[20px]">
                  <ChatDraftAttachmentButton attachment={attachment} compact />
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
          <div class="flex items-end gap-1.5">
            <textarea ref={textarea} rows={1}
              class="min-h-[28px] grow resize-none rounded-control border border-control-border bg-white px-2 py-[4px] text-[13px] leading-[18px] text-black placeholder:text-neutral-400 focus:border-focus focus:outline-1 focus:outline-focus"
              placeholder={chatItem() == null ? "Start a chat…" : "Message…"}
              value={chatPanelDraftText()}
              onInput={ev => setChatPanelDraftText(ev.currentTarget.value, ev.currentTarget.selectionStart)}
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
          {/* The chat's profile, scope, model and tools, as under the Chats page's composer, with shorter labels.
              For a new chat they are New Chat's, which the first message starts. An earlier version sent the user
              to the Chats page to change them, which lost the panel's draft and landed wherever that page was
              left. */}
          <Show when={setupItem()}>{item =>
            <div class="mt-1 flex min-w-0 items-center justify-end gap-1.5 text-control-text"
              style="font-size: 13px; line-height: 20px;">
              <div class="mr-auto flex shrink-0"><QueryProfilePicker queryItem={item} disabled={busy} /></div>
              <ChatScopePicker queryItem={item} disabled={setupDisabled} note={setupNote} compact
                inUse={() => queryChatUsesInfumapData(store, item())} />
              <QueryModelPicker queryItem={item} disabled={setupDisabled} note={setupNote} compact />
              <QueryToolsPicker queryItem={item} locked={setupDisabled} note={setupNote} compact
                lockedReason={queryConfigurationChangeBlockedReason(store, item()) ?? "Wait for the current response to finish."} />
            </div>
          }</Show>
        </div>
      </div>
    </Show>
  );
};

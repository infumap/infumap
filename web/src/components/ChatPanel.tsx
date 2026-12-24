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
import { shouldOpenNativeTextContextMenu } from "../input/native_text_context_menu";
import {
  cancelQueryChatRequest, chatSteerBlockedReason, chatStreamingStateForQuery, ensureQueryChatLoaded, queryChatHasContent, steerQueryChat,
  queryChatUsesInfumapData, refreshQueryChatRunningElsewhere,
} from "../items/chat";
import { pastedTextIsAttachment } from "../items/chat-attachment";
import {
  attachChatPanelPastedText, attachItemsToChatPanel, chatPanelActiveChatId, chatPanelAttachmentError,
  chatPanelChatItem, chatPanelChatTitle, chatPanelDraftAttachments, chatPanelDraftText, chatPanelFocusRequest,
  chatPanelImplicitPageId, chatPanelOpen, chatPanelPendingAttachments, chatPanelStarting, clearChatPanelAttachmentError,
  chatPanelPinned, closeChatPanel, ensureChatPanelChatLoaded, loadPanelChats, newQueryItemMaybe,
  noteChatPanelPage, expandChatPanelChat, panelDraft, showChatInPanel, recentPanelChats, removeChatPanelAttachment,
  restoreChatPanelState, setChatPanelDraftText, setChatPanelElement, startNewChatInPanel, submitChatPanelMessage,
  toggleChatPanelPin,
} from "../items/chat-panel";
import { chatContextEntries } from "../items/chat-context";
import { navigateToQueries, pastedItemId } from "../layout/navigation";
import { CHAT_ICON_CLASS, type QueryItem } from "../items/query-item";
import { getChatRuntime } from "../items/chat-runtime";
import { ensureQueryConfigurationReady, queryConfigurationChangeBlockedReason } from "../items/query-configuration-state";
import { useStore } from "../store/StoreProvider";
import { ChatPageAttachment } from "./items/ChatPageAttachment";
import { ChatContextPicker } from "./items/ChatContextPicker";
import { ChatPanelTranscript } from "./items/ChatPanelTranscript";
import { ChatDraftAttachmentButton } from "./items/ChatDraftAttachmentButton";
import { queryChatActivityIsRunning } from "./items/QueryChatActivity";
import { createChatPanelGeometry } from "./chatPanelGeometry";
import { QueryPickerPopover } from "./items/QueryPickerPopover";
import { QueryModelPicker } from "./items/QueryModelPicker";
import { QueryProfilePicker } from "./items/QueryProfilePicker";
import { ChatScopePicker } from "./items/QueryScopePicker";
import { QueryToolsPicker } from "./items/QueryToolsPicker";
import {
  FLOATING_DIALOG_SURFACE_CLASS, MENU_ITEM_DISABLED_CLASS, MENU_SEPARATOR_CLASS, dialogButtonClass, dialogIconButtonClass, menuItemClass,
} from "./library/dialogStyle";

const COMPOSER_MAX_HEIGHT_PX = 132;

const chatTitle = (queryItem: QueryItem) => queryItem.title.trim() == "" ? "Untitled chat" : queryItem.title.trim();

/**
 * The conversation and composer float over the current page except on Chats or while the same chat is open.
 *
 * It floats over the page rather than taking space from it, because the page's layout depends on the window size and
 * would rearrange every time the panel opened. Its close button and the toolbar's chat button both hide it, and
 * hiding it unpins the chat.
 */
export const ChatPanel: Component = () => {
  const store = useStore();
  let textarea: HTMLTextAreaElement | undefined;
  let panelElement: HTMLDivElement | undefined;
  const [dropHover, setDropHover] = createSignal(false);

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
  const busy = () => (chatPanelActiveChatId() != null && chatItem() == null) || running() ||
    chat()?.requestId != null || chat()?.runningElsewhere == true || chat()?.loadState == "loading" || chatPanelStarting();

  // A chat started here gets New Chat's setup, which is shown in the composer until the first message.
  const newQuery = () => chatPanelActiveChatId() == null ? newQueryItemMaybe(store) : null;
  createEffect(() => {
    if (visible() && chatPanelActiveChatId() == null && newQuery() == null) { void loadPanelChats(store); }
  });
  createEffect(() => {
    const item = newQuery();
    if (visible() && item != null && !getChatRuntime(store, item).configurationInitialized) {
      void ensureQueryConfigurationReady(store, item).catch(() => { /* the chip stays empty until it loads */ });
    }
  });

  // The shortcut can resume a chat before its containing page has loaded.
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

  const resizeTextarea = () => {
    if (textarea == null) { return; }
    textarea.style.height = "auto";
    textarea.style.height = `${Math.min(textarea.scrollHeight, COMPOSER_MAX_HEIGHT_PX)}px`;
  };
  createEffect(() => { chatPanelDraftText(); if (visible()) { queueMicrotask(resizeTextarea); } });
  createEffect(on(chatPanelFocusRequest, () => queueMicrotask(() => textarea?.focus()), { defer: true }));

  const capturePress = (ev: MouseEvent) => {
    if (!visible() || !(ev.target instanceof Node)) { return; }
    // Picker buttons stop propagation. Catch Back before it reaches them, leaving their open menus (portalled
    // outside the main view) and the native editing menu to handle their own right clicks.
    if (ev.button == MOUSE_RIGHT && !chatPanelPinned() && document.getElementById("main")?.contains(ev.target) &&
        !shouldOpenNativeTextContextMenu(store, ev)) {
      ev.stopPropagation();
      ev.preventDefault();
      closeChatPanel();
      return;
    }
    // Clicking a page item doesn't take focus from a text box. Give the page its keys back.
    if (textarea && document.activeElement == textarea && !panelElement?.contains(ev.target)) { textarea.blur(); }
  };
  window.addEventListener("mousedown", capturePress, true);
  onCleanup(() => window.removeEventListener("mousedown", capturePress, true));

  const send = () => {
    if (panelDraft.steering()) { return; }
    const item = chatItem();
    if (running() && item) {
      void steerQueryChat(store, item, panelDraft);
      return;
    }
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
    if (running()) { return; }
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

  const headerTitle = () => chatPanelActiveChatId() == null ? "New Chat" : chatPanelChatTitle(store) || "Loading…";
  const dropping = () => store.anItemIsMoving.get() && dropHover();

  const recent = () => recentPanelChats(store);
  const goToQueries = () => void navigateToQueries(store);

  const recentChatEntry = (queryItem: QueryItem, close: () => void) =>
    <button type="button" class={`${menuItemClass()} flex items-center gap-1.5`}
      title={`Open ${chatTitle(queryItem)}`}
      onClick={() => { close(); void showChatInPanel(store, queryItem); }}>
      <i class={`${CHAT_ICON_CLASS} w-[14px] shrink-0 text-center text-[12px] text-neutral-500`} aria-hidden="true" />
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

  const implicitPageId = () => running() ? null : chatPanelImplicitPageId(store);
  const steerBlocked = () => chatSteerBlockedReason(streaming(), panelDraft);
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
            <QueryPickerPopover width={300} ariaLabel="Choose a chat"
              title={chatItem() == null ? "Open a recent chat" : "Start a new chat or open a recent chat"}
              buttonAppearance={{
                class: "flex h-[24px] min-w-0 max-w-full cursor-pointer items-center gap-1.5 rounded-control px-1 text-neutral-800 hover:bg-control-hover",
                style: "",
              }}
              onOpen={() => void loadPanelChats(store)}
              label={<>
                <i class={`${CHAT_ICON_CLASS} shrink-0 text-[12px] text-neutral-600`}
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
          <button type="button" class={`${dialogIconButtonClass(chatPanelPinned())} border-transparent`}
            title={chatPanelPinned() ? "Unpin the panel to close it on right-click or page changes"
              : "Pin the panel to keep it open across pages and right-clicks"}
            aria-label="Pin chat panel" aria-pressed={chatPanelPinned()}
            onClick={() => toggleChatPanelPin(store)}>
            <i class={`${chatPanelPinned() ? "bi-pin-angle-fill" : "bi-pin-angle"} text-[13px]`} aria-hidden="true" />
          </button>
          {headerButton("bi-box-arrow-up-right", "Expand chat",
            () => void expandChatPanelChat(store))}
          {headerButton("bi-x-lg", "Close chat panel", closeChatPanel)}
        </div>

        {/* The dragged item is drawn under the panel, so the panel says what a drop will do. */}
        <Show when={dropping()}>
          <div class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center bg-white/85 text-[13px] font-medium text-neutral-700">
            <i class="bi-paperclip mr-1" aria-hidden="true" />Drop to attach to the message
          </div>
        </Show>

        <Show when={chatItem()?.id} keyed>{id =>
          <ChatPanelTranscript queryId={id} streaming={streaming()} />
        }</Show>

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
              class="min-h-[28px] min-w-0 grow resize-none rounded-control border border-control-border bg-white px-2 py-[4px] text-[13px] leading-[18px] text-black placeholder:text-neutral-400 focus:border-focus focus:outline-1 focus:outline-focus"
              placeholder={running() ? "Steer this response…" : chatItem() == null ? "Start a chat…" : "Message…"}
              readOnly={panelDraft.steering()}
              value={chatPanelDraftText()}
              onInput={ev => setChatPanelDraftText(ev.currentTarget.value, ev.currentTarget.selectionStart)}
              onKeyDown={keyDown}
              onPaste={paste} />
            <Show when={running()} fallback={
              <button type="button" class={dialogIconButtonClass()} style="height: 28px; width: 28px;"
                title="Send (Enter)" aria-label="Send"
                disabled={busy() || panelDraft.steering() || chatPanelPendingAttachments() > 0 ||
                  (chatPanelDraftText().trim() == "" && chatPanelDraftAttachments().length == 0)}
                onClick={send}>
                <i class="bi-arrow-up" aria-hidden="true" />
              </button>
            }>
              <button type="button" class={dialogButtonClass()} style="height: 28px;"
                title={steerBlocked() ?? "Steer this response (Enter)"} aria-label="Steer"
                disabled={steerBlocked() != null || chatPanelDraftText().trim() == ""}
                onMouseDown={ev => ev.preventDefault()} onClick={send}>
                {panelDraft.steering() ? "Sending…" : "Steer"}
              </button>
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
              <div class="mr-auto flex min-w-0 max-w-1/3"><QueryProfilePicker queryItem={item} disabled={busy} /></div>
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

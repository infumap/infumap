/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Show, batch, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { Z_INDEX_LOCAL_OVERLAY } from "../../constants";
import { MOUSE_RIGHT } from "../../input/mouse_down";
import { PermissionFlags } from "../../items/base/permission-flags-item";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { asQueryItem } from "../../items/query-item";
import {
  QUERY_WORKSPACE_CONTROLS_GAP_PX, QUERY_WORKSPACE_CONTROLS_HEIGHT_PX, QUERY_WORKSPACE_SIDE_INSET_PX,
  calcQueryWorkspaceControlsWidthPx, getQueryText, setQueryText,
} from "../../items/query-workspace";
import {
  QUERY_CHAT_COMPOSER_BOTTOM_PX, QUERY_CHAT_SETTINGS_HEIGHT_PX, QUERY_CHAT_TRANSCRIPT_COMPOSER_GAP_PX,
  chatTranscriptUrl, getChatRuntime, setQueryChatActivityHeightPx, setQueryChatComposerHeightPx,
} from "../../items/chat-runtime";
import { asPageItem, isPage } from "../../items/page-item";
import { arrangeNow, requestArrange } from "../../layout/arrange";
import { queryChatFocusPath } from "../../layout/arrange/item";
import { VeFns, VisualElementFlags } from "../../layout/visual-element";
import { VesCache } from "../../layout/ves-cache";
import { itemState } from "../../store/ItemState";
import { useStore } from "../../store/StoreProvider";
import { TransientMessageType } from "../../store/StoreProvider_Overlay";
import { LIGHT_BORDER_COLOR } from "../../style";
import { VisualElement_Desktop, type VisualElementProps } from "../VisualElement";
import { createQueryEditor, resizeComposer } from "./QueryEditor";
import { NewChatSetting } from "./NewChatSetting";
import { QueryModelPicker } from "./QueryModelPicker";
import { QueryToolsPicker } from "./QueryToolsPicker";
import { ChatScopePicker } from "./QueryScopePicker";
import { ChatContextPicker } from "./ChatContextPicker";
import { QuerySkillSuggestionList, createQuerySkillSuggestions } from "./QuerySkillPicker";
import type { SkillSummary } from "../../server";
import {
  MAX_SKILLS_PER_MESSAGE, draftSkillToken, querySkillSlash, selectedDraftSkills, updateDraftSkillSelection,
  type QuerySkillSlash,
} from "../../items/query-skill";
import { QueryProfilePicker } from "./QueryProfilePicker";
import { ChatStorageIndicator } from "./ChatStorageIndicator";
import { initializeQueryConfiguration, queryConfigurationChangeBlockedReason } from "../../items/query-configuration-state";
import { queryConfigurationUnavailableReason } from "../../items/query-configuration-availability";
import {
  startQueryChat, isQueryChatHistoryEntry,
  cancelQueryChatRequest,
  chatSteerBlockedReason,
  clearQueryChat,
  queryChatConnectionStatus,
  chatStreamingStateForQuery,
  ensureQueryChatLoaded,
  canContinueQueryChat,
  queryChatContextTokenDisplay,
  queryChatHasContent,
  queryChatUsesInfumapData,
  refreshQueryChatRunningElsewhere,
  submitQueryChatMessage,
  steerQueryChat,
} from "../../items/chat";
import {
  canPinChat, chatPanelActiveChatId, chatPanelImplicitPageId, chatPanelStarting, clearExpandedChatPage, expandedChatDraft,
  expandedChatPageId, pinChat, readImplicitPage, startExpandedChat, unpinChat,
} from "../../items/chat-panel";
import { ATTACHMENT_LIMIT_MESSAGE, createChatDraft } from "../../items/chat-draft";
import { ChatPageAttachment } from "./ChatPageAttachment";
import { QUERY_CHAT_ACTIVITY_HEADER_HEIGHT_PX, QUERY_CHAT_ACTIVITY_MIN_HEIGHT_PX } from "../../items/query-chat-activity-ui";
import {
  QueryChatActivityRounds,
  formatChatActivityElapsed,
  queryChatActivityIsRunning,
} from "./QueryChatActivity";
import { pastedItemId } from "../../layout/navigation";
import {
  ChatDraftAttachment,
  pastedTextAttachment,
  pastedTextIsAttachment,
} from "../../items/chat-attachment";
import { ChatDraftAttachmentButton } from "./ChatDraftAttachmentButton";

const QUERY_CHAT_ACTIVITY_FOLLOW_THRESHOLD_PX = 24;
const QUERY_CHAT_SEND_BUTTON_WIDTH_PX = QUERY_WORKSPACE_CONTROLS_HEIGHT_PX;
const QUERY_DRAFT_ATTACHMENTS_ROW_HEIGHT_PX = 30;
const QUERY_DRAFT_ATTACHMENTS_ROW_GAP_PX = 6;

export function ChatWorkspace(props: VisualElementProps) {
  const store = useStore();
  const isPopup = () => !!(props.visualElement.flags & VisualElementFlags.Popup);
  const queryItem = () => asQueryItem(props.visualElement.displayItem);
  const id = queryItem().id;
  const owner = () => canContinueQueryChat(store, queryItem());
  // A reader has no live connection to the owner's run. Reopen against the current
  // permissions and transcript, even if the owner has continued the chat elsewhere.
  if (!owner()) {
    const item = queryItem();
    onCleanup(() => clearQueryChat(store, item));
  }
  const sharedDraft = expandedChatDraft(id);
  const ownsDraft = owner() && !sharedDraft;
  const draft = sharedDraft ?? (ownsDraft ? getChatRuntime(store, id).draft : createChatDraft());
  const {
    text: chatText, setText: setChatText, attachments: draftAttachments, setAttachments: setDraftAttachments,
    skills: draftSkillSelection, setSkills: setDraftSkillSelection, pending: pendingItemAttachments,
    error: itemAttachmentError, setError: setItemAttachmentError,
  } = draft;
  let disposed = false;
  onCleanup(() => {
    disposed = true;
    // Opening the popup as root and going Back both remount the composer for the same chat.
    if (!ownsDraft || store.history.currentRootItemId() == id || store.history.currentPopupSpec()?.actualVeid.itemId == id) { return; }
    const page = store.history.currentPageVeid();
    if (page && store.perItem.getSelectedListPageItem(page).itemId == id) { return; }
    draft.reset();
  });
  const implicitPageId = () => sharedDraft && !liveChatActivity() && expandedChatPageId(queryItem().id) != null
    ? chatPanelImplicitPageId(store) : null;
  const [isSendingChat, setIsSendingChat] = createSignal(false);
  const [chatTextareaHeightPx, setChatTextareaHeightPx] = createSignal(QUERY_WORKSPACE_CONTROLS_HEIGHT_PX);
  const [chatActivityNowMs, setChatActivityNowMs] = createSignal(Date.now());
  const [chatActivityFollowingLatest, setChatActivityFollowingLatest] = createSignal(true);
  const [chatActivityExpanded, setChatActivityExpanded] = createSignal(false);
  const [chatTextareaFocused, setChatTextareaFocused] = createSignal(false);
  const [queryInputFocused, setQueryInputFocused] = createSignal(false);
  const [chatCaret, setChatCaret] = createSignal<number | null>(null);
  const [queryCaret, setQueryCaret] = createSignal<number | null>(null);
  /** The query input's text as typed. It is not committed while it is edited, so `queryText` lags behind it. */
  const [queryInputText, setQueryInputText] = createSignal("");
  let chatTextarea: HTMLTextAreaElement | undefined;
  let chatActivityBody: HTMLDivElement | undefined;
  let chatRequestWasActive = false;
  const boundsPx = () => props.visualElement.boundsPx;
  const vePath = () => VeFns.veToPath(props.visualElement);

  const started = () => getChatRuntime(store, id).started;
  const liveChatActivity = createMemo(() => chatStreamingStateForQuery(queryItem().id));
  const chatStreamingRequestId = createMemo(() => liveChatActivity()?.requestId ?? null);
  const chatContextTokens = () => queryChatContextTokenDisplay(store, queryItem(), chatText(), draftAttachments());
  const hasDraftAttachmentRow = () => implicitPageId() != null || draftAttachments().length > 0 || pendingItemAttachments() > 0 || itemAttachmentError() != null;
  const draftAttachmentsRowPx = () => hasDraftAttachmentRow()
    ? QUERY_DRAFT_ATTACHMENTS_ROW_HEIGHT_PX + QUERY_DRAFT_ATTACHMENTS_ROW_GAP_PX
    : 0;
  const chatActivityHeaderVisible = () => liveChatActivity() != null && chatActivityPanelHeightPx() > 0;
  const wrapperHeightPx = () => chatTextareaHeightPx() + draftAttachmentsRowPx() + QUERY_CHAT_SETTINGS_HEIGHT_PX;
  const activityBottomPx = () =>
    QUERY_CHAT_COMPOSER_BOTTOM_PX + wrapperHeightPx() + QUERY_CHAT_TRANSCRIPT_COMPOSER_GAP_PX / 2;
  const chatActivityPanelHeightPx = createMemo(() => {
    const live = liveChatActivity();
    if (!started() || live == null) { return 0; }
    const availablePx = boundsPx().h - activityBottomPx() - QUERY_CHAT_TRANSCRIPT_COMPOSER_GAP_PX / 2;
    if (chatActivityExpanded()) { return Math.max(QUERY_CHAT_ACTIVITY_HEADER_HEIGHT_PX, availablePx); }
    // Leave room for the prompt while waiting. Once output starts, keep the split stable as lines stream in.
    const first = live.rounds[0];
    const waiting = !first || (live.rounds.length == 1 && !first.reasoning && !first.answer &&
      !first.toolCalls.length && !first.privacyReview && !first.complete);
    const height = Math.max(QUERY_CHAT_ACTIVITY_HEADER_HEIGHT_PX, Math.round(availablePx * 2 / 3));
    return waiting ? Math.min(height, QUERY_CHAT_ACTIVITY_MIN_HEIGHT_PX) : height;
  });
  const chatActivityIsNearBottom = (el: HTMLDivElement): boolean =>
    Math.max(0, el.scrollHeight - el.clientHeight - el.scrollTop) <= QUERY_CHAT_ACTIVITY_FOLLOW_THRESHOLD_PX;
  const scrollChatActivityToLatest = () => {
    setChatActivityFollowingLatest(true);
    window.requestAnimationFrame(() => {
      if (chatActivityBody != null) {
        chatActivityBody.scrollTop = chatActivityBody.scrollHeight;
      }
    });
  };
  const chatActivityScrollHandler = () => {
    if (chatActivityBody == null) {
      return;
    }
    setChatActivityFollowingLatest(chatActivityIsNearBottom(chatActivityBody));
  };
  const sharedPage = () => {
    store.touchToolbarDependency();
    const id = queryItem().parentId;
    const parent = id == null ? null : itemState.get(id);
    return parent != null && isPage(parent) && asPageItem(parent).permissionFlags == PermissionFlags.Public;
  };
  // New Chat normally commits text on blur. The expanded panel needs each edit immediately for Back.
  const queryText = () => sharedDraft ? chatText() : getQueryText(store, id);
  let newChatSettings: HTMLDivElement | undefined;
  const editor = createQueryEditor(props, {
    text: queryText,
    enabled: () => owner() && !started(),
    settings: () => newChatSettings,
  });
  const { isEditing, requestEditMode } = editor;
  const isChatHistoryEntry = () => isQueryChatHistoryEntry(store, queryItem());
  const queryProfileBlockedReason = () => queryConfigurationChangeBlockedReason(store, queryItem()) ??
    (isChatHistoryEntry() && getChatRuntime(store, queryItem()).transcript.loadState == "unloaded" ? "Wait for this chat to load before changing settings." : null);
  const queryRequestActive = () => isSendingChat() || (sharedDraft != null && chatPanelStarting()) ||
    getChatRuntime(store, queryItem()).transcript.requestId != null ||
    getChatRuntime(store, queryItem()).transcript.runningElsewhere ||
    (started() && getChatRuntime(store, queryItem()).transcript.loadState == "loading");
  const chatSettingsNote = () => queryChatHasContent(store, queryItem())
    ? "Changes apply from your next message." : null;
  const draftAttachmentContextWarning = () => {
    const attachments = draftAttachments();
    if (attachments.length == 0) { return null; }
    const selection = getChatRuntime(store, queryItem()).configuration.model;
    const limit = store.general.chatBackends()?.backends.find(backend => backend.id == selection?.backend)
      ?.models.find(model => model.id == selection?.model)?.contextLength;
    if (limit == null || limit <= 0) { return null; }
    const draft = started() ? chatText() : isEditing() ? queryInputText() : queryText();
    const tokens = queryChatContextTokenDisplay(store, queryItem(), draft, attachments)?.tokens ?? 0;
    return tokens >= limit ? "This draft may exceed the model’s context window." : null;
  };
  const configurationUnavailableReason = () => {
    const runtime = getChatRuntime(store, queryItem());
    return runtime.configurationInitialized
      ? queryConfigurationUnavailableReason(
        store, runtime.configuration, runtime.scopeItemIds, runtime.transcript.savedSetup,
      ) : null;
  };
  const showTransientMessage = (text: string, type: TransientMessageType) => {
    store.overlay.toolbarTransientMessage.set({ text, type });
    window.setTimeout(() => {
      const current = store.overlay.toolbarTransientMessage.get();
      if (current?.text == text) {
        store.overlay.toolbarTransientMessage.set(null);
      }
    }, 1500);
  };

  const sendChatMessage = async () => {
    const first = !started();
    if (draft.steering()) { return; }
    if (!first && liveChatActivity() != null) {
      await steerQueryChat(store, queryItem(), draft);
      resizeChatTextareaSoon();
      return;
    }
    if (queryRequestActive() || pendingItemAttachments() > 0) { return; }
    const unavailable = configurationUnavailableReason();
    if (unavailable != null) { showTransientMessage(unavailable, TransientMessageType.Error); return; }
    const item = queryItem();
    const sentFrom = sharedDraft ? expandedChatPageId(item.id) : null;
    const value = first ? (isEditing() ? editor.input()?.value ?? queryText() : queryText()) : chatText();
    const attachments = draftAttachments();
    if (value.trim() == "" && attachments.length == 0) {
      if (first) { requestEditMode(queryText().length, false); } else { focusChatTextareaSoon(); }
      return;
    }

    const page = implicitPageId() != null ? await readImplicitPage(store) : null;
    // The user can edit or leave while the page is being read. Never send a different draft on their behalf.
    if (page === false || disposed || queryRequestActive() || pendingItemAttachments() > 0 ||
        attachments != draftAttachments() || (sharedDraft && value != chatText()) ||
        (first && started())) { return; }
    const outgoing = page == null ? attachments : [page, ...attachments];
    const skillDraft = updateDraftSkillSelection(draftSkillSelection(), value);
    const skills = selectedDraftSkills(skillDraft);
    const text = first ? editor.commit() : value;
    if (first && sharedDraft) { startExpandedChat(item.id); }
    setIsSendingChat(true);
    draft.reset();
    resizeChatTextareaSoon();
    const accountId = store.user.getUserMaybe()?.userId;
    try {
      const recorded = first
        ? await startQueryChat(store, item, text, vePath(), outgoing, skills, sentFrom)
        : await submitQueryChatMessage(store, item, text, outgoing, skills, sentFrom);
      if (accountId != store.user.getUserMaybe()?.userId) { return; }
      if (recorded) {
        if (sharedDraft && !disposed) { clearExpandedChatPage(item.id); }
        return;
      }
      if (chatText() == "") {
        setDraftSkillSelection(skillDraft);
        setChatText(value);
        resizeChatTextareaSoon();
      }
      if (draftAttachments().length == 0) { setDraftAttachments(attachments); }
    } finally {
      setIsSendingChat(false);
    }
  };

  const resizeChatTextarea = () => {
    if (chatTextarea) { setChatTextareaHeightPx(resizeComposer(chatTextarea)); }
  };

  const resizeChatTextareaSoon = () => {
    window.setTimeout(() => resizeChatTextarea(), 0);
  };

  const focusChatTextareaSoon = () => {
    window.setTimeout(() => chatTextarea?.focus(), 0);
  };

  const attachPastedContent = (ev: ClipboardEvent) => {
    if (liveChatActivity()) { return; }
    const text = ev.clipboardData?.getData("text/plain") ?? "";
    const itemId = pastedItemId(text);
    const userId = store.user.getUserMaybe()?.userId;
    if (itemId != null && userId != null) {
      ev.preventDefault();
      draft.attachItems(store, [itemId]);
      return;
    }
    if (!pastedTextIsAttachment(text)) {
      return;
    }
    ev.preventDefault();
    const attachment = pastedTextAttachment(draftAttachments(), text);
    if (typeof attachment == "string") {
      showTransientMessage(attachment, TransientMessageType.Error);
      return;
    }
    if (draft.atLimit()) { setItemAttachmentError(ATTACHMENT_LIMIT_MESSAGE); return; }
    setDraftAttachments(current => [...current, attachment]);
  };

  const removeDraftAttachment = (attachment: ChatDraftAttachment) => {
    setDraftAttachments(draftAttachments().filter(a => a.id != attachment.id));
  };

  /** Puts text into the message at the caret, as a plain paste would have. */
  const insertMessageText = (text: string) => {
    if (started()) {
      if (chatTextarea == null) { return; }
      chatTextarea.focus();
      chatTextarea.setRangeText(text, chatTextarea.selectionStart, chatTextarea.selectionEnd, "end");
      updateChatComposerInput(chatTextarea);
      return;
    }
    // The query input's text is read from the DOM while it is edited, and committed when editing ends.
    const queryInput = editor.input();
    if (isEditing() && queryInput != null) {
      queryInput.focus();
      queryInput.setRangeText(text, queryInput.selectionStart, queryInput.selectionEnd, "end");
      updateQueryComposerInput(queryInput);
      editor.resize();
      return;
    }
    const current = queryText();
    const next = current == "" ? text : current + "\n" + text;
    if (sharedDraft) { setChatText(next); }
    setQueryText(store, id, next);
  };

  /** Puts an attachment's text into the message at the caret, in place of the attachment. */
  const insertDraftAttachmentAsText = (attachment: ChatDraftAttachment) => {
    removeDraftAttachment(attachment);
    insertMessageText(attachment.text);
  };

  const caretIn = (input: HTMLTextAreaElement) =>
    input.selectionStart == input.selectionEnd ? input.selectionStart : null;
  const syncSkillDraft = (input: HTMLTextAreaElement) => {
    setDraftSkillSelection(draft => updateDraftSkillSelection(draft, input.value, caretIn(input)));
  };
  const updateChatComposerInput = (input: HTMLTextAreaElement) => {
    batch(() => {
      syncSkillDraft(input);
      setChatText(input.value);
      setChatCaret(caretIn(input));
    });
    resizeChatTextarea();
  };
  const updateQueryComposerInput = (input: HTMLTextAreaElement) => {
    batch(() => {
      syncSkillDraft(input);
      if (sharedDraft) { setChatText(input.value); }
      setQueryInputText(input.value);
      setQueryCaret(caretIn(input));
    });
  };
  const unconfirmedSlash = (text: string, caret: number | null) => {
    if (caret == null) { return null; }
    const slash = querySkillSlash(text, caret);
    if (slash == null) { return null; }
    const token = text.slice(slash.start, slash.end);
    return draftSkillSelection().mentions.some(mention => mention.start == slash.start && mention.mention == token)
      ? null : slash;
  };
  const chatSlash = () => chatTextareaFocused() && !liveChatActivity() ? unconfirmedSlash(chatText(), chatCaret()) : null;
  const querySlash = () => isEditing() && queryInputFocused()
    ? unconfirmedSlash(queryInputText(), queryCaret()) : null;
  const chatSkillSuggestions = createQuerySkillSuggestions(store, chatSlash);
  const querySkillSuggestions = createQuerySkillSuggestions(store, querySlash);
  const insertSkillMention = (skill: SkillSummary, input: HTMLTextAreaElement, slash: QuerySkillSlash) => {
    const draft = updateDraftSkillSelection(draftSkillSelection(), input.value);
    const skillIds = new Set(draft.mentions.map(mention => mention.id));
    if (!skillIds.has(skill.id) && skillIds.size >= MAX_SKILLS_PER_MESSAGE) {
      showTransientMessage(`A message can use at most ${MAX_SKILLS_PER_MESSAGE} skills.`, TransientMessageType.Info);
      return false;
    }
    const mention = draftSkillToken(skill, draft.mentions);
    const separator = slash.end == input.value.length ? " " : "";
    input.setRangeText(mention + separator, slash.start, slash.end, "end");
    const updated = updateDraftSkillSelection(draft, input.value, input.selectionEnd);
    const mentions = [...updated.mentions, { id: skill.id, mention, start: slash.start }];
    mentions.sort((a, b) => a.start - b.start);
    setDraftSkillSelection({ text: input.value, mentions });
    return true;
  };
  const chooseChatSkill = (skill: SkillSummary) => {
    const slash = chatSlash();
    if (chatTextarea == null || slash == null) { return; }
    const input = chatTextarea;
    batch(() => { if (insertSkillMention(skill, input, slash)) { updateChatComposerInput(input); } });
  };
  const chooseQuerySkill = (skill: SkillSummary) => {
    const slash = querySlash();
    const queryInput = editor.input();
    if (queryInput == null || slash == null) { return; }
    const input = queryInput;
    batch(() => { if (insertSkillMention(skill, input, slash)) { updateQueryComposerInput(input); editor.resize(); } });
  };

  createEffect(() => {
    if (owner()) { initializeQueryConfiguration(store, queryItem()); }
  });

  createEffect(() => {
    const requestId = chatStreamingRequestId();
    if (requestId == null) {
      return;
    }
    setChatActivityNowMs(Date.now());
    const interval = window.setInterval(() => setChatActivityNowMs(Date.now()), 1000);
    onCleanup(() => window.clearInterval(interval));
  });

  createEffect(() => {
    const liveRequestId = chatStreamingRequestId();
    if (liveRequestId == null) {
      return;
    }
    setChatActivityFollowingLatest(true);
  });

  createEffect(() => {
    // Follow new activity and panel resizes, including restoring the smaller panel after expanding it.
    if (!chatActivityFollowingLatest() || liveChatActivity() == null || chatActivityPanelHeightPx() == 0) {
      return;
    }
    const raf = window.requestAnimationFrame(() => {
      if (chatActivityBody != null) {
        chatActivityBody.scrollTop = chatActivityBody.scrollHeight;
      }
    });
    onCleanup(() => window.cancelAnimationFrame(raf));
  });

  createEffect(() => {
    if (!owner() || !started()) {
      return;
    }
    const nextHeightPx = chatTextareaHeightPx() + draftAttachmentsRowPx();
    if (getChatRuntime(store, queryItem()).transcript.composerHeightPx == nextHeightPx) {
      return;
    }
    setQueryChatComposerHeightPx(store, queryItem(), nextHeightPx);
    requestArrange(store, "query-chat-composer-resize");
  });

  createEffect(() => {
    if (!owner()) { return; }
    const nextHeightPx = chatActivityPanelHeightPx();
    const currentHeightPx = getChatRuntime(store, queryItem()).transcript.activityHeightPx ?? 0;
    if (currentHeightPx == nextHeightPx) {
      return;
    }
    setQueryChatActivityHeightPx(store, queryItem(), nextHeightPx);
    requestArrange(store, "query-chat-activity-resize");
  });

  createEffect(() => {
    // A chat's transcript is on the server; show it when the query item is shown, including after a reload.
    if (getChatRuntime(store, queryItem()).transcript.loadState == "unloaded") {
      void ensureQueryChatLoaded(store, queryItem());
    }
  });

  createEffect(() => {
    const item = queryItem();
    const chat = getChatRuntime(store, item).transcript;
    if (!chat.runningElsewhere || chat.requestId != null) { return; }
    let refreshing = false;
    const interval = window.setInterval(() => {
      if (refreshing) { return; }
      refreshing = true;
      void refreshQueryChatRunningElsewhere(store, item).finally(() => { refreshing = false; });
    }, 2000);
    onCleanup(() => window.clearInterval(interval));
  });

  createEffect(() => {
    // A list can keep its selected chat mounted behind another chat's popup.
    // Typing there must never send a message to the obscured conversation.
    if (!isPopup() && store.history.currentPopupSpec() && document.activeElement == chatTextarea) {
      chatTextarea?.blur();
    }
  });

  createEffect(() => {
    if (!owner() || !store.overlay.autoFocusChatInput.get()) { return; }
    if (!started()) {
      store.overlay.autoFocusChatInput.set(false);
      requestEditMode(editor.input()?.value.length ?? queryText().length);
      return;
    }
    const raf = requestAnimationFrame(() => {
      resizeChatTextarea();
      chatTextarea?.focus();
      store.overlay.autoFocusChatInput.set(false);
    });
    onCleanup(() => cancelAnimationFrame(raf));
  });

  createEffect(() => {
    const requestActive = isSendingChat();
    if (!started()) {
      chatRequestWasActive = requestActive;
      return;
    }
    if (requestActive) {
      chatRequestWasActive = true;
      return;
    }
    if (!chatRequestWasActive) {
      return;
    }
    chatRequestWasActive = false;
    const raf = requestAnimationFrame(() => chatTextarea?.focus());
    onCleanup(() => cancelAnimationFrame(raf));
  });

  /** Removable attachments of the message being written. */
  const renderDraftAttachments = () => {
    const stopMouse = (ev: MouseEvent) => {
      // Keeps the focus, and the caret, in the input.
      ev.preventDefault();
      ev.stopPropagation();
    };
    return (
      <div class="flex items-center overflow-x-auto overflow-y-hidden"
        style={`height: ${QUERY_DRAFT_ATTACHMENTS_ROW_HEIGHT_PX}px; gap: ${QUERY_DRAFT_ATTACHMENTS_ROW_GAP_PX}px;`}
        onMouseDown={stopMouse}
        onMouseUp={stopMouse}
        onClick={(ev) => ev.stopPropagation()}>
        <Show when={implicitPageId()}>{id => <ChatPageAttachment pageId={id()} />}</Show>
        <Show when={pendingItemAttachments() > 0}>
          <span role="status" class="shrink-0 text-xs text-neutral-600">Reading item…</span>
        </Show>
        <Show when={itemAttachmentError()}>{message =>
          <div class="flex max-w-full shrink-0 items-center gap-1 text-xs text-red-700" title={message()}>
            <span role="alert" class="truncate">{message()}</span>
            <button type="button" aria-label="Dismiss attachment error" class="shrink-0 px-1"
              onClick={() => setItemAttachmentError(null)}><i class="bi-x-lg" /></button>
          </div>
        }</Show>
        <Show when={draftAttachmentContextWarning()}>{message =>
          <span role="status" class="max-w-full shrink-0 truncate text-xs text-amber-700" title={message()}>{message()}</span>
        }</Show>
        <For each={draftAttachments()}>{attachment =>
          <div
            class="flex min-w-0 shrink-0 items-center gap-1.5 rounded-xs border border-[#999] bg-white pl-2 text-black"
            style={`height: ${QUERY_DRAFT_ATTACHMENTS_ROW_HEIGHT_PX}px; max-width: 320px; font-size: 13px; line-height: 20px;`}>
            <ChatDraftAttachmentButton attachment={attachment} />
            <button
              type="button"
              class="flex h-full w-6 shrink-0 cursor-pointer items-center justify-center text-control-text hover:bg-control-hover hover:text-black"
              title="Insert as text"
              aria-label={`Insert ${attachment.title} as text`}
              onClick={(ev) => {
                ev.stopPropagation();
                insertDraftAttachmentAsText(attachment);
              }}>
              <i class="bi-text-left" />
            </button>
            <button
              type="button"
              class="flex h-full w-6 shrink-0 cursor-pointer items-center justify-center text-control-text hover:bg-control-hover hover:text-black"
              title="Remove"
              aria-label={`Remove ${attachment.title}`}
              onClick={(ev) => {
                ev.stopPropagation();
                removeDraftAttachment(attachment);
              }}>
              <i class="bi-x-lg" />
            </button>
          </div>
        }</For>
      </div>
    );
  };

  const renderQueryChatSurface = () => {
    const contentWidthPx = () => Math.min(
      Math.max(240, boundsPx().w - QUERY_WORKSPACE_SIDE_INSET_PX * 2),
      960,
    );
    const contentLeftPx = () => Math.max(0, Math.round((boundsPx().w - contentWidthPx()) / 2));
    const activityIsRunning = () => {
      const phase = liveChatActivity()?.phase;
      return phase != null && queryChatActivityIsRunning(phase);
    };
    const chatRequestActive = queryRequestActive;
    const chatSettingsDisabled = () => chatRequestActive() || queryProfileBlockedReason() != null;
    const chatRequestCanCancel = () => getChatRuntime(store, queryItem()).transcript.requestId != null && activityIsRunning();
    const steerBlocked = () => chatSteerBlockedReason(liveChatActivity(), draft);
    const stopPending = () => activityIsRunning() && liveChatActivity()?.cancellationRequested == true;
    const stop = (ev: Event) => {
      if (ev instanceof MouseEvent && ev.button == MOUSE_RIGHT) {
        return;
      }
      // Let the desktop finish an item move if the pointer is released over the composer.
      if (ev.type == "mouseup" && store.anItemIsMoving.get()) {
        return;
      }
      ev.stopPropagation();
    };
    const chatKeyDown = (ev: KeyboardEvent) => {
      ev.stopPropagation();
      if (ev.isComposing) { return; }
      if (chatSkillSuggestions.keyDown(ev, chooseChatSkill)) { return; }
      if (ev.key == "Escape") {
        ev.preventDefault();
        chatTextarea?.blur();
        store.history.setFocus(queryChatFocusPath(props.visualElement));
        arrangeNow(store, "query-chat-exit-edit");
        return;
      }
      if (ev.key == "Enter" && !ev.shiftKey) {
        ev.preventDefault();
        void sendChatMessage();
      }
    };

    return (
      <div class="absolute bg-white"
        style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px;`}>
        <Show when={liveChatActivity() != null && chatActivityPanelHeightPx() > 0}>
          <div
            class="absolute flex flex-col overflow-hidden rounded-xs border bg-white pointer-events-auto"
            style={`left: ${contentLeftPx()}px; bottom: ${activityBottomPx()}px; ` +
              `width: ${contentWidthPx()}px; height: ${chatActivityPanelHeightPx()}px; z-index: ${Z_INDEX_LOCAL_OVERLAY}; ` +
              `border-color: ${LIGHT_BORDER_COLOR};`}
            role="region"
            aria-label="Assistant activity"
            onMouseDown={stop}
            onMouseUp={stop}
            onClick={stop}
            onKeyDown={stop}
            onKeyUp={stop}>
            <div
              class="flex h-9 shrink-0 items-center gap-2 border-b px-3 text-neutral-700"
              style={`background-color: #fafafa; border-color: ${LIGHT_BORDER_COLOR};`}
              aria-live="polite">
              <Show
                when={activityIsRunning()}
                fallback={<i class={liveChatActivity()!.phase == "error" ? "bi-exclamation-circle" : "bi-check-circle"} />}>
                <i class="fa fa-circle-notch fa-spin" />
              </Show>
              <span class="min-w-0 grow truncate text-[13px] font-medium">
                {queryChatConnectionStatus(liveChatActivity()!)}
              </span>
              <Show when={chatContextTokens()}>
                {(display) =>
                  <span
                    class="shrink-0 text-[11px] tabular-nums text-neutral-500"
                    title={display().exact
                      ? "Tokens in the last model request"
                      : "Estimated tokens in context"}>
                    {display().label}
                  </span>
                }
              </Show>
              <span class="shrink-0 text-[11px] tabular-nums text-neutral-500">
                {formatChatActivityElapsed(liveChatActivity()!.startedAt, chatActivityNowMs())}
              </span>
              <button
                type="button"
                class="flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded text-neutral-500 hover:bg-control-hover hover:text-neutral-700"
                title={chatActivityExpanded() ? "Restore activity panel" : "Expand activity panel"}
                aria-label={chatActivityExpanded() ? "Restore activity panel" : "Expand activity panel"}
                aria-pressed={chatActivityExpanded()}
                onClick={(ev) => {
                  ev.stopPropagation();
                  setChatActivityExpanded(!chatActivityExpanded());
                }}>
                <i class={chatActivityExpanded() ? "bi-fullscreen-exit" : "bi-arrows-fullscreen"} />
              </button>
            </div>
            <div
              ref={chatActivityBody}
              class="min-h-0 grow overflow-y-auto overscroll-contain px-4 pt-3 text-[13px] text-neutral-700"
              style={`padding-bottom: ${chatActivityFollowingLatest() ? 12 : 44}px;`}
              onScroll={chatActivityScrollHandler}>
              <QueryChatActivityRounds liveChat
                chatTurn={{ queryId: id, requestId: liveChatActivity()!.requestId }}
                rounds={() => liveChatActivity()!.rounds}
                errorMessage={() => liveChatActivity()!.errorMessage}
                running={activityIsRunning}
                pendingApprovals={() => liveChatActivity()?.pendingApprovals}
                requestId={() => liveChatActivity()?.connectionState == "connected" && !stopPending()
                  ? chatStreamingRequestId() : null} />
            </div>
            <Show when={!chatActivityFollowingLatest()}>
              <button
                type="button"
                class="absolute bottom-2 right-3 flex cursor-pointer items-center gap-1.5 rounded-full border border-neutral-300 bg-white px-3 py-1.5 text-[11px] font-medium text-neutral-600 shadow-sm hover:bg-control-hover"
                onClick={(ev) => {
                  ev.stopPropagation();
                  scrollChatActivityToLatest();
                }}>
                <span>Jump to latest</span>
                <i class="bi-arrow-down" />
              </button>
            </Show>
          </div>
        </Show>
        <div
          class="@container absolute pointer-events-auto"
          style={`left: ${contentLeftPx()}px; bottom: ${QUERY_CHAT_COMPOSER_BOTTOM_PX}px; ` +
            `width: ${contentWidthPx()}px; height: ${wrapperHeightPx()}px; z-index: ${Z_INDEX_LOCAL_OVERLAY};`}
          onMouseDown={stop}
          onMouseUp={stop}
          onClick={stop}
          onKeyDown={stop}
          onKeyUp={stop}>
          <Show when={hasDraftAttachmentRow()}>
            <div style={`margin-bottom: ${QUERY_DRAFT_ATTACHMENTS_ROW_GAP_PX}px;`}>
              {renderDraftAttachments()}
            </div>
          </Show>
          <div class="flex items-end"
            style={`height: ${chatTextareaHeightPx()}px; gap: ${QUERY_WORKSPACE_CONTROLS_GAP_PX}px;`}>
            <QuerySkillSuggestionList suggestions={chatSkillSuggestions} anchor={() => chatTextarea} onChoose={chooseChatSkill} />
            <div
              class="min-w-0 grow overflow-hidden rounded-xs border border-[#999] bg-white"
              style={`height: ${chatTextareaHeightPx()}px;`}>
              <textarea
                ref={chatTextarea}
                data-query-chat-composer
                class="block w-full resize-none border-0 bg-transparent px-2.5 py-[9px] text-black outline-hidden"
                style={`height: ${chatTextareaHeightPx()}px; font-size: 16px; line-height: 24px; user-select: text;`}
                value={chatText()}
                rows={1}
                spellcheck={false}
                placeholder={activityIsRunning() ? "Steer this response…" : "Ask or type / for skills"}
                readOnly={draft.steering()}
                onFocus={(ev) => {
                  ev.currentTarget.spellcheck = true;
                  setChatCaret(caretIn(ev.currentTarget));
                  setChatTextareaFocused(true);
                }}
                onBlur={(ev) => { ev.currentTarget.spellcheck = false; setChatTextareaFocused(false); }}
                onInput={(ev) => {
                  updateChatComposerInput(ev.currentTarget);
                }}
                onKeyDown={chatKeyDown}
                onKeyUp={ev => setChatCaret(caretIn(ev.currentTarget))}
                onSelect={ev => setChatCaret(caretIn(ev.currentTarget))}
                onPaste={attachPastedContent}
                onMouseDown={stop}
                onMouseUp={stop}
                onClick={ev => { stop(ev); setChatCaret(caretIn(ev.currentTarget)); }} />
            </div>
            <Show when={chatRequestCanCancel()}>
              <button type="button" aria-label="Steer" title={steerBlocked() ?? "Steer this response (Enter)"}
                class="shrink-0 cursor-pointer rounded-xs border border-[#999] bg-white px-3 text-[14px] text-black hover:bg-control-hover disabled:cursor-default disabled:opacity-40"
                style={`height: ${QUERY_WORKSPACE_CONTROLS_HEIGHT_PX}px;`}
                disabled={steerBlocked() != null || chatText().trim() == ""}
                onMouseDown={ev => ev.preventDefault()} onClick={() => void sendChatMessage()}>
                {draft.steering() ? "Sending…" : "Steer"}
              </button>
            </Show>
            <button
              class="flex shrink-0 cursor-pointer items-center justify-center rounded-xs border border-[#999] bg-white text-black disabled:cursor-default disabled:opacity-40"
              style={`width: ${QUERY_CHAT_SEND_BUTTON_WIDTH_PX}px; height: ${QUERY_WORKSPACE_CONTROLS_HEIGHT_PX}px;`}
              type="button"
              title={stopPending() ? "Waiting for the server to confirm Stop" : chatRequestCanCancel() ? "Stop generating" : configurationUnavailableReason() ?? "Send"}
              aria-label={stopPending() ? "Stopping" : chatRequestCanCancel() ? "Stop generating" : "Send"}
              disabled={chatRequestActive()
                ? !chatRequestCanCancel() || stopPending()
                : draft.steering() || pendingItemAttachments() > 0 || configurationUnavailableReason() != null ||
                  (chatText().trim() == "" && draftAttachments().length == 0)}
              onClick={() => {
                if (chatRequestCanCancel()) {
                  cancelQueryChatRequest(queryItem().id);
                  return;
                }
                void sendChatMessage();
              }}>
              <i class={chatRequestCanCancel() ? "fa fa-stop" : "fa fa-arrow-up"} />
            </button>
          </div>
          <div
            class="flex items-center gap-1.5 text-control-text @min-[600px]:gap-3"
            style={`height: ${QUERY_CHAT_SETTINGS_HEIGHT_PX}px;`}>
            <div class="flex min-w-[72px] max-w-1/3 shrink-[2]">
              <QueryProfilePicker queryItem={queryItem} disabled={chatRequestActive} blockedReason={queryProfileBlockedReason} />
            </div>
            <Show when={sharedPage()}>
              <span class="truncate text-xs text-amber-800" title="Readers can see the entire transcript, including tool results, attachments and future messages.">
                Full transcript public
              </span>
            </Show>
            <Show when={!chatActivityHeaderVisible() && chatContextTokens()}>
              {(display) =>
                <span
                  class="shrink-0 tabular-nums"
                  style="font-size: 12px; line-height: 20px;"
                  title={display().exact
                    ? "Tokens in the last model request"
                    : "Estimated tokens in context"}>
                  {display().label}
                </span>
              }
            </Show>
            <Show when={liveChatActivity() != null && chatActivityPanelHeightPx() == 0}>
              <div class="min-w-0 grow truncate" style="font-size: 12px; line-height: 20px;">
                {queryChatConnectionStatus(liveChatActivity()!)}
              </div>
            </Show>
            <Show when={getChatRuntime(store, queryItem()).transcript.runningElsewhere && liveChatActivity() == null}>
              <div class="min-w-0 grow truncate" style="font-size: 12px; line-height: 20px;"
                title="The chat is busy. Its saved state will refresh automatically.">
                Waiting for chat…
              </div>
            </Show>
            <div class="ml-auto flex min-w-0 items-center gap-1 @min-[600px]:gap-2 @min-[600px]:pl-2">
              <ChatContextPicker queryItem={queryItem} />
              {/* Pinned, the chat stays with the user on other pages, in the chat panel. Here, beside the chat's own
                  setup, because this is where the user is reading the chat they want to take with them. */}
              <Show when={canPinChat(store, queryItem())}>
                <button type="button"
                  class="flex h-[20px] w-[20px] shrink-0 cursor-pointer items-center justify-center rounded-control hover:bg-control-hover"
                  style={`font-size: 13px; color: ${chatPanelActiveChatId() == queryItem().id ? "#262626" : "#999"};`}
                  title={chatPanelActiveChatId() == queryItem().id
                    ? "Pinned: this chat stays with you on other pages. Click to unpin."
                    : "Pin: keep this chat with you on other pages, in the chat panel"}
                  aria-label={chatPanelActiveChatId() == queryItem().id ? "Unpin this chat" : "Pin this chat"}
                  aria-pressed={chatPanelActiveChatId() == queryItem().id}
                  onMouseDown={ev => ev.stopPropagation()} onMouseUp={ev => ev.stopPropagation()}
                  onClick={ev => {
                    ev.stopPropagation();
                    if (chatPanelActiveChatId() == queryItem().id) { unpinChat(); } else { pinChat(store, queryItem()); }
                  }}>
                  <i class={chatPanelActiveChatId() == queryItem().id ? "bi-pin-angle-fill" : "bi-pin-angle"} />
                </button>
              </Show>
              <Show when={getChatRuntime(store, queryItem()).transcript.revision > 0}>
                <ChatStorageIndicator id={queryItem().id} revision={getChatRuntime(store, queryItem()).transcript.revision}
                  active={chatRequestActive()} />
              </Show>
              <ChatScopePicker
                queryItem={queryItem} disabled={chatSettingsDisabled} inUse={() => queryChatUsesInfumapData(store, queryItem())} note={chatSettingsNote} />
              <QueryModelPicker queryItem={queryItem} disabled={chatSettingsDisabled} note={chatSettingsNote} />
              <QueryToolsPicker queryItem={queryItem} locked={chatSettingsDisabled} note={chatSettingsNote}
                lockedReason={queryProfileBlockedReason() ?? "Wait for the current response to finish."} />
            </div>
          </div>
        </div>
      </div>
    );
  };


  const width = () => Math.max(0, Math.min(boundsPx().w - 28, calcQueryWorkspaceControlsWidthPx(boundsPx().w)));
  // Center a typical setup, keeping the profile buttons still when the selected model or tools
  // change the height below them. Narrow layouts need more space for wrapped rows.
  const newChatTopPx = () => Math.max(16, Math.round((boundsPx().h - (width() < 640 ? 540 : 380)) / 2));
  const updateCaret = (ev: { currentTarget: HTMLTextAreaElement }) => setQueryCaret(caretIn(ev.currentTarget));
  return (
    <>
      <Show when={getChatRuntime(store, queryItem()).transcript.loadState == "failed"}>
        <div class="absolute inset-x-0 top-1/2 text-center text-sm text-neutral-600">Could not load this chat</div>
      </Show>
      <Show when={owner() && !started() && queryItem().parentId == store.user.getUserMaybe()?.queriesPageId}>
        <div class="absolute inset-0 overflow-y-auto overscroll-contain pb-4" style={{ "padding-top": `${newChatTopPx()}px` }}>
          <div class="mx-auto" style={{ width: `${width()}px` }}>
            <Show when={hasDraftAttachmentRow()}>
              <div style={`margin-bottom: ${QUERY_DRAFT_ATTACHMENTS_ROW_GAP_PX}px;`}>
                {renderDraftAttachments()}
              </div>
            </Show>
            <editor.Input width={width()} label="Send chat" placeholder="Ask or type / for skills" icon="fa fa-arrow-up"
              title={configurationUnavailableReason() ?? undefined}
              disabled={queryRequestActive() || configurationUnavailableReason() != null || !itemCanEdit(queryItem()) || pendingItemAttachments() > 0}
              submit={() => void sendChatMessage()}
              onKey={ev => querySkillSuggestions.keyDown(ev, chooseQuerySkill)}
              onInput={updateQueryComposerInput}
              events={{
                onKeyUp: updateCaret, onSelect: updateCaret, onClick: updateCaret,
                onFocus: ev => batch(() => {
                  setDraftSkillSelection(draft => updateDraftSkillSelection(draft, ev.currentTarget.value));
                  setQueryInputText(ev.currentTarget.value);
                  updateCaret(ev);
                  setQueryInputFocused(true);
                }),
                onBlur: () => setQueryInputFocused(false),
                onPaste: ev => { if (isEditing()) { attachPastedContent(ev); } },
              }}>
              <QuerySkillSuggestionList suggestions={querySkillSuggestions} anchor={editor.shell} onChoose={chooseQuerySkill} />
            </editor.Input>
            <div ref={newChatSettings} class="@container mt-5 grid select-text gap-6 text-[14px] leading-5 text-control-text"
              onMouseDown={ev => ev.stopPropagation()} onMouseUp={ev => ev.stopPropagation()} onClick={ev => ev.stopPropagation()}
              on:contextmenu={ev => {
                const selection = window.getSelection();
                if (selection && !selection.isCollapsed && ev.currentTarget.contains(selection.anchorNode)) { ev.stopPropagation(); }
              }}
              on:keydown={ev => {
                if (ev.key == "Tab") { editor.tab(ev); }
                else { ev.stopPropagation(); }
              }}>
              <NewChatSetting label="Profile">
                <QueryProfilePicker expanded queryItem={queryItem} disabled={queryRequestActive} blockedReason={queryProfileBlockedReason}
                  beforeChange={editor.save} />
              </NewChatSetting>
              <div class="grid min-w-0 gap-3">
                <NewChatSetting label="Model">
                  <QueryModelPicker expanded queryItem={queryItem} disabled={queryRequestActive} beforeChange={editor.save} />
                </NewChatSetting>
                <NewChatSetting label="Scope">
                  <ChatScopePicker expanded queryItem={queryItem} disabled={queryRequestActive}
                    inUse={() => queryChatUsesInfumapData(store, queryItem())} beforeChange={editor.save} />
                </NewChatSetting>
                <QueryToolsPicker expanded queryItem={queryItem} locked={queryRequestActive} lockedReason="Wait for the chat to start."
                  beforeChange={editor.save} />
              </div>
            </div>
          </div>
        </div>
      </Show>
      <Show when={started() && owner()}>
        {renderQueryChatSurface()}
      </Show>
      <Show when={started() && !owner() && getChatRuntime(store, queryItem()).transcript.revision > 0}>
        <div class="absolute inset-x-0 bottom-3 flex justify-center gap-5 text-sm"
          onMouseDown={ev => ev.stopPropagation()} onMouseUp={ev => ev.stopPropagation()}
          onClick={ev => ev.stopPropagation()}>
          <a class="text-blue-700 hover:underline" target="_blank" rel="noopener"
            href={chatTranscriptUrl(queryItem(), false)}>Formatted JSON</a>
          <a class="text-blue-700 hover:underline" target="_blank" rel="noopener"
            href={chatTranscriptUrl(queryItem(), true)}>Open full transcript</a>
        </div>
      </Show>
      <Show when={started()}>
        <For each={VesCache.render.getChildren(vePath())()}>{childVe =>
          <VisualElement_Desktop visualElement={childVe.get()} suppressLocalShadow={true} />
        }</For>
      </Show>
    </>
  );
}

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

import type { VisualElementPath } from "../layout/visual-element";
import { arrangeNow, requestArrange } from "../layout/arrange";
import { markChildrenLoadAsInitiatedOrComplete } from "../layout/load";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { batch, createEffect, createRoot, createSignal } from "solid-js";
import { asAttachmentsItem, isAttachmentsItem } from "./base/attachments-item";
import { asContainerItem, isContainer } from "./base/container-item";
import { CompositeFlags, PageFlags } from "./base/flags-item";
import { ClientOnlyItemKind, Item, PinnedTo } from "./base/item";
import { ItemFns } from "./base/item-polymorphism";
import { TableFns, asTableItem, isTable } from "./table-item";
import { CompositeFns, asCompositeItem, isComposite } from "./composite-item";
import { NoteFns, NoteInlineMarkFlags } from "./note-item";
import { isPlaceholder } from "./placeholder-item";
import { ArrangeAlgorithm, PageFns, PageItem, asPageItem, isPage } from "./page-item";
import { ensureQueryEntryUnderQueries } from "./query-entry";
import { QueryItem, isQueryItem } from "./query-item";
import { getChatRuntime, updateChatRuntime } from "./chat-runtime";
import {
  ensureQueryConfigurationReady,
  restoreQueryConfiguration,
  setQueryConfigurationCapability,
  snapshotQueryChatSettings,
  updateQueryConfiguration,
} from "./query-configuration-state";
import { clearQueryChatCompletedActivityUi } from "./query-chat-activity-ui";
import { queryConfigurationUnavailableReason, refreshQueryConfigurationAvailability } from "./query-configuration-availability";
import {
  ChatStreamControl,
  ChatSubmissionRejectedError,
  ChatTranscriptConflictError,
  requestContainerSyncSoon,
  server,
  type ChatModelSelection,
  type ChatRequest,
  type ChatSkillMention,
  type ChatStreamEvent,
  type ChatStreamConnectionState,
  type ChatSentFrom,
  type ChatStreamPhase,
  type LoadChatAttachment,
  type LoadChatResponse,
  type LoadChatTurn,
} from "../server";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import {
  type ChatCapability,
  type ChatRuntime,
  type QueryChatActivityModelRound,
  type QueryChatActivityToolCall,
  type QueryChatCompletedActivity,
  type QueryChatOutcomeActivity,
  type QueryChatUserTurn,
} from "../store/StoreProvider_PerItem";
import { compareOrderings, newOrdering, newOrderingAtEnd } from "../util/ordering";
import { EMPTY_UID, Uid, newUid } from "../util/uid";
import {
  ChatDraftAttachment,
  chatAttachmentSizeBytes,
  createChatAttachmentItem,
  estimateChatAttachmentTokens,
} from "./chat-attachment";
import { seedChatAttachmentContent } from "./text-document";

function markAsQueryChatPage(item: Item): void {
  item.clientOnly = true;
  item.clientOnlyKind = ClientOnlyItemKind.QueryChatPage;
  makeQueryChatItemReadOnly(item);
}

function makeQueryChatItemReadOnly(item: Item): void {
  item.capabilities = {
    edit: false,
    move: false,
    copy: false,
    resize: false,
  };
}

/**
 * A turn, or anything in one, such as a table in an answer, can be copied out of the chat by dragging it from its handle,
 * as from a markdown document; nothing in the chat can be moved. Not an empty table cell (a placeholder), which markdown
 * documents don't make copyable either.
 */
function makeQueryChatTurnCopyable(item: Item): void {
  if (isPlaceholder(item)) { return; }
  item.capabilities = { ...item.capabilities, copy: true };
}

export type ChatStreamingToolCall = QueryChatActivityToolCall;
export type ChatStreamingModelRound = QueryChatActivityModelRound;

export interface ChatStreamingState {
  requestId: string,
  phase: ChatStreamPhase,
  statusText: string,
  rounds: Array<ChatStreamingModelRound>,
  answerPreview: string,
  startedAt: number,
  errorMessage: string | null,
  connectionState?: ChatStreamConnectionState,
  endedAt?: number | null,
  pendingApprovals?: Array<string>,
  cancellationRequested?: boolean,
  recoveryError?: string,
}

const chatStreamingStateByQueryId = new Map<Uid, ChatStreamingState>();
const [chatStreamingStateRevision, setChatStreamingStateRevision] = createSignal(0, { equals: false });

interface ActiveQueryChatRequest {
  requestId: string,
  controller: AbortController,
  control: ChatStreamControl,
  approvals: Set<string>,
}

// Sessions belong to the query rather than a mounted Query component: navigation and another rendering of
// the same item share its activity. Explicit view clearing/account teardown detaches; only Stop cancels.
const activeQueryChatRequestByQueryId = new Map<Uid, ActiveQueryChatRequest>();

interface BufferedChatTextDelta {
  type: "reasoning_delta" | "answer_delta",
  round: number,
  text: string,
}

interface BufferedChatTextDeltas {
  requestId: string,
  deltas: Array<BufferedChatTextDelta>,
  animationFrameId: number | null,
}

const bufferedChatTextDeltasByQueryId = new Map<Uid, BufferedChatTextDeltas>();

export function chatStreamingStateForQuery(queryId: Uid): ChatStreamingState | null {
  chatStreamingStateRevision();
  return chatStreamingStateByQueryId.get(queryId) ?? null;
}

function setQueryChatStreamingState(queryId: Uid, state: ChatStreamingState): void {
  chatStreamingStateByQueryId.set(queryId, state);
  setChatStreamingStateRevision(chatStreamingStateRevision() + 1);
}

function discardBufferedChatTextDeltas(queryId: Uid, requestId?: string): void {
  const buffered = bufferedChatTextDeltasByQueryId.get(queryId);
  if (buffered == null || (requestId != null && buffered.requestId != requestId)) {
    return;
  }
  if (buffered.animationFrameId != null) {
    window.cancelAnimationFrame(buffered.animationFrameId);
  }
  bufferedChatTextDeltasByQueryId.delete(queryId);
}

function clearQueryChatStreamingState(queryId: Uid, requestId?: string): void {
  discardBufferedChatTextDeltas(queryId, requestId);
  const current = chatStreamingStateByQueryId.get(queryId);
  if (current == null || (requestId != null && current.requestId != requestId)) {
    return;
  }
  chatStreamingStateByQueryId.delete(queryId);
  setChatStreamingStateRevision(chatStreamingStateRevision() + 1);
}

export function cancelQueryChatRequest(queryId: Uid): boolean {
  const activeRequest = activeQueryChatRequestByQueryId.get(queryId);
  const current = chatStreamingStateByQueryId.get(queryId);
  if (activeRequest == null || current == null || current.requestId != activeRequest.requestId) {
    return false;
  }
  if (current.phase == "complete" || current.phase == "cancelled" || current.phase == "error") {
    return false;
  }

  setQueryChatStreamingState(queryId, { ...current, cancellationRequested: true });
  activeRequest.control.cancel();
  return true;
}

export function chatSteerBlockedReason(state: ChatStreamingState | null, draft: ChatRuntime["draft"]): string | null {
  if (draft.steering()) { return "Sending your message…"; }
  if (state?.connectionState != "connected" || state.cancellationRequested ||
      ["materializing", "complete", "cancelled", "error"].includes(state.phase)) {
    return "Wait for the response to connect or finish.";
  }
  if (draft.pending() || draft.attachments().length || draft.skills().mentions.length) {
    return "Steering takes text only. Send attachments and skills after the response finishes.";
  }
  return null;
}

function chatPromptRoot(chat: ChatRuntime["transcript"], requestId: string): Uid | undefined {
  return chat.rootItemIds.find(id => chat.userTurns[id]?.requestId == requestId);
}

export async function steerQueryChat(store: StoreContextModel, item: QueryItem, draft: ChatRuntime["draft"]): Promise<void> {
  const state = chatStreamingStateForQuery(item.id);
  if (!state || !canContinueQueryChat(store, item) || draft.steering()) { return; }
  const reason = chatSteerBlockedReason(state, draft);
  if (reason) { showChatMessage(store, reason, TransientMessageType.Info); return; }
  const text = draft.text().trim();
  if (!text) { return; }
  const active = activeQueryChatRequestByQueryId.get(item.id);
  const chat = () => getChatRuntime(store, item).transcript;
  const root = chatPromptRoot(chat(), state.requestId);
  if (!root || active?.requestId != state.requestId) { return; }
  const expected = chat().userTurns[root].steers.length;
  const generation = draft.generation();
  draft.setSteering(true);
  try {
    await server.steerChat(item.id, state.requestId, expected, text, active.controller.signal);
  } catch (error) {
    if (generation != draft.generation()) { return; }
    // The stream can finish (and abort its controller) before the HTTP acknowledgement arrives.
    if (chat().userTurns[root]?.steers[expected] != text) {
      showChatMessage(store, active.controller.signal.aborted ? "The response ended before steering."
        : error instanceof Error ? error.message : String(error), TransientMessageType.Error);
      return;
    }
  } finally {
    if (generation == draft.generation()) { draft.setSteering(false); }
  }
  if (generation == draft.generation() && draft.text().trim() == text) {
    draft.setText("");
    draft.setSkills({ text: "", mentions: [] });
  }
}

/** Clearing a view only detaches this viewer. Stop is a separate, explicit server operation. */
function detachQueryChatRequest(queryId: Uid): void {
  const active = activeQueryChatRequestByQueryId.get(queryId);
  activeQueryChatRequestByQueryId.delete(queryId);
  active?.controller.abort();
  discardBufferedChatTextDeltas(queryId);
}

/** Store teardown precedes logout's HTTP acknowledgement; detach before the emptied store can be repopulated. */
export function clearQueryChatSessions(): void {
  const queryIds = new Set([...activeQueryChatRequestByQueryId.keys(), ...queryChatLoads.keys(), ...chatStreamingStateByQueryId.keys()]);
  for (const queryId of queryIds) {
    queryChatGenerations.set(queryId, (queryChatGenerations.get(queryId) ?? 0) + 1);
    detachQueryChatRequest(queryId);
    clearQueryChatStreamingState(queryId);
  }
  queryChatLoads.clear();
}

export function queryChatConnectionStatus(state: ChatStreamingState): string {
  if (["complete", "cancelled", "error"].includes(state.phase)) { return state.statusText; }
  if (state.cancellationRequested) {
    return state.connectionState == "reconnecting" ? "Stop pending — reconnecting…" : "Stopping…";
  }
  if (state.recoveryError) { return `Unable to reconnect: ${state.recoveryError}. Retrying…`; }
  if (state.connectionState == "reconnecting") { return "Reconnecting…"; }
  if (state.connectionState == "connecting") { return "Connecting…"; }
  return state.statusText;
}

export async function submitQueryChatToolApproval(
  requestId: string,
  callId: string,
  approved: boolean,
  allowTopic?: string,
): Promise<boolean> {
  const entry = [...activeQueryChatRequestByQueryId].find(([, active]) => active.requestId == requestId);
  if (entry == null) { return false; }
  const [queryId, active] = entry;
  const state = chatStreamingStateByQueryId.get(queryId);
  if (active.approvals.has(callId) || active.control.cancellationRequested ||
      state?.connectionState != "connected" || !state.pendingApprovals?.includes(callId)) { return false; }
  active.approvals.add(callId);
  try {
    // A lost acknowledgement says nothing about whether the decision was applied. Never resend it;
    // reconnect and let an authoritative snapshot decide whether the buttons can become usable again.
    try {
      await server.submitChatToolApproval({ requestId, callId, approved, allowTopic },
        AbortSignal.any([active.controller.signal, AbortSignal.timeout(45_000)]));
    } catch (error) {
      console.warn("Chat approval acknowledgement unavailable; refreshing the run:", error);
    }
    if (activeQueryChatRequestByQueryId.get(queryId) != active) { return false; }
    await active.control.refresh();
    const current = chatStreamingStateByQueryId.get(queryId);
    return activeQueryChatRequestByQueryId.get(queryId) == active && !active.control.cancellationRequested &&
      current?.pendingApprovals?.includes(callId) == true;
  } finally {
    active.approvals.delete(callId);
  }
}

function chatStatusTextFromEvent(event: ChatStreamEvent): string {
  switch (event.type) {
    case "snapshot":
      return event.snapshot.statusText;
    case "status":
      return event.text;
    case "steered":
      return "Applying your message";
    case "model_round_started":
      return "Asking model";
    case "reasoning_delta":
      return "Thinking";
    case "answer_delta":
      return "Answering";
    case "tool_approval_required":
      if (event.name == "web_search") {
        return "Waiting to search the web";
      }
      if (event.name == "web_fetch") {
        return "Waiting to fetch page";
      }
      return "Waiting for approval";
    case "tool_call_started":
      if (event.name == "infumap_search" || event.name == "find" || event.name == "lexical_search") {
        return "Finding items";
      }
      if (event.name == "search_text") {
        return "Searching source text";
      }
      if (event.name == "infumap_get_fragment") {
        return "Reading Infumap item";
      }
      if (event.name == "infumap_help") {
        return "Reading Infumap help";
      }
      if (event.name == "infumap_add") {
        return "Adding to Infumap";
      }
      if (event.name == "infumap_import") {
        return "Importing into Infumap";
      }
      if (event.name == "infumap_update") {
        return "Changing Infumap items";
      }
      if (event.name == "infumap_apply") {
        return "Applying recipe";
      }
      if (event.name == "infumap_work") {
        return "Working with work items";
      }
      if (event.name == "web_search") {
        return "Searching the web";
      }
      if (event.name == "web_fetch") {
        return "Fetching page";
      }
      return `Running ${event.name}`;
    case "tool_call_finished":
      if (event.name == "infumap_search" || event.name == "find" || event.name == "lexical_search") {
        return "Find complete";
      }
      if (event.name == "search_text") {
        return "Search complete";
      }
      if (event.name == "infumap_get_fragment") {
        return "Item read";
      }
      return event.summary;
    case "context_tokens":
    case "turn_accepted":
    case "transcript_conflict":
      return "";
    case "materializing":
      return "Adding response";
    case "final_items":
      return "Adding response";
    case "cancelled":
      return "Chat cancelled";
    case "error":
      return event.message.trim() == "" ? "Chat failed" : event.message;
  }
}

function emptyStreamingModelRound(number: number): ChatStreamingModelRound {
  return { number, reasoning: "", answer: "", toolCalls: [], complete: false };
}

function updateStreamingModelRound(
  rounds: Array<ChatStreamingModelRound>,
  roundNumber: number,
  update: (round: ChatStreamingModelRound) => ChatStreamingModelRound,
): Array<ChatStreamingModelRound> {
  const existingIndex = rounds.findIndex(round => round.number == roundNumber);
  if (existingIndex == -1) {
    return [...rounds, update(emptyStreamingModelRound(roundNumber))];
  }
  return rounds.map((round, index) => index == existingIndex ? update(round) : round);
}

function completeStreamingModelRounds(rounds: Array<ChatStreamingModelRound>): Array<ChatStreamingModelRound> {
  return rounds.map(round => round.complete ? round : { ...round, complete: true });
}

function updateStreamingToolCall(
  toolCalls: Array<ChatStreamingToolCall>,
  updated: ChatStreamingToolCall,
): Array<ChatStreamingToolCall> {
  const existingIndex = toolCalls.findIndex(toolCall => toolCall.callId == updated.callId);
  return existingIndex == -1
    ? [...toolCalls, updated]
    : toolCalls.map((toolCall, index) => index == existingIndex ? updated : toolCall);
}

function reduceQueryChatStreamEvent(current: ChatStreamingState, event: ChatStreamEvent): ChatStreamingState {
  if (event.type == "context_tokens" || event.type == "turn_accepted" || event.type == "transcript_conflict") {
    return current;
  }
  const statusText = chatStatusTextFromEvent(event);
  let next: ChatStreamingState;
  switch (event.type) {
    case "snapshot": {
      const snapshot = event.snapshot;
      return {
        ...current,
        phase: snapshot.phase == "interrupted" ? "error" : snapshot.phase,
        statusText: snapshot.statusText,
        rounds: snapshot.rounds,
        answerPreview: snapshot.answerPreview,
        startedAt: snapshot.startedAt,
        endedAt: snapshot.endedAt,
        errorMessage: snapshot.errorMessage,
        pendingApprovals: snapshot.pendingApprovals,
        cancellationRequested: current.cancellationRequested || snapshot.cancellationRequested,
        recoveryError: undefined,
      };
    }
    case "status": {
      const update = event.privacy;
      next = { ...current, statusText };
      const response = event.response;
      if (response != null) {
        next.rounds = updateStreamingModelRound(current.rounds, response.round, round => ({ ...round, info: response.info }));
      } else if (update?.type == "reviewed") {
        next.rounds = updateStreamingModelRound(current.rounds, update.review.round, round => ({
          ...round, privacyReview: update.review,
        }));
      } else if (update?.type == "approval") {
        next.rounds = updateStreamingModelRound(current.rounds, update.round, round => {
          const review = round.privacyReview;
          if (!review) { return round; }
          const calls = review.calls.map(call => call.callId == update.callId ? { ...call, approval: update.outcome } : call);
          return { ...round, privacyReview: { ...review, calls } };
        });
      }
      break;
    }
    case "steered":
      next = { ...current, phase: "thinking", statusText, answerPreview: "" };
      break;
    case "model_round_started":
      next = {
        ...current,
        phase: "thinking",
        statusText,
        rounds: updateStreamingModelRound(
          completeStreamingModelRounds(current.rounds),
          event.round,
          round => ({ ...round, info: event.info, complete: false }),
        ),
        answerPreview: "",
      };
      break;
    case "reasoning_delta":
      next = {
        ...current,
        phase: "thinking",
        statusText,
        rounds: updateStreamingModelRound(current.rounds, event.round, round => ({
          ...round,
          reasoning: round.reasoning + event.text,
        })),
      };
      break;
    case "answer_delta":
      next = {
        ...current,
        phase: "answering",
        statusText,
        rounds: updateStreamingModelRound(current.rounds, event.round, round => ({
          ...round,
          answer: round.answer + event.text,
        })),
        answerPreview: current.answerPreview + event.text,
      };
      break;
    case "tool_approval_required":
      next = {
        ...current,
        phase: "awaiting_approval",
        statusText,
        rounds: updateStreamingModelRound(current.rounds, event.round, round => ({
          ...round,
          complete: true,
          toolCalls: updateStreamingToolCall(round.toolCalls, {
            callId: event.callId,
            name: event.name,
            status: "awaiting_approval",
            source: event.source,
            summary: null,
            arguments: event.arguments,
            query: event.query,
            url: event.url,
            preview: event.preview,
          }),
        })),
      };
      break;
    case "tool_call_started":
      next = {
        ...current,
        phase: "using_tools",
        statusText,
        rounds: updateStreamingModelRound(current.rounds, event.round, round => {
          const existing = round.toolCalls.find(toolCall => toolCall.callId == event.callId);
          return {
            ...round,
            complete: true,
            toolCalls: updateStreamingToolCall(round.toolCalls, {
              callId: event.callId,
              name: event.name,
              status: "running",
              source: existing?.source,
              summary: null,
              arguments: event.arguments ?? existing?.arguments,
              query: existing?.query,
              url: existing?.url,
            }),
          };
        }),
      };
      break;
    case "tool_call_finished":
      next = {
        ...current,
        phase: "using_tools",
        statusText,
        rounds: updateStreamingModelRound(current.rounds, event.round, round => {
          const existingIndex = round.toolCalls.findIndex(toolCall => toolCall.callId == event.callId);
          const existing = existingIndex == -1 ? null : round.toolCalls[existingIndex];
          const completed = {
            callId: event.callId,
            name: event.name,
            status: "complete" as const,
            source: existing?.source,
            summary: event.summary,
            arguments: existing?.arguments ?? event.arguments,
            query: existing?.query,
            url: existing?.url,
            durationMs: event.durationMs,
            resultPreview: event.resultPreview,
          };
          return {
            ...round,
            complete: true,
            toolCalls: updateStreamingToolCall(round.toolCalls, completed),
          };
        }),
      };
      break;
    case "materializing":
      next = {
        ...current,
        phase: "materializing",
        statusText,
        rounds: completeStreamingModelRounds(current.rounds),
      };
      break;
    case "final_items":
      next = {
        ...current,
        phase: "complete",
        statusText,
        rounds: completeStreamingModelRounds(current.rounds),
        answerPreview: event.text,
      };
      break;
    case "cancelled":
      next = {
        ...current,
        phase: "cancelled",
        statusText,
        rounds: completeStreamingModelRounds(current.rounds),
      };
      break;
    case "error":
      next = {
        ...current,
        phase: "error",
        statusText,
        rounds: completeStreamingModelRounds(current.rounds),
        errorMessage: event.message,
      };
      break;
  }
  if (event.type == "tool_approval_required") {
    next.pendingApprovals = [...(current.pendingApprovals ?? []).filter(id => id != event.callId), event.callId];
  } else if (event.type == "tool_call_started" || event.type == "tool_call_finished") {
    next.pendingApprovals = current.pendingApprovals?.filter(id => id != event.callId);
  }
  return next;
}

function flushBufferedChatTextDeltas(queryId: Uid, requestId: string): void {
  const buffered = bufferedChatTextDeltasByQueryId.get(queryId);
  if (buffered == null || buffered.requestId != requestId) {
    return;
  }
  if (buffered.animationFrameId != null) {
    window.cancelAnimationFrame(buffered.animationFrameId);
  }
  bufferedChatTextDeltasByQueryId.delete(queryId);

  const current = chatStreamingStateByQueryId.get(queryId);
  if (current == null || current.requestId != requestId) {
    return;
  }
  const next = buffered.deltas.reduce<ChatStreamingState>((state, delta) => reduceQueryChatStreamEvent(state, {
    requestId,
    type: delta.type,
    round: delta.round,
    text: delta.text,
  }), current);
  setQueryChatStreamingState(queryId, next);
}

function bufferQueryChatTextDelta(
  queryId: Uid,
  event: Extract<ChatStreamEvent, { type: "reasoning_delta" | "answer_delta" }>,
): void {
  let buffered = bufferedChatTextDeltasByQueryId.get(queryId);
  if (buffered == null || buffered.requestId != event.requestId) {
    discardBufferedChatTextDeltas(queryId);
    buffered = { requestId: event.requestId, deltas: [], animationFrameId: null };
    bufferedChatTextDeltasByQueryId.set(queryId, buffered);
  }

  const last = buffered.deltas.at(-1);
  if (last?.type == event.type && last.round == event.round) {
    last.text += event.text;
  } else {
    buffered.deltas.push({ type: event.type, round: event.round, text: event.text });
  }
  if (buffered.animationFrameId == null) {
    buffered.animationFrameId = window.requestAnimationFrame(() => {
      flushBufferedChatTextDeltas(queryId, event.requestId);
    });
  }
}

function applyQueryChatStreamEvent(queryId: Uid, event: ChatStreamEvent): void {
  let current = chatStreamingStateByQueryId.get(queryId);
  if (current == null || current.requestId != event.requestId) {
    throw new Error("Received a chat stream event without a matching active request.");
  }
  if (event.type == "context_tokens" || event.type == "turn_accepted" || event.type == "transcript_conflict") {
    return;
  }

  if (event.type == "snapshot") {
    // The snapshot already includes deltas queued by the previous connection. Flushing those animation frames
    // after replacement would append old text twice, so discard them before applying authoritative state.
    discardBufferedChatTextDeltas(queryId, event.requestId);
    setQueryChatStreamingState(queryId, reduceQueryChatStreamEvent(current, event));
    return;
  }

  if (event.type == "reasoning_delta" || event.type == "answer_delta") {
    const targetPhase: ChatStreamPhase = event.type == "reasoning_delta" ? "thinking" : "answering";
    if (current.phase != targetPhase) {
      flushBufferedChatTextDeltas(queryId, event.requestId);
      current = chatStreamingStateByQueryId.get(queryId);
      if (current == null || current.requestId != event.requestId) {
        throw new Error("Chat streaming state changed while flushing text deltas.");
      }
      setQueryChatStreamingState(queryId, reduceQueryChatStreamEvent(current, event));
    } else {
      bufferQueryChatTextDelta(queryId, event);
    }
    return;
  }

  flushBufferedChatTextDeltas(queryId, event.requestId);
  current = chatStreamingStateByQueryId.get(queryId);
  if (current == null || current.requestId != event.requestId) {
    throw new Error("Chat streaming state changed while flushing text deltas.");
  }
  setQueryChatStreamingState(queryId, reduceQueryChatStreamEvent(current, event));
}

function queryChatRootIds(store: StoreContextModel, queryItem: QueryItem): Array<Uid> {
  return getChatRuntime(store, queryItem).transcript.rootItemIds ?? [];
}

function textCharCount(text: string): number {
  return [...text].length;
}

function estimateTextTokens(text: string): number {
  return text == "" ? 0 : Math.floor((textCharCount(text) + 3) / 4);
}

function setQueryChatContextTokens(
  store: StoreContextModel,
  queryItem: QueryItem,
  tokens: number,
  exact: boolean,
): void {
  updateChatRuntime(store, queryItem, current => ({
    ...current,
    transcript: {
      ...current.transcript,
      contextTokens: tokens,
      contextTokensExact: exact,
    },
  }));
}

export function queryChatContextTokenDisplay(
  store: StoreContextModel,
  queryItem: QueryItem,
  draftText: string,
  draftAttachments: Array<ChatDraftAttachment> = [],
): { tokens: number, label: string, exact: boolean } | null {
  const draft = draftText.trim();
  const stored = getChatRuntime(store, queryItem).transcript;
  const useStored = stored.contextTokens != null && draft == "" && draftAttachments.length == 0;
  // The client keeps no model history, so a draft is estimated on top of the last count the server reported.
  const tokens = useStored
    ? stored.contextTokens!
    : (stored.contextTokens ?? 0) + estimateTextTokens(draft) + estimateChatAttachmentTokens(draftAttachments);
  const exact = useStored && stored.contextTokensExact;
  if (tokens <= 0 && !exact) {
    return null;
  }
  const formatted = tokens.toLocaleString("en-US");
  return {
    tokens,
    label: exact ? `${formatted} tokens` : `~${formatted} tokens`,
    exact,
  };
}

function setQueryChatRootIds(store: StoreContextModel, queryItem: QueryItem, rootItemIds: Array<Uid>): void {
  updateChatRuntime(store, queryItem, current => ({
    ...current,
    transcript: {
      ...current.transcript,
      rootItemIds,
    },
  }));
  const pageId = getChatRuntime(store, queryItem).transcript.pageId;
  const page = pageId == null ? null : itemState.get(pageId);
  if (page != null && isPage(page)) {
    asPageItem(page).computed_children = [...rootItemIds];
  }
}

function markChatStarted(store: StoreContextModel, item: QueryItem): void {
  updateChatRuntime(store, item, current => ({ ...current, started: true, initialText: "" }));
}

export function prepareNewChat(store: StoreContextModel, item: QueryItem): void {
  clearQueryChat(store, item);
  ensureTemporaryQueryChatPage(store, item);
  markChatStarted(store, item);
}

/** Returns false if the message was not recorded, and should be given back to the user as a draft. */
export async function startQueryChat(
  store: StoreContextModel,
  queryItem: QueryItem,
  initialText: string,
  queryItemPath: VisualElementPath,
  attachments: Array<ChatDraftAttachment> = [],
  skillMentions: Array<ChatSkillMention> = [],
  sentFromPageId: Uid | null = null,
): Promise<boolean> {
  prepareNewChat(store, queryItem);
  store.history.setFocus(queryItemPath);
  store.overlay.autoFocusChatInput.set(true);
  arrangeNow(store, "query-start-chat");
  return await submitQueryChatMessage(store, queryItem, initialText, attachments, skillMentions, sentFromPageId);
}

/** Whether a query item is an existing conversation rather than New Chat. */
export function isQueryChatHistoryEntry(store: StoreContextModel, queryItem: QueryItem): boolean {
  return canContinueQueryChat(store, queryItem) && queryItem.pinnedTo != PinnedTo.Top;
}

function ensureTemporaryQueryChatPage(store: StoreContextModel, queryItem: QueryItem): PageItem {
  const runtime = getChatRuntime(store, queryItem);
  const pageId = runtime.transcript.pageId ?? newUid();
  if (runtime.transcript.pageId == null) {
    updateChatRuntime(store, queryItem, current => ({
      ...current,
      transcript: {
        ...current.transcript,
        pageId,
      },
    }));
  }

  let pageItem = itemState.get(pageId);
  if (!pageItem || !isPage(pageItem)) {
    const temporaryPage = PageFns.create(
      queryItem.ownerId,
      queryItem.id,
      RelationshipToParent.Child,
      "",
      newOrdering(),
    );
    temporaryPage.id = pageId;
    temporaryPage.origin = null;
    temporaryPage.arrangeAlgorithm = ArrangeAlgorithm.Document;
    temporaryPage.flags |= PageFlags.HideDocumentTitle;
    temporaryPage.orderChildrenBy = "";
    temporaryPage.title = "";
    markAsQueryChatPage(temporaryPage);
    pageItem = itemState.upsertItemFromServerObject(PageFns.toObject(temporaryPage), null);
  }

  const page = asPageItem(pageItem);
  page.origin = null;
  page.parentId = queryItem.id;
  page.relationshipToParent = RelationshipToParent.Child;
  page.arrangeAlgorithm = ArrangeAlgorithm.Document;
  page.flags = (page.flags | PageFlags.HideDocumentTitle) &
    ~PageFlags.EmbeddedInteractive &
    ~PageFlags.HideEmbeddedInteractiveTitle;
  page.orderChildrenBy = "";
  page.title = "";
  page.childrenLoaded = true;
  page.computed_children = [...queryChatRootIds(store, queryItem)];
  page.computed_attachments = [];
  markAsQueryChatPage(page);
  markChildrenLoadAsInitiatedOrComplete(page.id);
  return page;
}

export function queryChatCapabilities(store: StoreContextModel, queryItem: QueryItem): Array<ChatCapability> {
  return [...getChatRuntime(store, queryItem).configuration.capabilities];
}

export function queryChatUsesInfumapData(store: StoreContextModel, queryItem: QueryItem): boolean {
  return queryChatCapabilities(store, queryItem).includes("infumap_data");
}

export function queryChatUsesCapability(
  store: StoreContextModel,
  queryItem: QueryItem,
  capability: ChatCapability,
): boolean {
  return queryChatCapabilities(store, queryItem).includes(capability);
}

export function setQueryChatUsesInfumapData(
  store: StoreContextModel,
  queryItem: QueryItem,
  enabled: boolean,
): void {
  setQueryConfigurationCapability(store, queryItem, "infumap_data", enabled);
}

export function setQueryChatUsesCapability(
  store: StoreContextModel,
  queryItem: QueryItem,
  capability: ChatCapability,
  enabled: boolean,
): void {
  setQueryConfigurationCapability(store, queryItem, capability, enabled);
}

/** The exact selection in this query, including unresolved provider/model references. */
export function queryChatModelSelection(store: StoreContextModel, queryItem: QueryItem): ChatModelSelection | null {
  const selection = getChatRuntime(store, queryItem).configuration.model;
  return selection == null ? null : { ...selection };
}

/** Sets this query's model without changing its applied profile or the default profile. */
export function setQueryChatModelSelection(
  store: StoreContextModel,
  queryItem: QueryItem,
  selection: ChatModelSelection | null,
): void {
  updateQueryConfiguration(store, queryItem, { model: selection });
}

function queryChatRootOrderings(store: StoreContextModel, queryItem: QueryItem): Array<Uint8Array> {
  return queryChatRootIds(store, queryItem)
    .map(id => itemState.get(id)?.ordering)
    .filter((ordering): ordering is Uint8Array => ordering != null);
}

function createTurnComposite(
  ownerId: Uid,
  parentId: Uid,
  title: string,
  ordering: Uint8Array,
  clientOnly: boolean,
) {
  const composite = CompositeFns.create(ownerId, parentId, RelationshipToParent.Child, ordering);
  composite.title = title;
  composite.flags |= CompositeFlags.ShowTitle;
  composite.childrenLoaded = true;
  if (clientOnly) {
    composite.clientOnly = true;
    makeQueryChatItemReadOnly(composite);
  }
  markChildrenLoadAsInitiatedOrComplete(composite.id);
  itemState.add(composite);
  return composite;
}

function createTurnNote(
  ownerId: Uid,
  parentId: Uid,
  text: string,
  ordering: Uint8Array,
  clientOnly: boolean,
) {
  const note = NoteFns.create(ownerId, parentId, RelationshipToParent.Child, text, ordering);
  if (clientOnly) {
    note.clientOnly = true;
    makeQueryChatItemReadOnly(note);
  }
  itemState.add(note);
  return note;
}

/** A "You" composite: the message's attachments, as text items, then its text, then the page it was sent from. */
function addLocalQueryUserTurn(
  store: StoreContextModel,
  queryItem: QueryItem,
  requestId: string,
  text: string,
  attachments: Array<LoadChatAttachment>,
  sentFrom: ChatSentFrom | null = null,
  sourcePageId: Uid | null = sentFrom?.itemId ?? null,
): Array<Item> {
  const chatPage = ensureTemporaryQueryChatPage(store, queryItem);
  const composite = createTurnComposite(
    queryItem.ownerId,
    chatPage.id,
    "You",
    newOrderingAtEnd(queryChatRootOrderings(store, queryItem)),
    true,
  );
  makeQueryChatTurnCopyable(composite);
  const items: Array<Item> = [composite];
  setQueryChatUserTurn(store, queryItem, composite.id, { requestId, sourcePageId, text, attachments, steers: [] });
  for (const attachment of attachments) {
    if (attachment.inlineSkill) { continue; }
    items.push(addLocalQueryAttachment(queryItem, composite.id, itemState.newOrderingAtEndOfChildren(composite.id), attachment));
  }
  if (text != "") {
    const note = createTurnNote(
      queryItem.ownerId,
      composite.id,
      text,
      itemState.newOrderingAtEndOfChildren(composite.id),
      true,
    );
    makeQueryChatTurnCopyable(note);
    items.push(note);
  }
  if (sentFrom != null) {
    const prefix = "from ";
    const note = createTurnNote(
      queryItem.ownerId,
      composite.id,
      prefix + sentFrom.title,
      itemState.newOrderingAtEndOfChildren(composite.id),
      true,
    );
    const end = prefix.length + sentFrom.title.length;
    note.urls = [{ start: prefix.length, end, url: `infumap://${sentFrom.itemId}` }];
    note.inlineMarks = [{ start: 0, end, flags: NoteInlineMarkFlags.Italic }];
    items.push(note);
  }
  setQueryChatRootIds(store, queryItem, [...queryChatRootIds(store, queryItem), composite.id]);
  return items;
}

function addLocalQueryAttachment(
  queryItem: QueryItem, compositeId: Uid, ordering: Uint8Array, attachment: LoadChatAttachment,
): Item {
  const attachmentItem = createChatAttachmentItem(queryItem.ownerId, compositeId, ordering, attachment, queryItem.id, queryItem.origin);
  attachmentItem.clientOnly = true;
  makeQueryChatItemReadOnly(attachmentItem);
  makeQueryChatTurnCopyable(attachmentItem);
  itemState.add(attachmentItem);
  return attachmentItem;
}

function setQueryChatUserTurn(
  store: StoreContextModel, queryItem: QueryItem, rootId: Uid,
  turn: QueryChatUserTurn,
): void {
  updateChatRuntime(store, queryItem, current => ({
    ...current,
    transcript: { ...current.transcript, userTurns: { ...current.transcript.userTurns, [rootId]: turn } },
  }));
}

/** Keep each correction in the original You composite, so copying and deleting still operate on whole turns. */
function addChatSteers(store: StoreContextModel, item: QueryItem, rootId: Uid, steers: string[]): void {
  const turn = getChatRuntime(store, item).transcript.userTurns[rootId];
  if (!turn || steers.length <= turn.steers.length) { return; }
  for (const text of steers.slice(turn.steers.length)) {
    const note = createTurnNote(item.ownerId, rootId, "↳ " + text, itemState.newOrderingAtEndOfChildren(rootId), true);
    makeQueryChatTurnCopyable(note);
  }
  setQueryChatUserTurn(store, item, rootId, { ...turn, steers });
  requestArrange(store, "query-chat-steered");
}

/** Items read by the server go before the user's pasted attachments. */
function addResolvedAttachmentsToLocalUserTurn(
  store: StoreContextModel, queryItem: QueryItem, compositeId: Uid, attachments: Array<LoadChatAttachment>,
): void {
  if (attachments.length == 0 || itemState.get(compositeId) == null) { return; }
  const turn = getChatRuntime(store, queryItem).transcript.userTurns[compositeId];
  setQueryChatUserTurn(store, queryItem, compositeId, { ...turn, attachments: [...attachments, ...turn.attachments] });
  for (const attachment of [...attachments].reverse()) {
    if (attachment.inlineSkill) { continue; }
    addLocalQueryAttachment(queryItem, compositeId, itemState.newOrderingAtBeginningOfChildren(compositeId), attachment);
  }
  requestArrange(store, "query-chat-resolved-attachments");
}

function prepareReturnedItem(item: Item, clientOnly: boolean): void {
  if (clientOnly) {
    item.clientOnly = true;
    makeQueryChatItemReadOnly(item);
  }
  if (isContainer(item)) {
    const container = asContainerItem(item);
    container.computed_children = [];
    container.childrenLoaded = true;
    markChildrenLoadAsInitiatedOrComplete(item.id);
  }
  if (isAttachmentsItem(item)) {
    asAttachmentsItem(item).computed_attachments = [];
  }
}

interface StagedQueryChatItems {
  itemsInInsertionOrder: Array<Item>,
  rootIds: Array<Uid>,
}

function stageServerReturnedQueryItems(
  store: StoreContextModel,
  queryItem: QueryItem,
  itemObjects: Array<object>,
): StagedQueryChatItems {
  const chatPage = ensureTemporaryQueryChatPage(store, queryItem);
  const returnedItems = itemObjects.map(itemObject => ItemFns.fromObject(itemObject, null));
  if (returnedItems.length == 0) {
    throw new Error("The assistant returned no items.");
  }

  const itemsById = new Map<Uid, Item>();
  for (const item of returnedItems) {
    if (item.id == EMPTY_UID) {
      throw new Error("The assistant returned an item with an empty id.");
    }
    if (itemsById.has(item.id)) {
      throw new Error(`The assistant returned duplicate item id '${item.id}'.`);
    }
    if (itemState.get(item.id) != null) {
      throw new Error(`The assistant returned item id '${item.id}', which is already in use.`);
    }
    itemsById.set(item.id, item);
  }

  const roots = returnedItems.filter(item => item.parentId == null || item.parentId == EMPTY_UID);
  if (roots.length == 0) {
    throw new Error("The assistant item graph has no root.");
  }

  const rootIds = new Set(roots.map(root => root.id));
  const childrenByParentId = new Map<Uid, Array<Item>>();
  for (const item of returnedItems) {
    if (rootIds.has(item.id)) {
      continue;
    }
    const parent = item.parentId == null ? null : itemsById.get(item.parentId);
    if (parent == null) {
      throw new Error(`The assistant item '${item.id}' refers to missing parent '${item.parentId}'.`);
    }
    if (item.relationshipToParent == RelationshipToParent.Child) {
      if (!isContainer(parent)) {
        throw new Error(`The assistant item '${item.id}' has a parent that cannot contain children.`);
      }
    } else if (item.relationshipToParent == RelationshipToParent.Attachment) {
      if (!isAttachmentsItem(parent)) {
        throw new Error(`The assistant item '${item.id}' has a parent that cannot contain attachments.`);
      }
    } else {
      throw new Error(`The assistant item '${item.id}' has an unsupported parent relationship.`);
    }
    childrenByParentId.set(parent.id, [...(childrenByParentId.get(parent.id) ?? []), item]);
  }

  let rootOrderings = queryChatRootOrderings(store, queryItem);
  for (const root of roots) {
    root.parentId = chatPage.id;
    root.relationshipToParent = RelationshipToParent.Child;
    root.ordering = newOrderingAtEnd(rootOrderings);
    if (isComposite(root)) {
      asCompositeItem(root).flags |= CompositeFlags.ShowTitle;
    }
    rootOrderings = [...rootOrderings, root.ordering];
  }

  const itemsInInsertionOrder: Array<Item> = [];
  const visit = (item: Item): void => {
    itemsInInsertionOrder.push(item);
    for (const child of childrenByParentId.get(item.id) ?? []) {
      visit(child);
    }
  };
  for (const root of roots) {
    visit(root);
  }
  if (itemsInInsertionOrder.length != returnedItems.length) {
    throw new Error("The assistant item graph contains a cycle or an unreachable item.");
  }

  // The server cannot measure text, so size its tables (which wrap the text of their rows) here.
  const byOrdering = (a: Item, b: Item) => compareOrderings(a.ordering, b.ordering);
  const childrenWithRelationship = (parentId: Uid, relationship: string) =>
    (childrenByParentId.get(parentId) ?? []).filter(child => child.relationshipToParent == relationship).sort(byOrdering);
  for (const item of returnedItems) {
    if (!isTable(item)) { continue; }
    TableFns.fitGeneratedTableHeight(asTableItem(item), childrenWithRelationship(item.id, RelationshipToParent.Child).map(row => ({
      item: row,
      attachments: childrenWithRelationship(row.id, RelationshipToParent.Attachment),
    })));
  }

  return { itemsInInsertionOrder, rootIds: roots.map(root => root.id) };
}

function cloneCompletedRounds(rounds: Array<ChatStreamingModelRound>): Array<ChatStreamingModelRound> {
  return rounds.map(round => ({
    ...round,
    toolCalls: round.toolCalls.map(toolCall => ({ ...toolCall })),
    complete: true,
  }));
}

interface QueryChatAssistantTurn {
  requestId: string,
  promptText: string,
  assistantText: string,
  rounds: Array<ChatStreamingModelRound>,
  startedAt: number,
  completedAt: number,
}

/** Adds an assistant turn's items to the chat view, with its activity for the turn dropdown. */
function insertQueryChatAssistantTurn(
  store: StoreContextModel,
  queryItem: QueryItem,
  itemObjects: Array<object>,
  turn: QueryChatAssistantTurn,
): Array<Item> {
  if (getChatRuntime(store, queryItem).transcript.turnActivities.some(activity => activity.requestId == turn.requestId)) {
    return [];
  }
  const staged = stageServerReturnedQueryItems(store, queryItem, itemObjects);
  const previousRuntime = getChatRuntime(store, queryItem);
  const previousRootIds = [...(previousRuntime.transcript.rootItemIds ?? [])];
  const nextRootIds = [...previousRootIds, ...staged.rootIds];
  const chatPage = ensureTemporaryQueryChatPage(store, queryItem);
  const insertedItems: Array<Item> = [];

  try {
    batch(() => {
      for (const item of staged.itemsInInsertionOrder) {
        prepareReturnedItem(item, true);
        makeQueryChatTurnCopyable(item);
        insertedItems.push(item);
        itemState.add(item);
      }

      chatPage.computed_children = [...nextRootIds];
      const completedActivity: QueryChatCompletedActivity = {
        requestId: turn.requestId,
        assistantRootIds: [...staged.rootIds],
        promptText: turn.promptText,
        assistantText: turn.assistantText,
        rounds: cloneCompletedRounds(turn.rounds),
        startedAt: turn.startedAt,
        completedAt: turn.completedAt,
      };
      updateChatRuntime(store, queryItem, current => ({
        ...current,
        transcript: {
          ...current.transcript,
          rootItemIds: nextRootIds,
          turnActivities: [...(current.transcript.turnActivities ?? []), completedActivity],
        },
      }));
    });
    } catch (error) {
    for (let i = insertedItems.length - 1; i >= 0; i--) {
      const item = insertedItems[i];
      if (itemState.get(item.id) == item) {
        try {
          itemState.delete(item.id);
        } catch (rollbackError) {
          console.error("Failed to roll back query chat item insertion:", rollbackError);
        }
      }
    }
    chatPage.computed_children = previousRootIds;
    throw error;
  }

  return insertedItems;
}

/** Keep the outcome visible beside the same expandable activity header as a finished answer. */
function addQueryChatOutcome(
  store: StoreContextModel, queryItem: QueryItem, turn: Omit<QueryChatOutcomeActivity, "assistantRootIds" | "assistantText">,
): void {
  const page = ensureTemporaryQueryChatPage(store, queryItem);
  const root = createTurnComposite(
    queryItem.ownerId, page.id, "Assistant", newOrderingAtEnd(queryChatRootOrderings(store, queryItem)), true,
  );
  createTurnNote(queryItem.ownerId, root.id, turn.outcome, itemState.newOrderingAtEndOfChildren(root.id), true);
  const activity: QueryChatOutcomeActivity = { ...turn, assistantRootIds: [root.id], assistantText: null };
  updateChatRuntime(store, queryItem, current => ({
    ...current,
    transcript: {
      ...current.transcript,
      rootItemIds: [...current.transcript.rootItemIds, root.id],
      turnActivities: [...current.transcript.turnActivities, activity],
    },
  }));
  page.computed_children = [...queryChatRootIds(store, queryItem)];
}

type UnsuccessfulStatus = Exclude<LoadChatTurn["status"], "completed" | "running">;

function queryChatOutcomeText(status: UnsuccessfulStatus, error: string | null): string {
  switch (status) {
    case "cancelled":
      return "Response stopped.";
    case "error":
      return error == null || error.trim() == "" ? "Response failed." : `Response failed: ${error}`;
    case "interrupted":
      return "Response interrupted: the server stopped while it was running.";
  }
}

/** Removes a root the client added, such as a user turn the server did not record. */
function removeQueryChatRoot(store: StoreContextModel, queryItem: QueryItem, rootId: Uid): void {
  const pageId = getChatRuntime(store, queryItem).transcript.pageId;
  itemState.pruneRelationshipSubtreeIfCurrent(rootId, pageId ?? queryItem.id, RelationshipToParent.Child);
  const userTurns = { ...getChatRuntime(store, queryItem).transcript.userTurns };
  delete userTurns[rootId];
  updateChatRuntime(store, queryItem, current => ({ ...current, transcript: { ...current.transcript, userTurns } }));
  setQueryChatRootIds(store, queryItem, queryChatRootIds(store, queryItem).filter(id => id != rootId));
}

/** On the first accepted turn, moves the current query into chat history and leaves a new query at the top. */
async function archiveQueryChatAfterFirstTurn(
  store: StoreContextModel,
  queryItemMaybeStale: QueryItem,
  isCurrent: () => boolean,
): Promise<void> {
  const user = store.user.getUserMaybe();
  if (user == null || queryItemMaybeStale.parentId != user.queriesPageId || !canContinueQueryChat(store, queryItemMaybeStale)) {
    return;
  }
  await ensureQueryEntryUnderQueries(store, user.queriesPageId, queryItemMaybeStale.id, isCurrent);
  if (!isCurrent()) { return; }
  requestArrange(store, "query-chat-new-query");
}

/**
 * Submits a turn of a live chat. Returns false if the message was not recorded, so the caller should give the text
 * back to the user as a draft: the transcript changed elsewhere (it has been reloaded), or the server refused the turn.
 */
export async function submitQueryChatMessage(
  store: StoreContextModel,
  queryItem: QueryItem,
  rawText: string,
  attachments: Array<ChatDraftAttachment> = [],
  skillMentions: Array<ChatSkillMention> = [],
  sentFromPageId: Uid | null = null,
): Promise<boolean> {
  if (!canContinueQueryChat(store, queryItem)) { return false; }
  if (rawText.trim() == "" && attachments.length == 0) { return true; }
  const chat = getChatRuntime(store, queryItem).transcript;
  if (chat.requestId != null || chat.runningElsewhere || activeQueryChatRequestByQueryId.has(queryItem.id)) {
    showChatMessage(store, "Wait for the current response or upload to finish.", TransientMessageType.Info);
    return false;
  }
  const requestId = newUid();
  const accountId = store.user.getUserMaybe()?.userId ?? null;
  const generation = queryChatGenerations.get(queryItem.id) ?? 0;
  updateChatRuntime(store, queryItem, current => ({ ...current, transcript: { ...current.transcript, requestId } }));
  try {
    return await submitQueryChatTurn(
      store, queryItem, requestId, rawText, attachments, skillMentions, sentFromPageId,
    );
  } finally {
    if ((store.user.getUserMaybe()?.userId ?? null) == accountId &&
        (queryChatGenerations.get(queryItem.id) ?? 0) == generation &&
        getChatRuntime(store, queryItem).transcript.requestId == requestId) {
      updateChatRuntime(store, queryItem, current => ({ ...current, transcript: { ...current.transcript, requestId: null } }));
    }
  }
}

/**
 * The page to name as where a message was sent from, by the rule the server applies (`message_sent_from`): only in a
 * chat with Infumap tools, or one that has the page's contents, in this message or an earlier one. The server
 * decides what is recorded; this is what the "You" turn shows until the chat is next loaded.
 */
function localSentFrom(
  store: StoreContextModel,
  queryItem: QueryItem,
  settings: { configuration: { capabilities: Array<string> } },
  attachments: Array<ChatDraftAttachment>,
  pageId: Uid | null,
): ChatSentFrom | null {
  if (pageId == null) { return null; }
  const page = itemState.get(pageId);
  if (page == null || !isPage(page)) { return null; }
  const hasTools = settings.configuration.capabilities.some(c => c == "infumap_data" || c == "infumap_write");
  const hasContents = attachments.some(attachment => attachment.itemId == pageId) ||
    Object.values(getChatRuntime(store, queryItem).transcript.userTurns)
      .some(turn => turn.attachments.some(attachment => attachment.itemId == pageId));
  if (!hasTools && !hasContents) { return null; }
  const title = asPageItem(page).title.trim();
  return { itemId: pageId, title: title == "" ? "untitled page" : title };
}

async function submitQueryChatTurn(
  store: StoreContextModel,
  queryItem: QueryItem,
  requestId: Uid,
  rawText: string,
  attachments: Array<ChatDraftAttachment>,
  skillMentions: Array<ChatSkillMention>,
  sentFromPageId: Uid | null,
): Promise<boolean> {
  const text = rawText.trim();
  const accountId = store.user.getUserMaybe()?.userId ?? null;
  const generation = queryChatGenerations.get(queryItem.id) ?? 0;
  const ownsChat = () => (store.user.getUserMaybe()?.userId ?? null) == accountId &&
    (queryChatGenerations.get(queryItem.id) ?? 0) == generation;
  const isCurrent = () => ownsChat() && getChatRuntime(store, queryItem).transcript.requestId == requestId;

  await ensureQueryChatLoaded(store, queryItem);
  if (!isCurrent()) { return false; }
  const loaded = getChatRuntime(store, queryItem).transcript;
  if (loaded.loadState == "failed" || loaded.runningElsewhere) {
    showChatMessage(store, loaded.runningElsewhere ? "Wait for the current response or upload to finish." : "Could not load this chat. Reload before sending.", TransientMessageType.Error);
    return false;
  }
  try {
    await ensureQueryConfigurationReady(store, queryItem);
  } catch (error) {
    showChatMessage(store, error instanceof Error ? error.message : String(error), TransientMessageType.Error);
    return false;
  }
  if (!isCurrent()) { return false; }
  const settings = snapshotQueryChatSettings(store, queryItem);
  const unavailable = queryConfigurationUnavailableReason(
    store, settings.configuration, settings.scopeItemIds, getChatRuntime(store, queryItem).transcript.savedSetup,
  );
  if (unavailable != null) {
    showChatMessage(store, unavailable, TransientMessageType.Error);
    return false;
  }
  const expectedRevision = getChatRuntime(store, queryItem).transcript.revision;
  // The server has the attachments only once the turn is accepted; until then, and after, they open from here.
  for (const attachment of attachments) {
    seedChatAttachmentContent({ queryItemId: queryItem.id, attachmentId: attachment.id }, attachment.text);
  }
  const sentFrom = localSentFrom(store, queryItem, settings, attachments, sentFromPageId);
  const [userTurnRoot] = addLocalQueryUserTurn(store, queryItem, requestId, text, attachments.map(attachment => ({
    id: attachment.id,
    itemId: attachment.itemId,
    attachedByUser: true,
    title: attachment.title,
    mimeType: attachment.mimeType,
    sizeBytes: chatAttachmentSizeBytes(attachment.text),
  })), sentFrom, sentFromPageId);
  const stored = getChatRuntime(store, queryItem).transcript.contextTokens ?? 0;
  setQueryChatContextTokens(
    store, queryItem, stored + estimateTextTokens(text) + estimateChatAttachmentTokens(attachments), false,
  );
  requestArrange(store, "query-chat-user-turn");

  return followQueryChatRun(store, queryItem, requestId, {
    submission: {
      userTurnRootId: userTurnRoot.id,
      payload: {
        requestId, queryItemId: queryItem.id, expectedRevision, text,
        attachments: attachments.length > 0
          ? attachments.map(({ id, itemId, title, mimeType, text }) => ({ id, itemId, title, mimeType, text }))
          : undefined,
        skillMentions: skillMentions.length > 0 ? skillMentions : undefined,
        sentFromPageId: sentFrom?.itemId ?? undefined,
        ...settings,
      },
    },
  });
}

/** Submission and attachment use the same event application, final insertion and account/teardown guards. */
async function followQueryChatRun(
  store: StoreContextModel,
  queryItem: QueryItem,
  requestId: Uid,
  options: {
    submission?: { payload: ChatRequest, userTurnRootId: Uid },
    turn?: LoadChatTurn,
    cancellationRequested?: boolean,
  },
): Promise<boolean> {
  const accountId = store.user.getUserMaybe()?.userId ?? null;
  const generation = queryChatGenerations.get(queryItem.id) ?? 0;
  let accountChanged = false;
  const ownsChat = () => !accountChanged && (store.user.getUserMaybe()?.userId ?? null) == accountId &&
    (queryChatGenerations.get(queryItem.id) ?? 0) == generation;
  const isCurrent = () => ownsChat() && getChatRuntime(store, queryItem).transcript.requestId == requestId;
  const controller = new AbortController();
  const control = new ChatStreamControl();
  if (options.cancellationRequested) { control.cancel(); }
  const disposeAccountWatch = createRoot(dispose => {
    createEffect(() => {
      if ((store.user.getUserMaybe()?.userId ?? null) != accountId) {
        accountChanged = true;
        controller.abort();
        discardBufferedChatTextDeltas(queryItem.id, requestId);
      }
    });
    return dispose;
  });
  const requireCurrent = () => {
    if (!isCurrent()) { controller.abort(); }
    controller.signal.throwIfAborted();
  };
  let accepted = false;
  let interrupted = false;
  let resolvedAttachmentsAdded = false;
  const acceptTurn = (revision: number, attachments: Array<LoadChatAttachment> = []) => {
    if (!resolvedAttachmentsAdded && options.submission != null && attachments.length > 0) {
      addResolvedAttachmentsToLocalUserTurn(store, queryItem, options.submission.userTurnRootId, attachments);
      resolvedAttachmentsAdded = true;
    }
    const firstAcceptance = !accepted;
    accepted = true;
    const payload = options.submission?.payload;
    updateChatRuntime(store, queryItem, current => {
      let savedSetup = current.transcript.savedSetup;
      if (firstAcceptance && payload != null && (revision == 1 || savedSetup != null)) {
        savedSetup = {
          scope: payload.configuration.scope,
          scopeItemIds: [...(payload.scopeItemIds ?? [])],
          capabilities: [...payload.configuration.capabilities],
        };
      }
      return { ...current, transcript: { ...current.transcript, revision, savedSetup } };
    });
    if (firstAcceptance && revision == 1) {
      void archiveQueryChatAfterFirstTurn(store, queryItem, ownsChat).catch(
        e => console.error("Failed to archive the first query chat turn:", e),
      );
    }
  };
  const recordOutcome = (state: ChatStreamingState | undefined, status: UnsuccessfulStatus, message: string | null) => {
    addQueryChatOutcome(store, queryItem, {
      requestId,
      outcome: queryChatOutcomeText(status, message),
      rounds: state?.rounds ?? [],
      startedAt: state?.startedAt ?? Date.now(),
      completedAt: status == "interrupted" ? null : state?.endedAt ?? Date.now(),
      inHistory: accepted && status == "error",
    });
  };
  let clearStreamingStateOnExit = true;
  discardBufferedChatTextDeltas(queryItem.id);
  activeQueryChatRequestByQueryId.set(queryItem.id, { requestId, controller, control, approvals: new Set() });
  const previous = chatStreamingStateByQueryId.get(queryItem.id);
  const restored = previous?.requestId == requestId ? previous : null;
  setQueryChatStreamingState(queryItem.id, {
    requestId,
    phase: options.turn == null ? "submitted" : "thinking",
    statusText: options.turn == null ? "Preparing request" : "Restoring response",
    rounds: restored?.rounds ?? options.turn?.rounds ?? [],
    answerPreview: restored?.answerPreview ?? "",
    startedAt: restored?.startedAt ?? options.turn?.startedAt ?? Date.now(),
    errorMessage: null,
    connectionState: "connecting",
    pendingApprovals: [],
    cancellationRequested: control.cancellationRequested,
  });
  try {
    const onEvent = (event: ChatStreamEvent) => {
      requireCurrent();
      if (event.type == "steered" || event.type == "snapshot") {
        const chat = getChatRuntime(store, queryItem).transcript;
        const root = chatPromptRoot(chat, requestId);
        if (root) {
          addChatSteers(store, queryItem, root, event.type == "steered"
            ? [...chat.userTurns[root].steers, event.text] : event.snapshot.steers ?? []);
        }
      }
      if (event.type == "turn_accepted") {
        acceptTurn(event.revision, event.scopeAttachments);
        return;
      }
      if (event.type == "snapshot") {
        interrupted = event.snapshot.phase == "interrupted";
        acceptTurn(event.snapshot.revision, event.snapshot.resolvedAttachments);
        const context = event.snapshot.contextTokens;
        if (context != null) { setQueryChatContextTokens(store, queryItem, context.tokens, context.exact); }
      }
      if (event.type == "context_tokens") {
        setQueryChatContextTokens(store, queryItem, event.tokens, event.exact);
      }
      // Title generation and tool writes happen outside the client's command queue. The first
      // answer round starts after the server has had a chance to save the title.
      const firstAnswerStarted = event.type == "model_round_started" && event.round == 1 &&
        getChatRuntime(store, queryItem).transcript.revision == 1;
      const wroteItems = event.type == "tool_call_finished" &&
        ["infumap_add", "infumap_import", "infumap_update", "infumap_apply", "infumap_work"].includes(event.name);
      if (firstAnswerStarted || wroteItems) {
        requestContainerSyncSoon(store);
      }
      applyQueryChatStreamEvent(queryItem.id, event);
    };
    const onConnectionChange = (connectionState: ChatStreamConnectionState) => {
      requireCurrent();
      const current = chatStreamingStateByQueryId.get(queryItem.id);
      if (current?.requestId == requestId) {
        setQueryChatStreamingState(queryItem.id, { ...current, connectionState });
      }
    };
    const response = options.submission != null
      ? await server.chatStream(options.submission.payload, onEvent, controller.signal, onConnectionChange, control)
      : await server.resumeChatStream(queryItem.id, requestId, onEvent, controller.signal, onConnectionChange, control);
    if (!isCurrent()) { return true; }

    flushBufferedChatTextDeltas(queryItem.id, requestId);
    const finalStreamingState = chatStreamingStateByQueryId.get(queryItem.id);
    if (finalStreamingState == null || finalStreamingState.requestId != requestId) {
      throw new Error("Chat streaming state was lost before the response could be finalized.");
    }
    insertQueryChatAssistantTurn(store, queryItem, response.items, {
      requestId,
      promptText: options.submission?.payload.text ?? options.turn?.text ?? "",
      assistantText: response.assistantText,
      rounds: finalStreamingState.rounds,
      startedAt: finalStreamingState.startedAt,
      completedAt: finalStreamingState.endedAt ?? Date.now(),
    });
    requestArrange(store, "query-chat-assistant-turn");
    return true;
  } catch (e) {
    if (!isCurrent()) { return true; }
    flushBufferedChatTextDeltas(queryItem.id, requestId);
    if (e instanceof ChatTranscriptConflictError) {
      // Nothing was recorded. Show the chat as it now is, and give the message back as a draft.
      await reloadQueryChat(store, queryItem);
      showChatMessage(store, "This chat changed in another window, so it was reloaded", TransientMessageType.Info);
      return false;
    }
    const current = chatStreamingStateByQueryId.get(queryItem.id);
    if (current?.requestId == requestId && current.phase == "cancelled") {
      recordOutcome(current, "cancelled", null);
      return true;
    }
    const message = e instanceof Error ? e.message : String(e);
    if (!accepted && options.submission != null && e instanceof ChatSubmissionRejectedError) {
      // The server refused the turn before recording it, for example because another response is running.
      console.warn("Chat message was not recorded:", message);
      removeQueryChatRoot(store, queryItem, options.submission.userTurnRootId);
      showChatMessage(store, message, TransientMessageType.Error);
      void refreshQueryConfigurationAvailability(store);
      return false;
    }
    console.error("Failed to follow query chat response:", e);
    if (current?.requestId == requestId && current.phase != "error") {
      // A transport/auth/protocol failure is not a saved run failure. Keep the composer locked and let
      // transcript polling recover the outcome or attach again, retaining partial output in the meantime.
      setQueryChatStreamingState(queryItem.id, {
        ...current,
        connectionState: "reconnecting",
        recoveryError: message,
      });
      updateChatRuntime(store, queryItem, runtime => ({
        ...runtime, transcript: { ...runtime.transcript, runningElsewhere: true },
      }));
      clearStreamingStateOnExit = false;
      return true;
    }
    recordOutcome(current, interrupted ? "interrupted" : "error", message);
    return true;
  } finally {
    controller.abort();
    disposeAccountWatch();
    const activeRequest = activeQueryChatRequestByQueryId.get(queryItem.id);
    if (activeRequest?.controller == controller) {
      activeQueryChatRequestByQueryId.delete(queryItem.id);
      if (clearStreamingStateOnExit || !ownsChat()) {
        clearQueryChatStreamingState(queryItem.id, requestId);
      }
    }
    if (ownsChat()) { requestArrange(store, "query-chat-request-ended"); }
    if (isCurrent()) {
      updateChatRuntime(store, queryItem, runtime => ({ ...runtime, transcript: { ...runtime.transcript, requestId: null } }));
    }
  }
}

const queryChatLoads = new Map<Uid, Promise<void>>();
/** Bumped when a chat is cleared, so a load that started before is not applied after. */
const queryChatGenerations = new Map<Uid, number>();

/** Loads a live chat's transcript into the chat view, once until the chat is next cleared. */
export async function ensureQueryChatLoaded(store: StoreContextModel, queryItem: QueryItem): Promise<void> {
  if (queryItem.parentId == store.user.getUserMaybe()?.trashPageId) { return; }
  const loadState = getChatRuntime(store, queryItem).transcript.loadState;
  if (loadState == "loaded" || loadState == "failed") {
    return;
  }
  const pending = queryChatLoads.get(queryItem.id);
  if (pending != null) {
    return pending;
  }
  const generation = queryChatGenerations.get(queryItem.id) ?? 0;
  const load: Promise<void> = loadQueryChat(store, queryItem, generation).finally(() => {
    if (queryChatLoads.get(queryItem.id) == load) {
      queryChatLoads.delete(queryItem.id);
    }
  });
  queryChatLoads.set(queryItem.id, load);
  return load;
}

async function loadQueryChat(store: StoreContextModel, queryItem: QueryItem, generation: number): Promise<void> {
  const accountId = store.user.getUserMaybe()?.userId ?? null;
  const isCurrent = () => (store.user.getUserMaybe()?.userId ?? null) == accountId &&
    (queryChatGenerations.get(queryItem.id) ?? 0) == generation;
  updateChatRuntime(store, queryItem, current => ({ ...current, transcript: { ...current.transcript, loadState: "loading" } }));
  try {
    const response = await server.loadChat(queryItem.id, queryItem.origin);
    if (isCurrent()) {
      applyLoadedQueryChat(store, queryItem, response);
    }
  } catch (e) {
    console.error("Failed to load chat transcript:", e);
    if (isCurrent()) {
      updateChatRuntime(store, queryItem, current => ({ ...current, transcript: { ...current.transcript, loadState: "failed" } }));
      showChatMessage(store, "Could not load this chat", TransientMessageType.Error);
    }
  }
}

async function reloadQueryChat(store: StoreContextModel, queryItem: QueryItem): Promise<void> {
  clearQueryChat(store, queryItem);
  await ensureQueryChatLoaded(store, queryItem);
  requestArrange(store, "query-chat-reloaded");
}

/** Deletion starts at a user message and must leave at least the first turn. */
export function queryForDeletableTurn(store: StoreContextModel, root: Item): QueryItem | null {
  if (!root.clientOnly) { return null; }
  const page = itemState.get(root.parentId);
  if (page?.clientOnlyKind != ClientOnlyItemKind.QueryChatPage) { return null; }
  const query = itemState.get(page.parentId);
  if (!isQueryItem(query) || !canContinueQueryChat(store, query)) { return null; }
  const chat = getChatRuntime(store, query).transcript;
  return chat.loadState == "loaded" && chat.requestId == null && !chat.runningElsewhere &&
    chat.userTurns[root.id] != null && root.id != chat.rootItemIds[0] ? query : null;
}

export function deleteQueryChatTurns(store: StoreContextModel, root: Item): void {
  const query = queryForDeletableTurn(store, root);
  if (query == null) { return; }
  const chat = getChatRuntime(store, query).transcript;
  const roots = chat.rootItemIds.filter(id => chat.userTurns[id] != null);
  const count = roots.length - roots.indexOf(root.id);
  const target = count == 1 ? "this turn" : `this turn and all later turns (${count} total)`;
  if (!window.confirm(`Delete ${target} from this chat?\n\n` +
    "This removes the messages, replies and attachments from the current conversation. " +
    "Older stored versions may keep them until you permanently delete the chat. Changes made by tools will remain.")) {
    return;
  }

  const generation = queryChatGenerations.get(query.id) ?? 0;
  const isCurrent = () => store.user.getUserMaybe()?.userId == query.ownerId &&
    (queryChatGenerations.get(query.id) ?? 0) == generation;
  updateChatRuntime(store, query, current => ({ ...current, transcript: { ...current.transcript, loadState: "loading" } }));
  const pending = server.deleteChatTurns(query.id, chat.userTurns[root.id].requestId, chat.revision).then(async result => {
    if (!isCurrent()) { return; }
    if (result == null) {
      showChatMessage(store, "This chat changed or is busy. No turns were deleted.", TransientMessageType.Info);
      await reloadQueryChat(store, query);
      return;
    }
    batch(() => {
      clearQueryChat(store, query);
      applyLoadedQueryChat(store, query, result);
    });
    const page = store.history.currentPageVeid();
    if (page?.itemId == query.parentId && store.perItem.getSelectedListPageItem(page).itemId == query.id) {
      store.overlay.autoFocusChatInput.set(true);
    }
  }).catch(async error => {
    if (!isCurrent()) { return; }
    console.error("Could not confirm chat deletion:", error);
    showChatMessage(store, "Could not confirm deletion. Reloading this chat.", TransientMessageType.Error);
    await reloadQueryChat(store, query);
  });
  queryChatLoads.set(query.id, pending);
}

/** Poll only while no stream is attached, including while another tab deletes turns. */
export async function refreshQueryChatRunningElsewhere(store: StoreContextModel, queryItem: QueryItem): Promise<void> {
  const chat = getChatRuntime(store, queryItem).transcript;
  if (!chat.runningElsewhere || chat.requestId != null || activeQueryChatRequestByQueryId.has(queryItem.id) || !canContinueQueryChat(store, queryItem)) { return; }
  const generation = queryChatGenerations.get(queryItem.id) ?? 0;
  const accountId = store.user.getUserMaybe()?.userId;
  try {
    const response = await server.loadChat(queryItem.id, queryItem.origin);
    if (accountId != store.user.getUserMaybe()?.userId || generation != (queryChatGenerations.get(queryItem.id) ?? 0)) { return; }
    const current = getChatRuntime(store, queryItem).transcript;
    if (!current.runningElsewhere || current.requestId != null || activeQueryChatRequestByQueryId.has(queryItem.id)) { return; }
    const runningTurn = response.turns.find(turn => turn.status == "running");
    if (response.running && runningTurn == null) { return; }
    const previous = chatStreamingStateByQueryId.get(queryItem.id);
    const cancellationRequested = previous?.cancellationRequested;
    if (runningTurn != null && previous?.requestId == runningTurn.requestId && current.revision == response.revision) {
      attachLoadedQueryChatRun(store, queryItem, runningTurn, cancellationRequested);
    } else {
      clearQueryChat(store, queryItem);
      applyLoadedQueryChat(store, queryItem, response, cancellationRequested);
    }
  } catch {
    // Keep the running lock; the visible chat retries while the response is outstanding.
  }
}

/** Shared conversations are read-only, even for a signed-in reader. */
export function canContinueQueryChat(store: StoreContextModel, queryItem: QueryItem): boolean {
  const user = store.user.getUserMaybe();
  return user != null && !queryItem.clientOnly && queryItem.ownerId == user.userId && queryItem.origin == null &&
    queryItem.parentId != user.trashPageId;
}

function applyLoadedQueryChat(
  store: StoreContextModel, queryItem: QueryItem, response: LoadChatResponse, cancellationRequested = false,
): void {
  batch(() => {
    const settings = response.lastSettings;
    if (settings != null && canContinueQueryChat(store, queryItem)) { restoreQueryConfiguration(store, queryItem, settings); }
    updateChatRuntime(store, queryItem, current => ({
      ...current,
      transcript: {
        ...current.transcript,
        revision: response.revision,
        loadState: "loaded",
        runningElsewhere: response.running && canContinueQueryChat(store, queryItem),
        contextTokens: response.contextTokens?.tokens ?? null,
        contextTokensExact: response.contextTokens?.exact ?? false,
        savedSetup: response.setup,
      },
    }));
    if (response.turns.length == 0 && response.revision == 0) { return; }
    // Older chats can have a fixed setup but no remaining turns to restore it from.
    if (settings == null && response.setup != null) {
      const { scope, scopeItemIds, capabilities } = response.setup;
      updateChatRuntime(store, queryItem, current => ({
        ...current, scopeItemIds, configuration: { ...current.configuration, scope, capabilities },
      }));
    }
    for (const turn of response.turns) {
      const [prompt] = addLocalQueryUserTurn(store, queryItem, turn.requestId, turn.text, turn.attachments, turn.sentFrom ?? null);
      if (turn.steers) { addChatSteers(store, queryItem, prompt.id, turn.steers); }
      if (turn.status == "completed" && turn.items != null && turn.assistantText != null) {
        insertQueryChatAssistantTurn(store, queryItem, turn.items, {
          requestId: turn.requestId,
          promptText: turn.text,
          assistantText: turn.assistantText,
          rounds: turn.rounds,
          startedAt: turn.startedAt,
          completedAt: turn.endedAt ?? turn.startedAt,
        });
      } else if (turn.status != "running" && turn.status != "completed") {
        addQueryChatOutcome(store, queryItem, {
          requestId: turn.requestId, outcome: queryChatOutcomeText(turn.status, turn.error), rounds: turn.rounds,
          startedAt: turn.startedAt, completedAt: turn.endedAt, inHistory: turn.inHistory,
        });
      }
    }
    markChatStarted(store, queryItem);
  });
  const runningTurn = response.turns.find(turn => turn.status == "running");
  if (runningTurn != null) { attachLoadedQueryChatRun(store, queryItem, runningTurn, cancellationRequested); }
  requestArrange(store, "query-chat-loaded");
}

function attachLoadedQueryChatRun(
  store: StoreContextModel, queryItem: QueryItem, turn: LoadChatTurn, cancellationRequested = false,
): void {
  if (getChatRuntime(store, queryItem).transcript.requestId != null || activeQueryChatRequestByQueryId.has(queryItem.id) ||
      !canContinueQueryChat(store, queryItem)) { return; }
  updateChatRuntime(store, queryItem, current => ({
    ...current, transcript: { ...current.transcript, requestId: turn.requestId, runningElsewhere: false },
  }));
  void followQueryChatRun(store, queryItem, turn.requestId, { turn, cancellationRequested });
}

export function queryChatHasContent(store: StoreContextModel, queryItem: QueryItem): boolean {
  return queryChatRootIds(store, queryItem).length > 0;
}

export function showChatMessage(store: StoreContextModel, text: string, type: TransientMessageType): void {
  const message = { text, type };
  store.overlay.toolbarTransientMessage.set(message);
  setTimeout(() => {
    if (store.overlay.toolbarTransientMessage.get() === message) {
      store.overlay.toolbarTransientMessage.set(null);
    }
  }, 3000);
}

export function clearQueryChat(store: StoreContextModel, queryItem: QueryItem): void {
  detachQueryChatRequest(queryItem.id);
  const runtime = getChatRuntime(store, queryItem);
  const pageId = runtime.transcript.pageId;
  if (pageId != null) {
    itemState.pruneRelationshipSubtreeIfCurrent(pageId, queryItem.id, RelationshipToParent.Child);
  }
  const rootParentId = pageId ?? queryItem.id;
  for (const rootId of runtime.transcript.rootItemIds) {
    itemState.pruneRelationshipSubtreeIfCurrent(rootId, rootParentId, RelationshipToParent.Child);
  }
  queryChatGenerations.set(queryItem.id, (queryChatGenerations.get(queryItem.id) ?? 0) + 1);
  queryChatLoads.delete(queryItem.id);
  updateChatRuntime(store, queryItem, current => ({
    ...current,
    transcript: {
      ...current.transcript,
      pageId: null,
      composerHeightPx: null,
      activityHeightPx: null,
      rootItemIds: [],
      revision: 0,
      loadState: "unloaded",
      requestId: null,
      runningElsewhere: false,
      turnActivities: [],
      userTurns: {},
      contextTokens: null,
      contextTokensExact: false,
      savedSetup: null,
    },
  }));
  clearQueryChatStreamingState(queryItem.id);
  clearQueryChatCompletedActivityUi(queryItem.id);
}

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

import { Component, Index, Show, createMemo, createSignal, createUniqueId, onCleanup } from "solid-js";
import { requestArrange } from "../../layout/arrange";
import { LIGHT_BORDER_COLOR } from "../../style";
import { BoundingBox } from "../../util/geometry";
import { Uid } from "../../util/uid";
import { MOUSE_RIGHT } from "../../input/mouse_down";
import { ResponseInfo } from "./ChatResponseInfo";
import { PrivacyReviewLink, QueryPrivacyReview } from "./QueryPrivacyReview";
import { submitQueryChatToolApproval } from "../../items/chat";
import { server } from "../../server";
import { itemState } from "../../store/ItemState";
import type { QueryChatActivityModelRound, QueryChatActivityToolCall, QueryChatTurnActivity } from "../../store/StoreProvider_PerItem";
import { useStore } from "../../store/StoreProvider";
import {
  QUERY_CHAT_ACTIVITY_HEADER_HEIGHT_PX,
  isQueryChatCompletedActivityExpanded,
  queryChatTurnMarkdownButtonBoundsPx,
  setQueryChatCompletedActivityBodyHeightPx,
  toggleQueryChatCompletedActivityExpanded,
} from "../../items/query-chat-activity-ui";

function queryChatRoundHasContent(round: QueryChatActivityModelRound): boolean {
  return round.info != null || round.privacyReview != null || round.reasoning.trim() != "" || round.answer.trim() != "" || round.toolCalls.length > 0;
}

function queryChatToolDisplayName(name: string): string {
  switch (name) {
    case "answer":
      return "Submit answer";
    case "find":
    case "infumap_search":
    case "lexical_search":
      return "Search Infumap";
    case "search_text":
      return "Search source text";
    case "infumap_get_fragment":
      return "Read Infumap item";
    case "infumap_help":
      return "Read Infumap help";
    case "infumap_add":
      return "Add to Infumap";
    case "infumap_import":
      return "Import from URL";
    case "infumap_update":
      return "Change Infumap items";
    case "infumap_apply":
      return "Apply recipe";
    case "infumap_work":
      return "Work items";
    case "web_search":
      return "Search the web";
    case "web_fetch":
      return "Fetch page";
    default:
      return name.replaceAll("_", " ");
  }
}

function queryChatJsonRecord(value: unknown): Record<string, unknown> | null {
  if (value == null || typeof value != "object" || Array.isArray(value)) {
    return null;
  }
  return value as Record<string, unknown>;
}

function queryChatJsonString(value: unknown): string | null {
  if (typeof value != "string") {
    return null;
  }
  const trimmed = value.trim();
  return trimmed == "" ? null : trimmed;
}

function queryChatJsonNumber(value: unknown): number | null {
  return typeof value == "number" && Number.isFinite(value) ? value : null;
}

function queryChatHasJsonValue(value: unknown): boolean {
  if (value == null) {
    return false;
  }
  if (typeof value == "object") {
    if (Array.isArray(value)) {
      return value.length > 0;
    }
    return Object.keys(value).length > 0;
  }
  return true;
}

function queryChatPrettyJson(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

function queryChatToolDurationLabel(durationMs: number): string {
  if (durationMs < 1000) {
    return `${durationMs}ms`;
  }
  const seconds = durationMs / 1000;
  return Number.isInteger(seconds) ? `${seconds}s` : `${seconds.toFixed(1)}s`;
}

function queryChatToolCallSignature(name: string, args: unknown): string | null {
  const record = queryChatJsonRecord(args);
  if (name == "infumap_search" || name == "lexical_search" || name == "find") {
    const query = queryChatJsonString(record?.text) ?? queryChatJsonString(record?.query);
    if (query == null) {
      return record == null ? null : `${name}()`;
    }
    return `${name}(${JSON.stringify(query)})`;
  }
  if (name == "infumap_get_fragment") {
    const link = queryChatJsonString(record?.link);
    const ordinal = queryChatJsonNumber(record?.fragmentOrdinal) ?? queryChatJsonNumber(record?.ordinal);
    const count = queryChatJsonNumber(record?.count);
    const parts: Array<string> = [];
    if (link != null) {
      parts.push(JSON.stringify(link));
    }
    if (String(record?.inspect).trim().toLowerCase() == "true") {
      parts.push("inspect");
    }
    if (ordinal != null) {
      parts.push(String(ordinal));
    }
    if (count != null && count > 1) {
      parts.push(`count ${count}`);
    }
    return parts.length == 0 ? `${name}()` : `${name}(${parts.join(", ")})`;
  }
  if (name == "infumap_help") {
    const topic = queryChatJsonString(record?.topic);
    return topic == null ? `${name}()` : `${name}(${JSON.stringify(topic)})`;
  }
  if (name == "infumap_add") {
    const additions = Array.isArray(record?.additions) ? record.additions : null;
    return additions == null ? `${name}()` : `${name}(${additions.length} addition${additions.length == 1 ? "" : "s"})`;
  }
  if (name == "infumap_import") {
    const count = Array.isArray(record?.items) ? record.items.length : null;
    return count == null ? `${name}()` : `${name}(${count} URL${count == 1 ? "" : "s"})`;
  }
  if (name == "infumap_update") {
    const changes = Array.isArray(record?.changes) ? record.changes : null;
    return changes == null ? `${name}()` : `${name}(${changes.length} change${changes.length == 1 ? "" : "s"})`;
  }
  if (name == "infumap_apply") {
    const parts: string[] = [];
    const field = queryChatJsonString(record?.field);
    if (field != null) { parts.push(JSON.stringify(field)); }
    if (Array.isArray(record?.items)) {
      parts.push(`${record.items.length} item${record.items.length == 1 ? "" : "s"}`);
    } else if (record?.children != null) {
      parts.push("direct children");
    }
    if (record?.run === true) { parts.push("run"); }
    return `${name}(${parts.join(", ")})`;
  }
  if (name == "infumap_work") {
    const action = queryChatJsonString(record?.action);
    const which = queryChatJsonString(record?.which);
    return action == null ? `${name}()` : `${name}(${[action, which].filter(part => part != null).join(", ")})`;
  }
  if (name == "web_search") {
    const query = queryChatJsonString(record?.query) ?? queryChatJsonString(record?.text);
    if (query == null) {
      return record == null ? null : `${name}()`;
    }
    return `${name}(${JSON.stringify(query)})`;
  }
  if (name == "web_fetch") {
    const url = queryChatJsonString(record?.url);
    if (url == null) {
      return record == null ? null : `${name}()`;
    }
    return `${name}(${JSON.stringify(url)})`;
  }
  if (record == null) {
    return null;
  }
  try {
    return `${name}(${JSON.stringify(record)})`;
  } catch {
    return name;
  }
}

function queryChatToolCallStatusIconClass(status: QueryChatActivityToolCall["status"]): string {
  if (status == "complete") {
    return "bi-check-circle mt-[1px] text-emerald-600";
  }
  if (status == "awaiting_approval") {
    return "bi-pause-circle mt-[1px] text-amber-600";
  }
  return "fa fa-circle-notch fa-spin mt-[2px] text-neutral-400";
}

function queryChatToolApprovalPrompt(toolCall: QueryChatActivityToolCall): { label: string, value: string } {
  return { label: "Arguments", value: queryChatPrettyJson(toolCall.arguments ?? {}) };
}

interface QueryChatWritePreview {
  summary: string | null,
  entries: Array<{ label: string, lines: Array<string> }>,
  more: number,
  warnings: Array<string>,
  /** Set when the call would be refused: nothing would change. */
  problems: Array<string> | null,
}

function queryChatStrings(value: unknown): Array<string> {
  return Array.isArray(value) ? value.filter((v): v is string => typeof v == "string") : [];
}

/** The server's plan for an Infumap write, made without writing it. */
function queryChatWritePreview(value: unknown): QueryChatWritePreview | null {
  const record = queryChatJsonRecord(value);
  if (record == null || (record.entries == null && record.problems == null && record.summary == null)) {
    return null;
  }
  const entries = Array.isArray(record.entries)
    ? record.entries.flatMap(entry => {
      const e = queryChatJsonRecord(entry);
      const label = queryChatJsonString(e?.label);
      return label == null ? [] : [{ label, lines: queryChatStrings(e?.lines) }];
    })
    : [];
  return {
    summary: queryChatJsonString(record.summary),
    entries,
    more: typeof record.more == "number" ? record.more : 0,
    warnings: queryChatStrings(record.warnings),
    problems: Array.isArray(record.problems) ? queryChatStrings(record.problems) : null,
  };
}

const QueryChatWritePreviewView: Component<{ preview: QueryChatWritePreview, inResponseInfo: boolean }> = (props) => (
  <div
    class="mt-1 select-text rounded-xs border border-neutral-200 bg-neutral-50 px-2 py-1 text-[12px] leading-[18px] text-neutral-700"
    classList={{ "max-h-[320px] overflow-y-auto": !props.inResponseInfo }}
    style="overflow-wrap: anywhere;">
    <Show when={props.preview.problems != null}>
      <div class="font-medium text-red-700">This call would fail; nothing would change.</div>
      <Index each={props.preview.problems ?? []}>{problem =>
        <div class="text-red-700">{problem()}</div>
      }</Index>
    </Show>
    <Show when={props.preview.summary != null}>
      <div class="mb-1 font-medium">{props.preview.summary}</div>
    </Show>
    <Index each={props.preview.entries}>{entry =>
      <div class="py-0.5">
        <div class="font-medium text-neutral-600">{entry().label}</div>
        <Index each={entry().lines}>{line =>
          <div class="whitespace-pre-wrap pl-3 text-neutral-600">{line()}</div>
        }</Index>
      </div>
    }</Index>
    <Show when={props.preview.more > 0}>
      <div class="text-neutral-500">and {props.preview.more} more</div>
    </Show>
    <Index each={props.preview.warnings}>{warning =>
      <div class="text-amber-700">{warning()}</div>
    }</Index>
  </div>
);

function queryChatToolCallHeadline(toolCall: QueryChatActivityToolCall): string | null {
  const signature = queryChatToolCallSignature(toolCall.name, toolCall.arguments);
  let summary = toolCall.summary?.trim() ?? "";
  const record = queryChatJsonRecord(toolCall.arguments);
  const query = queryChatJsonString(record?.text) ?? queryChatJsonString(record?.query);
  if (query != null && summary.startsWith(`"${query}" · `)) {
    summary = summary.slice(`"${query}" · `.length);
  } else if (query != null && summary == `"${query}"`) {
    summary = "";
  }
  const parts = [signature, summary == "" ? null : summary];
  if (toolCall.durationMs != null) {
    parts.push(queryChatToolDurationLabel(toolCall.durationMs));
  }
  const headline = parts.filter((part): part is string => part != null && part != "").join(" · ");
  return headline == "" ? null : headline;
}

export function formatChatActivityElapsed(startedAt: number, now: number): string {
  const elapsedSeconds = Math.max(0, Math.floor((now - startedAt) / 1000));
  if (elapsedSeconds < 60) {
    return `${elapsedSeconds}s`;
  }
  const minutes = Math.floor(elapsedSeconds / 60);
  const seconds = elapsedSeconds % 60;
  return `${minutes}:${seconds.toString().padStart(2, "0")}`;
}

export function queryChatActivityIsRunning(phase: string): boolean {
  return phase != "complete" && phase != "cancelled" && phase != "error";
}

function stopQueryChatActivityEvent(ev: Event): void {
  if (ev instanceof MouseEvent && ev.button == MOUSE_RIGHT) {
    return;
  }
  ev.stopPropagation();
}

const approvalButton = "max-w-full cursor-pointer rounded-xs border border-[#999] bg-white px-3 py-1 text-[12px] font-medium text-black [overflow-wrap:anywhere] disabled:cursor-default disabled:opacity-40";

const QueryChatToolApproval: Component<{
  requestId: string | null,
  toolCall: QueryChatActivityToolCall,
  inResponseInfo: boolean,
}> = (props) => {
  const [submittingApproval, setSubmittingApproval] = createSignal<{ requestId: string, callId: string } | null>(null);
  const submitting = () => {
    const approval = submittingApproval();
    return approval != null && approval.requestId == props.requestId && approval.callId == props.toolCall.callId;
  };
  const prompt = () => queryChatToolApprovalPrompt(props.toolCall);
  const writePreview = () => queryChatWritePreview(props.toolCall.preview);
  const suggestedTopic = () => queryChatJsonString(queryChatJsonRecord(props.toolCall.preview)?.suggestedTopic);
  const approvalReason = () => queryChatJsonString(queryChatJsonRecord(props.toolCall.preview)?.privacyReason);
  const decide = async (approved: boolean, allowTopic?: string) => {
    const requestId = props.requestId;
    if (requestId == null || submitting()) {
      return;
    }
    const approval = { requestId, callId: props.toolCall.callId };
    setSubmittingApproval(approval);
    try {
      const stillPending = await submitQueryChatToolApproval(approval.requestId, approval.callId, approved, allowTopic);
      if (stillPending && submittingApproval() == approval) {
        setSubmittingApproval(null);
      }
    } catch (e) {
      // Keep disabled until a later attachment supplies authoritative pending approvals.
      console.error("Failed to submit chat tool approval:", e);
    }
  };
  return (
    <>
      <div class="mt-1 text-[12px] text-neutral-600">Tool source: {props.toolCall.source ?? props.toolCall.name}</div>
      <Show when={approvalReason()}>{reason =>
        <div class="mt-1 select-text break-words text-[12px] text-neutral-800">{reason()}</div>
      }</Show>
      <Show
        when={writePreview()}
        fallback={<>
          <div class="mt-1 text-[10px] font-medium uppercase tracking-wide text-neutral-400">
            {prompt().label}
          </div>
          <div
            class="select-text whitespace-pre-wrap text-[12px] leading-[18px] text-neutral-700"
            style="overflow-wrap: anywhere;">
            {prompt().value}
          </div>
        </>}>
        {preview => <>
          <div class="mt-1 text-[10px] font-medium uppercase tracking-wide text-neutral-400">What it would do</div>
          <QueryChatWritePreviewView preview={preview()} inResponseInfo={props.inResponseInfo} />
          <details class="mt-1 text-[11px] text-neutral-500">
            <summary class="cursor-pointer select-none text-neutral-400">{prompt().label}</summary>
            <pre
              class="mt-1 select-text whitespace-pre-wrap text-neutral-600"
              style="overflow-wrap: anywhere;">
              {prompt().value}
            </pre>
          </details>
        </>}
      </Show>
      <Show when={props.requestId != null}>
        <div class="mt-2 flex flex-wrap gap-2" onClick={ev => ev.stopPropagation()}>
          <button type="button" class={approvalButton} disabled={submitting()} onClick={() => void decide(true)}>
            Allow once
          </button>
          <Show when={suggestedTopic()}>{topic =>
            <button type="button" class={approvalButton} disabled={submitting()}
              title="Approve this request and allow future public research on this topic, including work started here."
              onClick={() => void decide(true, topic())}>
              Allow “<bdi>{topic()}</bdi>” in this chat
            </button>
          }</Show>
          <button type="button" class={approvalButton} disabled={submitting()} onClick={() => void decide(false)}>
            Deny request
          </button>
        </div>
      </Show>
    </>
  );
};

export const QueryChatActivityRounds: Component<{
  rounds: () => Array<QueryChatActivityModelRound>,
  /** Identifies recorded results independently of whether this viewer can approve calls. */
  chatTurn?: { queryId: Uid, requestId: string },
  /** The live panel above the full chat composer. */
  liveChat?: boolean,
  /** The popover renders the current round's answer separately as Markdown. */
  panelAnswerVisible?: boolean,
  responseInfo?: "completed" | "unsuccessful",
  errorMessage?: () => string | null,
  running: () => boolean,
  requestId?: () => string | null,
  pendingApprovals?: () => Array<string> | undefined,
}> = (props) => {
  const visibleRoundCount = () => props.rounds().filter(queryChatRoundHasContent).length;
  const errorMessage = () => props.errorMessage?.() ?? null;
  const detailsClass = () => props.liveChat ? "mt-1 min-w-0 text-[12px] text-neutral-500 open:w-full" : "mt-1 text-[11px] text-neutral-500";
  const preClass = "mt-1 select-text whitespace-pre-wrap wrap-anywhere text-neutral-600";
  const ToolDetails = (input: { label: string, value: unknown, showEmpty?: boolean }) => (
    <Show when={input.showEmpty ? input.value != null : queryChatHasJsonValue(input.value)}>
      <details class={detailsClass()}>
        <summary class="cursor-pointer select-none" classList={{ "text-neutral-400": !props.liveChat }}>{input.label}</summary>
        <pre class={preClass}>{queryChatPrettyJson(input.value)}</pre>
      </details>
    </Show>
  );
  const ChatResult = (input: { turn: { queryId: Uid, requestId: string }, round: number, call: QueryChatActivityToolCall }) => {
    const [text, setText] = createSignal<string>();
    const [loading, setLoading] = createSignal(false);
    const [error, setError] = createSignal("");
    const load = async () => {
      if (loading() || text() != null) { return; }
      const { queryId, requestId } = input.turn;
      setLoading(true);
      setError("");
      try {
        const query = itemState.get(queryId);
        if (!query) { throw new Error("Chat unavailable"); }
        const result = await server.loadChatToolResult(queryId, requestId, input.round, input.call.callId, query.origin);
        if (result == null) { setError(props.running() ? "Full result not yet saved." : "No full result was recorded."); }
        else { setText(result); }
      } catch {
        setError("Could not load the full result.");
      } finally {
        setLoading(false);
      }
    };
    return <details class={detailsClass()} onToggle={ev => { if (ev.currentTarget.open) { void load(); } }}>
      <summary class="cursor-pointer select-none" classList={{ "text-neutral-400": !props.liveChat }}>Result</summary>
      <Show when={loading()}><div role="status">Loading result…</div></Show>
      <Show when={error()}>
        <div role="status">{error()} <button type="button" class="cursor-pointer text-blue-700 hover:underline" onClick={load}>Retry</button></div>
        <Show when={queryChatHasJsonValue(input.call.resultPreview)}>
          <div class="mt-1">Result preview</div>
          <pre class={preClass}>{queryChatPrettyJson(input.call.resultPreview)}</pre>
        </Show>
      </Show>
      <Show when={text() != null}>
        <Show when={text() != ""} fallback={<div>Empty result</div>}>
          <pre class={preClass}>{text()}</pre>
        </Show>
      </Show>
    </details>;
  };
  return (
    <>
      <Index each={props.rounds()}>{(round, index) => {
        const reviewId = "privacy-" + createUniqueId();
        const answerShownSeparately = () => (props.panelAnswerVisible || props.responseInfo == "completed") &&
          index == props.rounds().length - 1;
        // Change the disclosure only on a transition. Reapplying "open" for every token would undo a manual toggle.
        const thinkingOpen = createMemo(() => props.panelAnswerVisible != null
          ? !round().complete && !answerShownSeparately()
          : props.responseInfo != null || round().info == null || (props.running() && !round().complete));
        return <Show when={queryChatRoundHasContent(round())}>
          <div class={props.liveChat ? "border-t border-chrome-line py-3 first:border-0 first:pt-0 last:pb-0" : "mb-3 last:mb-0"}>
            <Show when={props.liveChat} fallback={<>
              <Show when={visibleRoundCount() > 1}>
                <div class="mb-1 text-[10px] font-medium uppercase tracking-wide text-neutral-400">
                  Round {round().number}
                </div>
              </Show>
              <Show when={round().info}>{info => <ResponseInfo info={info()} />}</Show>
            </>}>
              <div class="mb-2 flex items-baseline gap-3 text-[12px]">
                <span class="shrink-0 font-medium text-neutral-800">Round {round().number}</span>
                <Show when={round().info}>{info =>
                  <details class="min-w-0 grow text-neutral-500">
                    <summary class="cursor-pointer select-none hover:text-neutral-800">
                      Model details · <span class="wrap-anywhere">{info().model}</span>
                    </summary>
                    <div class="mt-2"><ResponseInfo info={info()} /></div>
                  </details>
                }</Show>
              </div>
            </Show>
            <Show when={round().reasoning.trim() != ""}>
              <details class="mb-2" open={thinkingOpen()}>
                <summary class="cursor-pointer select-none text-[12px] font-medium text-neutral-600">Thinking</summary>
                <div class={`mt-1 select-text whitespace-pre-wrap wrap-anywhere ${props.liveChat
                  ? "text-[14px] leading-[22px] text-neutral-700" : "text-[12px] leading-[18px] text-neutral-600"}`}>
                  {round().reasoning.trim()}
                </div>
              </details>
            </Show>
            <Show when={!props.liveChat && round().info != null && round().complete && round().reasoning.trim() == ""}>
              <div class="mb-2 text-[11px] text-neutral-500">No separate reasoning text returned.</div>
            </Show>
            <Show when={round().answer.trim() != "" && !answerShownSeparately()}>
              <div class="mb-2">
                <div class="mb-1 text-[11px] font-medium uppercase tracking-wide text-neutral-400">
                  {!round().toolCalls.length && (props.responseInfo == "unsuccessful" ||
                    (props.chatTurn != null && index < props.rounds().length - 1))
                    ? "Partial answer" : round().toolCalls.length > 0 || round().complete ? "Answer" : "Answering"}
                </div>
                <div class={`select-text whitespace-pre-wrap wrap-anywhere ${props.liveChat
                  ? "text-[15px] leading-6 text-neutral-800" : "text-[13px] leading-5 text-neutral-700"}`}>
                  {round().answer.trim()}
                </div>
              </div>
            </Show>
            <Show when={round().privacyReview}>{review =>
              <QueryPrivacyReview id={reviewId} review={review()} duration={queryChatToolDurationLabel(review().durationMs)}
                plain={props.responseInfo != null || props.liveChat} inResponseInfo={props.responseInfo != null} />
            }</Show>
            <Index each={round().toolCalls}>{(toolCall, toolIndex) =>
              <div class={`flex items-start gap-2 py-1.5 ${
                toolIndex > 0 || round().reasoning.trim() != "" || round().answer.trim() != ""
                  ? "border-t border-neutral-100"
                  : ""
              }`}>
                <i class={props.responseInfo && toolCall().status != "complete"
                  ? "bi-stop-circle mt-[1px] text-neutral-400" : queryChatToolCallStatusIconClass(toolCall().status)} />
                <div class="min-w-0 grow">
                  <div class="font-medium text-neutral-600">
                    {queryChatToolDisplayName(toolCall().name)}
                    <Show when={props.responseInfo && toolCall().status != "complete"}>
                      <span class="font-normal"> · {toolCall().status == "awaiting_approval" ? "Stopped before approval" : "Unfinished"}</span>
                    </Show>
                    <PrivacyReviewLink review={round().privacyReview} id={reviewId} callId={toolCall().callId} />
                  </div>
                  <Show when={toolCall().status == "awaiting_approval"}>
                    <QueryChatToolApproval
                      inResponseInfo={props.responseInfo != null}
                      requestId={props.running() && (props.pendingApprovals?.()?.includes(toolCall().callId) ?? true)
                        ? (props.requestId?.() ?? null) : null}
                      toolCall={toolCall()} />
                  </Show>
                  <Show when={toolCall().status != "awaiting_approval" && queryChatToolCallHeadline(toolCall()) != null}>
                    <div
                      class={props.liveChat ? "mt-0.5 line-clamp-2 wrap-anywhere text-[12px] text-neutral-600" : "truncate text-[11px] text-neutral-400"}
                      title={queryChatToolCallHeadline(toolCall()) ?? undefined}>
                      {queryChatToolCallHeadline(toolCall())}
                    </div>
                  </Show>
                  <div class={props.liveChat ? "flex flex-wrap gap-x-4" : "contents"}>
                    <ToolDetails label="Arguments" showEmpty value={toolCall().status == "awaiting_approval" ? null : toolCall().arguments} />
                    <Show when={props.chatTurn} fallback={<ToolDetails label="Result preview" value={toolCall().resultPreview} />}>
                      {turn => <Show keyed when={toolCall().status == "complete" &&
                        JSON.stringify([turn().queryId, turn().requestId, round().number, toolCall().callId])}>
                        {_key => <ChatResult turn={turn()} round={round().number} call={toolCall()} />}
                      </Show>}
                    </Show>
                  </div>
                </div>
              </div>
            }</Index>
          </div>
        </Show>;
      }}</Index>
      <Show when={errorMessage() != null}>
        <div class="mt-2 rounded border border-red-200 bg-red-50 px-2 py-1.5 text-[12px] text-red-700">
          {errorMessage()}
        </div>
      </Show>
      <Show when={visibleRoundCount() == 0 && props.responseInfo != null}>
        <div class="py-2 text-[12px] text-neutral-500">No model activity was recorded.</div>
      </Show>
      <Show when={visibleRoundCount() == 0 && props.running()}>
        <div class="py-2 text-[12px] text-neutral-400">Waiting for model output…</div>
      </Show>
    </>
  );
};

export const QueryChatCompletedActivityTrace: Component<{
  queryId: Uid,
  sectionRootId: Uid,
  activity: QueryChatTurnActivity,
  turnNumber: number,
  boundsPx: BoundingBox,
}> = (props) => {
  const store = useStore();

  const expanded = () => isQueryChatCompletedActivityExpanded(props.queryId, props.activity.requestId);
  const observeBody = (body: HTMLDivElement) => {
    // Expanding thinking or a tool result changes the required space after the turn has been laid out.
    const observer = new ResizeObserver(() => {
      if (setQueryChatCompletedActivityBodyHeightPx(props.queryId, props.activity.requestId, body.offsetHeight)) {
        requestArrange(store, "query-chat-completed-activity-resize");
      }
    });
    observer.observe(body);
    onCleanup(() => observer.disconnect());
  };

  let markdownButton: HTMLDivElement | undefined;
  const isMarkdownButtonEvent = (ev: Event) =>
    markdownButton != null && ev.target instanceof Node && markdownButton.contains(ev.target);
  // The markdown button is pressed and dragged as an item is, by the desktop's handlers (its hitbox is on the turn's
  // composite), and a drag can end over the trace, so those go on to them.
  const stopEvent = (ev: Event) => {
    if (ev instanceof MouseEvent && (isMarkdownButtonEvent(ev) || store.anItemIsMoving.get())) {
      return;
    }
    stopQueryChatActivityEvent(ev);
  };
  // Inside the 1px border, which the bounds (the composite's hitbox) are not.
  const markdownButtonBoundsPx = () => queryChatTurnMarkdownButtonBoundsPx(props.boundsPx.w);

  return (
    <div
      class="absolute rounded-xs border bg-white pointer-events-auto"
      style={`left: ${props.boundsPx.x}px; top: ${props.boundsPx.y}px; ` +
        `width: ${props.boundsPx.w}px; ` +
        `border-color: ${LIGHT_BORDER_COLOR};`}
      role="region"
      aria-label={`Turn ${props.turnNumber} assistant activity`}
      onMouseDown={stopEvent}
      onMouseUp={stopEvent}
      onClick={stopEvent}
      onKeyDown={stopQueryChatActivityEvent}
      onKeyUp={stopQueryChatActivityEvent}>
      <div
        class="flex cursor-pointer select-none items-center gap-2 border-b px-3 text-neutral-700"
        contentEditable={false}
        style={`height: ${QUERY_CHAT_ACTIVITY_HEADER_HEIGHT_PX - 2}px; background-color: #fafafa; border-color: ${LIGHT_BORDER_COLOR};`}
        role="button"
        tabIndex={0}
        title="Response information and activity"
        aria-expanded={expanded()}
        onKeyDown={event => {
          if (event.key == "Enter" || event.key == " ") {
            event.preventDefault();
            event.currentTarget.click();
          }
        }}
        onClick={(ev) => {
          if (isMarkdownButtonEvent(ev)) { return; }
          ev.stopPropagation();
          toggleQueryChatCompletedActivityExpanded(props.queryId, props.activity.requestId);
          requestArrange(store, "query-chat-completed-activity-toggle");
        }}>
        <i class="bi-info-circle" aria-hidden="true" />
        <span class="min-w-0 grow truncate text-[13px] font-medium">
          Turn {props.turnNumber} · Response info
        </span>
        <Show when={props.activity.completedAt != null}>
          <span class="shrink-0 text-[11px] tabular-nums text-neutral-500">
            {formatChatActivityElapsed(props.activity.startedAt, props.activity.completedAt!)}
          </span>
        </Show>
        <Show when={props.activity.assistantText != null}>
          <span class="shrink-0" style={`width: ${markdownButtonBoundsPx().w}px;`} />
        </Show>
        <span class="flex w-4 shrink-0 justify-center">
          <i class={expanded() ? "bi-chevron-down" : "bi-chevron-right"} />
        </span>
      </div>
      <Show when={props.activity.assistantText != null}>
        <div
          ref={markdownButton}
          class="absolute flex cursor-pointer select-none items-center justify-center rounded text-neutral-500 hover:bg-control-hover hover:text-neutral-700"
          contentEditable={false}
          style={`left: ${markdownButtonBoundsPx().x - 1}px; top: ${markdownButtonBoundsPx().y - 1}px; ` +
            `width: ${markdownButtonBoundsPx().w}px; height: ${markdownButtonBoundsPx().h}px;`}
          role="button"
          title="Open as markdown, or drag out as a markdown text item"
          aria-label="Open as markdown">
          <i class="bi bi-filetype-md" />
        </div>
      </Show>
      <Show when={expanded()}>
        <div ref={observeBody} class="px-3 py-2 text-[13px] text-neutral-700">
          <QueryChatActivityRounds
            chatTurn={{ queryId: props.queryId, requestId: props.activity.requestId }}
            rounds={() => props.activity.rounds}
            responseInfo={props.activity.assistantText == null ? "unsuccessful" : "completed"}
            running={() => false} />
        </div>
      </Show>
    </div>
  );
};

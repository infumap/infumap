/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Index, Show, createMemo, createSignal } from "solid-js";
import type { PrivacyReview, ReviewApproval } from "../../store/StoreProvider_PerItem";

const approvalLabels: Record<ReviewApproval, string> = {
  required: "Approval required",
  approved: "Approved once",
  declined: "Declined",
  timed_out: "Approval timed out",
  unavailable: "Blocked in background work",
};

function tokenUsage(review: PrivacyReview): string {
  // Older reviews and failed requests can carry the provider's full response.
  const original = (review.response as { usage?: { prompt_tokens?: number, completion_tokens?: number } } | null)?.usage;
  const input = review.usage?.inputTokens ?? original?.prompt_tokens;
  const output = review.usage?.outputTokens ?? original?.completion_tokens;
  const parts: string[] = [];
  if (Number.isSafeInteger(input)) { parts.push(input + " in"); }
  if (Number.isSafeInteger(output)) { parts.push(output + " out"); }
  return parts.length ? parts.join(" / ") + " tokens" : "";
}

function readInput(review: PrivacyReview) {
  // Read the recorded user message. Today's permissions or prompt may have changed.
  try {
    return JSON.parse(review.request?.messages?.[1]?.content ?? "null");
  } catch { return null; }
}

function summary(review: PrivacyReview) {
  const counts = { allow: 0, ask: 0, deny: 0 };
  for (const call of review.calls) { counts[call.decision]++; }
  return [
    counts.allow && counts.allow + " allowed",
    counts.ask && counts.ask + (review.error ? " need approval" : " asked"),
    counts.deny && counts.deny + " denied",
  ].filter(Boolean).join(" · ");
}

function openRaw(review: PrivacyReview) {
  const url = URL.createObjectURL(new Blob([JSON.stringify(review, null, 2)], { type: "text/plain;charset=utf-8" }));
  window.open(url, "_blank", "noopener");
  window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

const pre = "mt-1 max-h-44 select-text overflow-auto whitespace-pre-wrap break-all text-[11px] text-neutral-700";

export function QueryPrivacyReview(props: { review: PrivacyReview, duration: string, id: string }) {
  const [expanded, setExpanded] = createSignal(false);
  const input = createMemo(() => expanded() ? readInput(props.review) : null);
  const model = () => props.review.request?.model;
  return <details id={props.id} class="my-1 rounded-sm border border-chrome-line bg-neutral-50 px-2 py-1.5 text-[12px]"
    onToggle={ev => setExpanded(ev.currentTarget.open)}>
    <summary class="cursor-pointer select-none font-medium text-neutral-700">
      Privacy review
      <span class="ml-2 font-normal text-neutral-600">{summary(props.review)} · {props.duration}</span>
    </summary>
    <Show when={expanded()}>
      <div class="mt-1 break-words text-[11px] text-neutral-500">
        {["GPU tools", typeof model() == "string" && model(), tokenUsage(props.review)].filter(Boolean).join(" · ")}
      </div>
      <Show when={props.review.error}>{error =>
        <div class="my-1 text-amber-800">{error()} {props.review.httpStatus ? "HTTP " + props.review.httpStatus : ""}</div>
      }</Show>
      <Show when={props.review.request} fallback={<div class="my-1">No judge request was sent.</div>}>
        <details class="mt-1">
          <summary class="cursor-pointer">Instructions</summary>
          <pre class={pre}>{props.review.request?.messages?.[0]?.content}</pre>
        </details>
        <details class="mt-1">
          <summary class="cursor-pointer">Context and permissions</summary>
          <pre class={pre}>{JSON.stringify({ context: input()?.context, earlierTools: input()?.earlierTools }, null, 2)}</pre>
        </details>
      </Show>
      <div class="mt-2 text-[11px] font-medium text-neutral-500">Requests and decisions</div>
      <Index each={props.review.calls}>{(call, index) => {
        const proposal = () => input()?.requests?.[index];
        const args = () => proposal()?.arguments;
        const label = () => args()?.query ?? args()?.url ?? args()?.[0]?.url;
        return <div id={props.id + "-" + index} tabIndex={-1}
          class="my-1 border-t border-chrome-line py-1 focus:bg-blue-50 focus:outline-blue-400">
          <div class="flex items-baseline gap-2">
            <span class="shrink-0 font-medium" classList={{
              "text-emerald-700": call().decision == "allow", "text-amber-700": call().decision == "ask",
              "text-red-700": call().decision == "deny",
            }}>{props.review.error ? "Fallback" : ({ allow: "Allow", ask: "Ask", deny: "Deny" })[call().decision]}</span>
            <span class="min-w-0 truncate">{typeof label() == "string" ? label() : proposal()?.tool ?? call().callId}</span>
          </div>
          <Show when={!props.review.error}><div class="select-text break-words text-neutral-700">{call().reason}</div></Show>
          <Show when={call().approval}>{approval => <div class="font-medium">{approvalLabels[approval()]}</div>}</Show>
          <Show when={proposal()}>
            <details class="mt-1">
              <summary class="cursor-pointer text-[11px] text-neutral-600">{proposal().destination} · {proposal().tool} · Arguments</summary>
              <pre class={pre}>{JSON.stringify(args(), null, 2)}</pre>
            </details>
          </Show>
        </div>;
      }}</Index>
      <button type="button" class="cursor-pointer text-blue-700 hover:underline" onClick={() => openRaw(props.review)}>Open raw JSON</button>
    </Show>
  </details>;
}

export function PrivacyReviewLink(props: { review?: PrivacyReview, id: string, callId: string }) {
  const index = () => props.review?.calls.findIndex(c => c.callId == props.callId) ?? -1;
  const jump = () => {
    const details = document.getElementById(props.id) as HTMLDetailsElement | null;
    if (!details) { return; }
    const target = props.id + "-" + index();
    const focus = () => document.getElementById(target)?.focus();
    if (details.open) { focus(); }
    else {
      details.addEventListener("toggle", focus, { once: true });
      details.open = true;
    }
  };
  return <Show when={index() >= 0}>
    <button type="button" class="ml-1 cursor-pointer px-1 text-neutral-500 hover:text-blue-700"
      aria-label="Show privacy decision" title="Show privacy decision" onClick={jump}>
      <i class="bi-shield" />
    </button>
  </Show>;
}

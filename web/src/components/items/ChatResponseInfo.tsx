/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, For, Show, createMemo } from "solid-js";
import type { ChatResponseInfo } from "../../store/StoreProvider_PerItem";
import { generationKeys, generationLabels } from "../../items/generation";
import { reasoningEffortLabel } from "../../items/query-configuration-labels";

const count = (n: number) => n.toLocaleString();
const duration = (ms: number) => ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(2)} s`;
const percent = (part: number, total: number) => `${(100 * part / total).toFixed(1)}%`;

function effortLabel(effort: string | null): string {
  if (!effort) { return "Default effort"; }
  return effort == "none" ? "Reasoning requested off" : `${reasoningEffortLabel(effort)} effort requested`;
}

function finishLabel(reason: string): string {
  switch (reason) {
    case "stop": return "Completed";
    case "length": return "Token limit reached";
    case "tool_calls": return "Called tools";
    case "content_filter": return "Content filtered";
    default: return reason;
  }
}

/** Estimates are only meaningful with a known uncached count or distinct stream arrivals.
 * In particular, usage and [DONE] can arrive well after the last generated token. */
function measurements(info: ChatResponseInfo) {
  const { promptTokens: input, cachedTokens: cached, completionTokens: output,
    contextLength, firstTokenMs, lastTokenMs, firstAnswerMs, durationMs } = info;
  const processed = input != null && cached != null && cached <= input ? input - cached : null;
  const fields: Array<{ label: string, value: string, estimate?: boolean }> = [];
  const rate = (label: string, reported: number | null, tokens: number | null, ms: number | null) => {
    const speed = reported ?? (tokens != null && tokens > 0 && ms != null && ms > 0 ? tokens * 1000 / ms : null);
    if (speed == null) { return; }
    const value = speed.toLocaleString(undefined, { maximumFractionDigits: speed < 10 ? 2 : 1 });
    fields.push({ label, value: `${reported == null ? "≈" : ""}${value} t/s`, estimate: reported == null });
  };
  if (durationMs != null) {
    rate("Prefill", info.prefillTps, processed, firstTokenMs);
    rate("Generation", info.generationTps, output == null ? null : output - 1,
      lastTokenMs != null && firstTokenMs != null ? lastTokenMs - firstTokenMs : null);
  }
  if (firstTokenMs != null) { fields.push({ label: "First token", value: duration(firstTokenMs) }); }
  if (firstAnswerMs != null) { fields.push({ label: "First answer", value: duration(firstAnswerMs) }); }
  if (durationMs != null) { fields.push({ label: "Request time", value: duration(durationMs) }); }
  if (input != null) { fields.push({ label: "Input tokens", value: count(input) }); }
  if (processed != null && cached != null && input != null) {
    fields.push({ label: "Cached", value: count(cached) + (input > 0 ? ` · ${percent(cached, input)}` : "") });
    fields.push({ label: "Processed", value: count(processed) });
  }
  if (output != null) { fields.push({ label: "Generated", value: count(output) }); }
  if (info.reasoningTokens != null) { fields.push({ label: "Reasoning tokens", value: count(info.reasoningTokens) }); }
  if (contextLength != null && input != null && output != null) {
    fields.push({ label: "Context used", value: `${percent(input + output, contextLength)} of ${count(contextLength)}` });
  }
  return fields;
}

export const ResponseInfo: Component<{ info: ChatResponseInfo }> = (props) => {
  const fields = createMemo(() => measurements(props.info));
  return (
    <section aria-label="Response information" class="mb-2 select-text rounded-control bg-neutral-50 px-2.5 py-2 text-[12px] leading-4 text-neutral-600">
      <div class="font-medium text-neutral-800 [overflow-wrap:anywhere]">{props.info.model}</div>
      <div class="mt-0.5 [overflow-wrap:anywhere]">
        {props.info.provider} · {effortLabel(props.info.effort)}
        <Show when={props.info.finishReason}>{reason => <> · <span title={reason()}>{finishLabel(reason())}</span></>}</Show>
      </div>
      <Show when={generationKeys(props.info.generation).length > 0}>
        <div class="mt-1 text-[11px] [overflow-wrap:anywhere]">
          <span class="font-medium">Requested settings</span> · {generationKeys(props.info.generation).map(key =>
            `${generationLabels[key]} ${key == "stop" ? JSON.stringify(props.info.generation!.stop) : props.info.generation![key]}`
          ).join(" · ")}
        </div>
      </Show>
      <Show when={fields().length > 0}>
        <dl class="mt-2 grid gap-x-3 gap-y-1.5 border-t border-neutral-200 pt-1.5 tabular-nums"
          style={{ "grid-template-columns": "repeat(auto-fit, minmax(min(100%, 110px), 1fr))" }}>
          <For each={fields()}>{field =>
            <div>
              <dt class="text-[11px] text-neutral-500">{field.label}</dt>
              <dd class="font-medium text-neutral-800">{field.value}</dd>
            </div>
          }</For>
        </dl>
      </Show>
      <Show when={fields().some(field => field.estimate)}>
        <div class="mt-1.5 text-[11px] text-neutral-500">≈ Estimated from stream timing. Queueing and buffering can affect speeds.</div>
      </Show>
    </section>
  );
};

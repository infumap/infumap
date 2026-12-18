/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { workRunUrl } from "../../items/work-actions";
import type { WorkRun } from "../../items/work-item";
import type { QueryChatActivityModelRound } from "../../store/StoreProvider_PerItem";
import { localFetch } from "../../util/localSession";
import type { Uid } from "../../util/uid";
import { QueryChatActivityRounds, formatChatActivityElapsed } from "../items/QueryChatActivity";
import { DIALOG_LINK_CLASS, DIALOG_NOTE_CLASS } from "../library/dialogStyle";


interface Activity {
  startedAt: number,
  finishedAt: number | null,
  outcome: string,
  rounds: Array<QueryChatActivityModelRound>,
}

/** The answer may be from an earlier run. Date this attempt from its own log. */
export const WorkRunActivity: Component<{ id: Uid, run: WorkRun }> = (props) => {
  const [expanded, setExpanded] = createSignal(false);
  const [activity, setActivity] = createSignal<Activity>();
  const [message, setMessage] = createSignal("");
  const run = createMemo(() => props.run);

  const runLabel = (data: Activity) => {
    const date = new Date(data.startedAt * 1000).toLocaleString();
    if (data.finishedAt == null) { return `${date} · Running`; }
    const elapsed = formatChatActivityElapsed(data.startedAt * 1000, data.finishedAt * 1000);
    const outcome = data.outcome == "done" ? "Done" : data.outcome == "irrelevant" ? "Not relevant" : "Failed";
    return `${date} · ${outcome} · ${elapsed}`;
  };

  // Only a visible, expanded run needs updates. Container sync replaces the run on a
  // rerun or cancellation. Abort the old read before it can overwrite the new one.
  let watching: Uid | undefined;
  createEffect(() => {
    const id = props.id;
    const { status, error } = run();
    // Keep the same rounds mounted when container sync announces completion, so an
    // open tool result stays open through the final refresh.
    if (!expanded() || status == "queued" || watching != id || error == "Cancelled.") {
      watching = undefined;
      setActivity(undefined);
    }
    if (!expanded()) { return; }
    if (status == "queued") { setMessage("Waiting to start…"); return; }
    setMessage(watching == id ? "" : "Loading activity…");
    watching = status == "running" ? id : undefined;
    const controller = new AbortController();
    const signal = controller.signal;
    let timer: number | undefined;
    const load = async () => {
      try {
        const response = await localFetch(`${workRunUrl(id)}?activity`, { signal });
        if (response.status == 404) {
          if (!signal.aborted) {
            setActivity(undefined);
            setMessage("No recorded run is available.");
          }
          return;
        }
        if (!response.ok) { throw new Error(); }
        const data: Activity = await response.json();
        if (signal.aborted) { return; }
        setActivity(data);
        setMessage("");
        if (data.finishedAt == null) { timer = window.setTimeout(load, 1000); }
      } catch {
        if (!signal.aborted) { setMessage("Could not load activity. Collapse and reopen to retry."); }
      }
    };
    void load();
    onCleanup(() => { controller.abort(); window.clearTimeout(timer); });
  });

  return (
    <div class="mt-2 rounded-control border border-chrome-line">
      <div class="flex items-center gap-2 bg-neutral-50 pr-2">
        <button type="button" class="flex grow cursor-pointer items-center gap-2 px-2 py-1.5 text-left text-[13px] text-neutral-700"
          aria-expanded={expanded()} onClick={() => setExpanded(!expanded())}>
          <i class={expanded() ? "bi-chevron-down" : "bi-chevron-right"} />
          {run().error == "Cancelled." ? "Last saved run" : "Run activity"}
        </button>
        <Show when={activity()}>
          <a href={workRunUrl(props.id)} target="_blank" rel="noopener" class={DIALOG_LINK_CLASS}>Open raw JSON</a>
        </Show>
      </div>
      <Show when={expanded()}>
        <div class="max-h-[42vh] overflow-y-auto border-t border-chrome-line px-2 py-2 text-[13px] text-neutral-700">
          <Show when={message()}>{text => <div role="status" class={DIALOG_NOTE_CLASS}>{text()}</div>}</Show>
          <Show when={activity()}>{data =>
            <>
              <div class={`mb-2 ${DIALOG_NOTE_CLASS}`}>{runLabel(data())}</div>
              <QueryChatActivityRounds rounds={() => data().rounds} running={() => data().finishedAt == null} />
              <Show when={data().finishedAt != null && data().rounds.length == 0}>
                <div class={DIALOG_NOTE_CLASS}>No model output was recorded.</div>
              </Show>
            </>
          }</Show>
        </div>
      </Show>
    </div>
  );
};

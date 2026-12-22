/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import type { ChatStreamingState } from "../../items/chat";
import { getChatRuntime } from "../../items/chat-runtime";
import type { WorkBatch } from "../../server";
import { useStore } from "../../store/StoreProvider";
import type { QueryChatTurnActivity } from "../../store/StoreProvider_PerItem";
import type { Uid } from "../../util/uid";
import { ChatPanelMarkdown } from "./ChatPanelMarkdown";
import { ChatSkillText, chatPromptSkills } from "./ChatSkillText";
import { QueryChatActivityRounds, formatChatActivityElapsed, queryChatActivityIsRunning } from "./QueryChatActivity";
import { WorkBatchRow } from "./WorkBatchRow";

function PanelPrompt(props: { rootId: Uid, queryId: Uid, onExpand: () => void }) {
  const store = useStore();
  const turn = createMemo(() => getChatRuntime(store, props.queryId).transcript.userTurns[props.rootId]);
  // Resolved attachments can arrive after the prompt was first drawn.
  const attachmentCount = createMemo(() => turn()?.attachments.filter(a => !a.inlineSkill).length ?? 0);
  const skills = createMemo(on(turn, () => chatPromptSkills(store, props.rootId)));
  const text = turn()?.text ?? "";
  const [expanded, setExpanded] = createSignal(false);
  const [overflows, setOverflows] = createSignal(false);
  const observePrompt = (el: HTMLDivElement) => {
    const observer = new ResizeObserver(() => {
      const long = el.scrollHeight > 3 * parseFloat(getComputedStyle(el).lineHeight);
      setOverflows(long);
      if (!long) { setExpanded(false); }
    });
    observer.observe(el);
    onCleanup(() => observer.disconnect());
  };
  const canToggle = () => overflows() && !skills();
  const toggle = () => {
    if (!expanded()) { props.onExpand(); }
    setExpanded(!expanded());
  };

  return (
    <div class="mb-2 rounded-control bg-neutral-50 px-2 py-1 text-[12px] leading-[17px] text-neutral-600">
      <div ref={observePrompt} class="select-text whitespace-pre-wrap wrap-anywhere"
        classList={{ "line-clamp-3": !skills() && !expanded(), "cursor-pointer": canToggle() }}
        onClick={() => {
          if (canToggle() && window.getSelection()?.isCollapsed !== false) { toggle(); }
        }}>
        <Show when={skills()} fallback={text}>
          {mentions => <ChatSkillText text={text} skills={mentions()} />}
        </Show>
      </div>
      <Show when={canToggle()}>
        <button type="button" class="cursor-pointer text-blue-700 hover:underline"
          aria-expanded={expanded()} onClick={toggle}>
          {expanded() ? "Show less" : "Show more"}
        </button>
      </Show>
      <Show when={attachmentCount() > 0}>
        <div class="text-neutral-400">
          {attachmentCount()} attachment{attachmentCount() == 1 ? "" : "s"}
        </div>
      </Show>
    </div>
  );
}

function PanelResponseInfo(props: { queryId: Uid, activity: QueryChatTurnActivity }) {
  // Long chats can contain many rounds of tool calls. Only mount their details while inspecting a turn.
  const [open, setOpen] = createSignal(false);
  const activity = props.activity;
  return <details class="mt-2 text-[12px] text-neutral-600" onToggle={ev => setOpen(ev.currentTarget.open)}>
    <summary class="cursor-pointer select-none hover:text-neutral-900">
      <i class="bi-info-circle mx-1" aria-hidden="true" />
      Response info{activity.completedAt != null && " · " + formatChatActivityElapsed(activity.startedAt, activity.completedAt)}
    </summary>
    <Show when={open()}>
      <div class="mt-2">
        <QueryChatActivityRounds rounds={() => activity.rounds} running={() => false}
          responseInfo={activity.assistantText == null ? "unsuccessful" : "completed"}
          chatTurn={{ queryId: props.queryId, requestId: activity.requestId }} />
      </div>
    </Show>
  </details>;
}

export function ChatPanelTranscript(props: { queryId: Uid, streaming: ChatStreamingState | null }) {
  const store = useStore();
  const chat = () => getChatRuntime(store, props.queryId).transcript;
  const roots = createMemo(() => {
    const { rootItemIds, userTurns } = chat();
    return rootItemIds.filter(id => userTurns[id] != null);
  });
  const records = createMemo(() => chat().turnActivities);
  const activities = createMemo(() => new Map(records().map(activity => [activity.requestId, activity])));
  const batchesByRequest = createMemo(() => {
    const batches = new Map<string, WorkBatch[]>();
    for (const batch of store.user.workBatches()) {
      if (batch.origin?.queryItemId != props.queryId) { continue; }
      const id = batch.origin.requestId;
      if (!batches.has(id)) { batches.set(id, []); }
      batches.get(id)!.push(batch);
    }
    return batches;
  });
  const [activityOpen, setActivityOpen] = createSignal(false);
  const [following, setFollowing] = createSignal(true);
  let body!: HTMLDivElement;
  let content!: HTMLDivElement;
  let lastFollowTop = 0;

  const atBottom = () => body.scrollHeight - body.clientHeight - body.scrollTop <= 2;
  const jumpToLatest = () => {
    setFollowing(true);
    body.scrollTop = body.scrollHeight;
    lastFollowTop = body.scrollTop;
  };
  const handleScroll = () => {
    // More text can arrive between a programmatic scroll and its scroll event. Only an upward movement
    // should pause following in that case, even if the bottom has already moved.
    if (following() && body.scrollTop >= lastFollowTop) { return; }
    if (atBottom()) {
      lastFollowTop = body.scrollTop;
      setFollowing(true);
    } else { pause(); }
  };
  const pause = () => setFollowing(false);
  onMount(() => {
    // Observe both sizes so the composer, panel resizing and streaming all respect the same scroll choice.
    const observer = new ResizeObserver(() => {
      if (following() || atBottom()) { jumpToLatest(); }
    });
    observer.observe(body);
    observer.observe(content);
    onCleanup(() => observer.disconnect());
  });
  createEffect(on(() => chat().requestId, id => {
    if (id != null) { jumpToLatest(); }
  }));

  return <div class="relative flex min-h-0 grow flex-col">
    <div ref={body} class="min-h-0 grow overflow-y-auto overscroll-contain"
      onScroll={handleScroll}
      onClick={ev => {
        // Opening Thinking or a previous response should leave its heading in view as the content grows.
        if (ev.target instanceof Element && ev.target.closest("details:not([open]) > summary")) { pause(); }
      }}>
      <div ref={content} class="px-3 py-2">
        <Show when={chat().loadState == "loading"}>
          <div class="text-[12px] text-neutral-500">Loading…</div>
        </Show>
        <For each={roots()}>{rootId => {
          const requestId = chat().userTurns[rootId].requestId;
          const activity = createMemo(() => activities().get(requestId));
          const live = createMemo(() => !activity() && props.streaming?.requestId == requestId ? props.streaming : null);
          const running = () => {
            const state = live();
            return state && queryChatActivityIsRunning(state.phase) ? state : null;
          };
          const answer = createMemo(() => activity()?.assistantText ?? live()?.answerPreview ?? "");
          const showAnswer = () => answer().trim() != "";
          const approvalPending = () => (live()?.pendingApprovals?.length ?? 0) > 0;
          return <div class="mb-4 last:mb-0">
            <PanelPrompt rootId={rootId} queryId={props.queryId} onExpand={pause} />
            <For each={chat().userTurns[rootId]?.steers}>{text =>
              <div class="mb-2 select-text whitespace-pre-wrap wrap-anywhere rounded-control bg-neutral-50 px-2 py-1 text-[12px] leading-[17px] text-neutral-600">
                ↳ {text}
              </div>
            }</For>
            <For each={batchesByRequest().get(requestId)}>{batch =>
              <div class="mb-2 rounded-control border border-chrome-line">
                <WorkBatchRow batch={batch} />
              </div>
            }</For>
            <Show when={running()}>{state =>
              <>
                <div class="mb-1 flex items-center gap-1.5 text-[12px] text-neutral-500">
                  <i class="bi-arrow-repeat animate-spin" aria-hidden="true" />
                  <span class="min-w-0 grow truncate">{state().statusText || "Responding…"}</span>
                  <button type="button" class="cursor-pointer text-[12px] text-blue-700 hover:underline"
                    aria-expanded={activityOpen() || approvalPending()}
                    onClick={() => setActivityOpen(!activityOpen())}>
                    <i class="bi-info-circle mr-1" aria-hidden="true" />{activityOpen() ? "Hide activity" : "Activity"}
                  </button>
                </div>
                <Show when={activityOpen() || approvalPending()}>
                  <div class="mb-2 rounded-control border border-chrome-line p-2 text-[12px]">
                    <QueryChatActivityRounds rounds={() => state().rounds} running={() => true}
                      panelAnswerVisible={showAnswer()}
                      chatTurn={{ queryId: props.queryId, requestId }}
                      errorMessage={() => state().errorMessage} requestId={() => requestId}
                      pendingApprovals={() => state().pendingApprovals} />
                  </div>
                </Show>
              </>
            }</Show>
            <Show when={showAnswer()}>
              <ChatPanelMarkdown text={answer()} />
            </Show>
            <Show when={activity()} keyed>{record => <>
              {record.assistantText == null &&
                <div class="select-text wrap-anywhere text-[12px] text-neutral-500">{record.outcome}</div>}
              <PanelResponseInfo queryId={props.queryId} activity={record} />
            </>}</Show>
          </div>;
        }}</For>
        <Show when={chat().runningElsewhere && !props.streaming}>
          <div class="text-[12px] text-neutral-500">A response is running in another window or tab.</div>
        </Show>
      </div>
    </div>
    <Show when={!following()}>
      <button type="button"
        class="absolute bottom-2 right-3 flex cursor-pointer items-center gap-1.5 rounded-full border border-neutral-300 bg-white px-3 py-1.5 text-[11px] font-medium text-neutral-600 shadow-sm hover:bg-control-hover"
        onClick={jumpToLatest}>
        Jump to latest <i class="bi-arrow-down" aria-hidden="true" />
      </button>
    </Show>
  </div>;
}

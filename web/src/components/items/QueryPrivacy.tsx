/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Show, createSignal, onMount } from "solid-js";
import { server } from "../../server";
import type { Uid } from "../../util/uid";

export function ChatTopicPermissions(props: { chatId: Uid }) {
  const [topics, setTopics] = createSignal<Array<{ id: Uid, topic: string }>>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const request = async (action: Parameters<typeof server.chatTopics>[1]) => {
    if (busy()) { return; }
    setBusy(true);
    setError(undefined);
    try {
      setTopics(await server.chatTopics(props.chatId, action));
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  };
  onMount(() => void request({ operation: "list" }));

  const count = () => topics()?.length ?? 0;
  return <Show when={count() > 0 || error()}>
    <div class="border-b border-chrome-line px-3 py-2 text-[12px]"
      onKeyDown={ev => { if (ev.key != "Tab") { ev.stopPropagation(); } }}>
      <Show when={count() > 0}>
        <details>
          <summary class="cursor-pointer font-medium">{count()} allowed {count() == 1 ? "topic" : "topics"} in this chat</summary>
          <For each={topics()}>{grant =>
            <div class="flex items-center justify-between gap-2 py-1">
              <span class="select-text break-words" style="overflow-wrap: anywhere;">{grant.topic}</span>
              <button type="button" class="cursor-pointer text-neutral-600 underline" disabled={busy()}
                aria-label={"Revoke " + grant.topic} onClick={() => void request({ operation: "revoke", id: grant.id })}>Revoke</button>
            </div>
          }</For>
        </details>
      </Show>
      <Show when={error()}><div role="alert" class="mt-1 text-red-700">{error()}
        <button type="button" class="ml-2 cursor-pointer underline" onClick={() => void request({ operation: "list" })}>Reload</button>
      </div></Show>
    </div>
  </Show>;
}

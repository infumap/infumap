/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Show, createSignal, onMount } from "solid-js";
import { server } from "../../server";
import { useStore } from "../../store/StoreProvider";
import type { Uid } from "../../util/uid";

const field = "min-w-0 rounded-xs border border-control-border bg-white px-2 py-1 text-[12px] text-neutral-900";
const button = "cursor-pointer rounded-xs border border-control-border bg-white px-2 py-1 text-[12px] hover:bg-control-hover disabled:cursor-default disabled:opacity-50";
const bytes = (text: string) => new TextEncoder().encode(text.trim()).length;

export function AccountPrivacyPreferences() {
  const profiles = useStore().general.queryProfiles;
  const saved = () => profiles.collection()?.preferences.privacyPreferences ?? "";
  const [draft, setDraft] = createSignal<{ expected: string, text: string }>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const text = () => draft()?.text ?? saved();
  const changedElsewhere = () => draft() != null && draft()!.expected != saved();
  const reset = () => { setDraft(undefined); setError(undefined); };
  const save = async () => {
    const edit = draft();
    if (edit == null || busy() || changedElsewhere()) { return; }
    setBusy(true);
    try {
      await profiles.setPrivacyPreferences(edit.expected, edit.text);
      reset();
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  };

  return <div class="mt-2 text-[12px]">
    <label class="block font-medium">Account privacy preferences
      <textarea class={field + " mt-1 block w-full resize-y font-normal"} rows={3} value={text()}
        disabled={busy() || profiles.collection() == null}
        placeholder="Ask before revealing an interest in health. Never disclose my holdings."
        onInput={ev => setDraft({ expected: draft()?.expected ?? saved(), text: ev.currentTarget.value })} />
    </label>
    <div class="mt-1 text-[11px] text-neutral-600">Guidance for the GPU reviewer in all Guarded chats and their background work. Clear and save to remove it.</div>
    <Show when={draft()}>
      <div class="mt-1 flex items-center gap-2">
        <button type="button" class={button} disabled={busy() || bytes(text()) > 1024 || changedElsewhere()}
          onClick={() => void save()}>Save preferences</button>
        <button type="button" class="cursor-pointer underline" disabled={busy()} onClick={reset}>{changedElsewhere() ? "Reload" : "Cancel"}</button>
        <span class={bytes(text()) > 1024 ? "text-red-700" : "text-neutral-500"}>{bytes(text())}/1024 bytes</span>
      </div>
    </Show>
    <Show when={changedElsewhere() || error()}>
      <div role="alert" class="mt-1 text-red-700">{changedElsewhere() ? "Preferences changed elsewhere. Reload before editing." : error()}</div>
    </Show>
  </div>;
}

/** Mount keyed by live chat ID so a draft can never be saved in the next chat. */
export function ChatTopicPermissions(props: { chatId: Uid }) {
  const [topics, setTopics] = createSignal<Array<{ id: Uid, topic: string }>>();
  const [topic, setTopic] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const request = async (action: Parameters<typeof server.chatTopics>[1]) => {
    if (busy()) { return; }
    setBusy(true);
    setError(undefined);
    try {
      setTopics(await server.chatTopics(props.chatId, action));
      if (action.operation == "grant") { setTopic(""); }
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  };
  onMount(() => void request({ operation: "list" }));

  return <div class="mt-2 text-[12px]" onKeyDown={ev => { if (ev.key != "Tab") { ev.stopPropagation(); } }}>
    <div class="font-medium">Allowed topics in this chat</div>
    <div class="my-1 text-[11px] text-neutral-600">Allow public research that reveals your interest in a topic, including in work started here. This does not authorize sharing personal details. Applies from the next review until revoked.</div>
    <For each={topics()}>{grant =>
      <div class="flex items-center justify-between gap-2 py-1">
        <span class="select-text break-words" style="overflow-wrap: anywhere;">{grant.topic}</span>
        <button type="button" class="cursor-pointer text-neutral-600 underline" disabled={busy()}
          aria-label={"Revoke " + grant.topic} onClick={() => void request({ operation: "revoke", id: grant.id })}>Revoke</button>
      </div>
    }</For>
    <Show when={topics() != null}>
      <div class="flex gap-1">
        <input type="text" class={field + " grow"} placeholder="Specific topic" aria-label="Topic for public research"
          value={topic()} disabled={busy()} onInput={ev => setTopic(ev.currentTarget.value)} />
        <button type="button" class={button} disabled={busy() || !topic().trim() || bytes(topic()) > 128 || topics()!.length >= 8}
          onClick={() => void request({ operation: "grant", topic: topic().trim() })}>Allow topic</button>
      </div>
      <Show when={bytes(topic()) > 128}><div role="alert" class="text-red-700">Use up to 128 bytes.</div></Show>
      <Show when={topics()!.length >= 8}><div>Revoke a topic to add another.</div></Show>
    </Show>
    <Show when={error()}><div role="alert" class="mt-1 text-red-700">{error()}
      <button type="button" class="ml-2 cursor-pointer underline" onClick={() => void request({ operation: "list" })}>Reload</button>
    </div></Show>
  </div>;
}

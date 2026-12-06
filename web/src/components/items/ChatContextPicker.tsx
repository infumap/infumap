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

import { For, Show, createMemo, createSignal } from "solid-js";
import { CHAT_ATTACHMENTS_MAX_COUNT, type ChatDraftAttachment } from "../../items/chat-attachment";
import {
  chatContextAttachments, chatContextEntries, chatContextReadExtent, type ChatContextEntry,
} from "../../items/chat-context";
import type { QueryItem } from "../../items/query-item";
import { navigateToInfumapItemUrl } from "../../layout/navigation";
import { useStore } from "../../store/StoreProvider";
import { DIALOG_NOTE_CLASS, MENU_SEPARATOR_CLASS, dialogButtonClass } from "../library/dialogStyle";
import { QueryPickerPopover } from "./QueryPickerPopover";

interface ChatContextPickerProps {
  queryItem: () => QueryItem,
  /** Starts a new chat with these attachments in its draft. `errors` say what could not be attached. */
  onNewChat: (attachments: Array<ChatDraftAttachment>, errors: Array<string>) => void,
}

/**
 * "Context · N": what the model has been given in the chat, from its attachments and its reads. A list rather than
 * chips, as a long chat gathers many. Nothing in it can be removed, as the chat is an append-only log; a new chat can
 * start with some of it, each item read again. Shown in the chat panel and under the Queries page's chat composer.
 */
export function ChatContextPicker(props: ChatContextPickerProps) {
  const store = useStore();
  const entries = createMemo(() => chatContextEntries(store, props.queryItem()));
  const attached = () => entries().filter(entry => entry.kind == "attached");
  const reads = () => entries().filter(entry => entry.kind == "read");
  const [selected, setSelected] = createSignal<ReadonlySet<string>>(new Set());
  const [preparing, setPreparing] = createSignal(false);

  const toggle = (key: string) => {
    const next = new Set(selected());
    if (!next.delete(key)) { next.add(key); }
    setSelected(next);
  };
  const full = () => selected().size >= CHAT_ATTACHMENTS_MAX_COUNT;

  const newChat = async (close: () => void) => {
    const chosen = entries().filter(entry => selected().has(entry.key));
    if (chosen.length == 0 || preparing()) { return; }
    setPreparing(true);
    try {
      const { attachments, errors } = await chatContextAttachments(store, props.queryItem(), chosen);
      close();
      props.onNewChat(attachments, errors);
    } finally {
      setPreparing(false);
    }
  };

  const row = (entry: ChatContextEntry, close: () => void) => {
    const read = entry.kind == "read";
    const checked = () => selected().has(entry.key);
    const detail = read ? chatContextReadExtent(entry) : `message ${entry.turn}`;
    return (
      <div class="flex items-center gap-1.5 rounded-control px-[3px] hover:bg-control-hover">
        <input type="checkbox" class="shrink-0 accent-neutral-700" checked={checked()}
          disabled={!checked() && full()}
          aria-label={`Start a new chat with ${entry.title}`}
          onChange={() => toggle(entry.key)} />
        {/* A read is drawn lighter: the model was given part of it, or a listing, not its whole text. */}
        <i class={`${read ? "bi-file-earmark text-neutral-400" : "bi-file-earmark-text text-neutral-500"} shrink-0 text-[12px]`}
          aria-hidden="true" />
        <Show when={entry.itemId} fallback={
          <span class="min-w-0 grow truncate py-[3px] text-[13px] leading-[20px] text-black" title={entry.title}>
            {entry.title}
          </span>}>
          {itemId =>
            <button type="button"
              class={`min-w-0 grow cursor-pointer truncate py-[3px] text-left text-[13px] leading-[20px] ${read ? "text-neutral-600" : "text-black"}`}
              title={`Open ${entry.title}`}
              onClick={() => { close(); void navigateToInfumapItemUrl(store, `infumap://${itemId()}`); }}>
              {entry.title}
            </button>}
        </Show>
        <span class="shrink-0 text-[11px] leading-[16px] text-neutral-500">{detail}</span>
      </div>
    );
  };

  return (
    <Show when={entries().length > 0}>
      <QueryPickerPopover width={340} ariaLabel="Context" title="What the model has been given in this chat"
        onOpen={() => setSelected(new Set<string>())}
        label={<span class="min-w-0 truncate">Context · {entries().length}</span>}>
        {close => <div class="flex min-h-0 flex-col">
          <div class="min-h-0 overflow-y-auto p-[3px]">
            <Show when={attached().length > 0}>
              <div class={`${DIALOG_NOTE_CLASS} px-[3px] pb-[2px]`}>Attached</div>
              <For each={attached()}>{entry => row(entry, close)}</For>
            </Show>
            <Show when={reads().length > 0}>
              <Show when={attached().length > 0}><div class={MENU_SEPARATOR_CLASS} /></Show>
              <div class={`${DIALOG_NOTE_CLASS} px-[3px] pb-[2px]`}>Read by the model</div>
              <For each={reads()}>{entry => row(entry, close)}</For>
            </Show>
          </div>
          <div class="flex shrink-0 items-center gap-2 border-t border-chrome-line px-[6px] py-[6px]">
            <span class={`${DIALOG_NOTE_CLASS} grow`}>
              {full() ? `At most ${CHAT_ATTACHMENTS_MAX_COUNT} items.` : "Choose what a new chat starts with."}
            </span>
            <button type="button" class={dialogButtonClass()}
              disabled={selected().size == 0 || preparing()}
              onClick={() => void newChat(close)}>
              {preparing() ? "Reading…" : "New chat with selected"}
            </button>
          </div>
        </div>}
      </QueryPickerPopover>
    </Show>
  );
}

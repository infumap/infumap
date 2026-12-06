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

import { For, Show, createMemo } from "solid-js";
import { chatContextEntries, chatContextReadExtent, type ChatContextEntry } from "../../items/chat-context";
import type { QueryItem } from "../../items/query-item";
import { navigateToInfumapItemUrl } from "../../layout/navigation";
import { useStore } from "../../store/StoreProvider";
import { DIALOG_NOTE_CLASS, MENU_SEPARATOR_CLASS, menuItemClass } from "../library/dialogStyle";
import { QueryPickerPopover } from "./QueryPickerPopover";

/**
 * "Context · N": what the model has been given in the chat, from its attachments and its reads. A list rather than
 * chips, as a long chat gathers many. It only shows: nothing in it can be removed, as the chat is an append-only log.
 * To start over, start a new chat; the page the user is on is offered to it again.
 *
 * An earlier version could start a new chat with chosen entries, each read again. It was dropped as more machinery
 * (selection, limits, partial failures, two places to start the chat) than its use justified: the page, the usual
 * thing to carry over, is offered to a new chat anyway, and the model can find what it read again.
 */
export function ChatContextPicker(props: { queryItem: () => QueryItem }) {
  const store = useStore();
  const entries = createMemo(() => chatContextEntries(store, props.queryItem()));
  const attached = () => entries().filter(entry => entry.kind == "attached");
  const reads = () => entries().filter(entry => entry.kind == "read");

  const row = (entry: ChatContextEntry, close: () => void) => {
    const read = entry.kind == "read";
    const detail = read ? chatContextReadExtent(entry) : `message ${entry.turn}`;
    const content = <>
      {/* A read is drawn lighter: the model was given part of it, or a listing, not its whole text. */}
      <i class={`${read ? "bi-file-earmark text-neutral-400" : "bi-file-earmark-text text-neutral-500"} w-[14px] shrink-0 text-center text-[12px]`}
        aria-hidden="true" />
      <span class={`min-w-0 grow truncate ${read ? "text-neutral-600" : ""}`}>{entry.title}</span>
      <span class="shrink-0 text-[11px] text-neutral-500">{detail}</span>
    </>;
    return (
      <Show when={entry.itemId} fallback={
        <div class="flex w-full items-center gap-1.5 p-[3px] text-[13px] leading-[20px] text-black" title={entry.title}>
          {content}
        </div>}>
        {itemId =>
          <button type="button" class={`${menuItemClass()} flex items-center gap-1.5`} title={`Open ${entry.title}`}
            onClick={() => { close(); void navigateToInfumapItemUrl(store, `infumap://${itemId()}`); }}>
            {content}
          </button>}
      </Show>
    );
  };

  return (
    <Show when={entries().length > 0}>
      <QueryPickerPopover width={320} ariaLabel="Context" title="What the model has been given in this chat"
        label={<span class="min-w-0 truncate">Context · {entries().length}</span>}>
        {close => <div class="min-h-0 overflow-y-auto p-[3px]">
          <Show when={attached().length > 0}>
            <div class={`${DIALOG_NOTE_CLASS} px-[3px] pb-[2px]`}>Attached</div>
            <For each={attached()}>{entry => row(entry, close)}</For>
          </Show>
          <Show when={reads().length > 0}>
            <Show when={attached().length > 0}><div class={MENU_SEPARATOR_CLASS} /></Show>
            <div class={`${DIALOG_NOTE_CLASS} px-[3px] pb-[2px]`}>Read by the model</div>
            <For each={reads()}>{entry => row(entry, close)}</For>
          </Show>
        </div>}
      </QueryPickerPopover>
    </Show>
  );
}

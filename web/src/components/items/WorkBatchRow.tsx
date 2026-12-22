/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Show, createSignal, createUniqueId, onCleanup } from "solid-js";
import { showWorkItemMessage, stopWorkBatch, workActionErrorText } from "../../items/work-actions";
import type { WorkBatch } from "../../server";
import { useStore } from "../../store/StoreProvider";
import { TransientMessageType, type TransientMessage } from "../../store/StoreProvider_Overlay";
import type { Uid } from "../../util/uid";
import { dialogButtonClass } from "../library/dialogStyle";
import { plural } from "../toolbar/networkStatusSummary";

// The same batch can appear in chat and the toolbar, and either view can reopen mid-request.
const [stopping, setStopping] = createSignal<Uid[]>([]);

// The popover covers the toolbar's transient message. Use whichever view is visible when Stop returns.
let reportInPopover: ((result: TransientMessage) => void) | undefined;

export function WorkBatchStatus() {
  const [message, setMessage] = createSignal<TransientMessage>();
  reportInPopover = setMessage;
  onCleanup(() => { reportInPopover = undefined; });
  return <div role="status">
    <Show when={message()}>{result =>
      <div class="px-3 pt-2 text-[12px] wrap-anywhere" classList={{ "text-red-700": result().type == TransientMessageType.Error }}>
        {result().text}
      </div>
    }</Show>
  </div>;
}

export function WorkBatchRow(props: { batch: WorkBatch }) {
  const store = useStore();
  const id = props.batch.batchId;
  const descriptionId = createUniqueId();
  const pending = () => stopping().includes(id);
  const stop = async () => {
    if (pending()) { return; }
    const userId = store.user.getUser().userId;
    setStopping(ids => [...ids, id]);
    let message: TransientMessage;
    try {
      const count = await stopWorkBatch(store, id);
      message = { type: TransientMessageType.Info, text: `Stopped ${plural(count, "work item")}.` };
    } catch (e) {
      message = { type: TransientMessageType.Error, text: workActionErrorText("Could not stop the batch", e) };
    } finally {
      setStopping(ids => ids.filter(other => other != id));
    }
    if (store.user.getUserMaybe()?.userId != userId) { return; }
    if (reportInPopover) { reportInPopover(message); }
    else { showWorkItemMessage(store, message.text, message.type); }
  };

  return <div class="flex items-center gap-2 p-2 text-[12px] leading-[17px]">
    <div id={descriptionId} class="min-w-0 grow">
      <div class="line-clamp-2 wrap-anywhere font-medium text-neutral-800" title={props.batch.label}>{props.batch.label}</div>
      <div class="text-neutral-600 tabular-nums">{props.batch.running} running · {props.batch.queued} queued</div>
    </div>
    <button type="button" class={dialogButtonClass()} aria-describedby={descriptionId} disabled={pending()} onClick={stop}>
      {pending() ? "Stopping…" : "Stop batch"}
    </button>
  </div>;
}

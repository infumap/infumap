/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Show, createMemo } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { QueryPickerPopover } from "../items/QueryPickerPopover";
import { WorkBatchRow, WorkBatchStatus } from "../items/WorkBatchRow";
import { DialogHeader } from "../library/dialogStyle";

export function Toolbar_BackgroundWork() {
  const store = useStore();
  const pending = createMemo(() => store.user.workBatches().reduce((sum, batch) => sum + batch.running + batch.queued, 0));
  const title = () => pending() ? `Background work (${pending()} pending)` : "Background work";

  return <QueryPickerPopover width={340} title={title()} ariaLabel={title()}
    buttonAppearance={{
      class: "relative ml-[3px] inline-flex h-[21px] items-center rounded-control align-top text-[14px] text-neutral-800 cursor-pointer hover:bg-control-hover",
      style: "line-height: 21px; top: 2px;",
    }}
    label={<>
      <i class="bi-list-task w-[21px] text-center" aria-hidden="true" />
      <Show when={pending() > 0}>
        <span class="min-w-4 rounded-full bg-blue-700 px-1 text-center text-[11px] leading-4 font-medium text-white tabular-nums">
          {pending()}
        </span>
      </Show>
    </>}>
    {() => <>
      <div data-picker-autofocus tabindex={-1} class="outline-none">
        <DialogHeader title="Background work" />
      </div>
      <WorkBatchStatus />
      <div class="min-h-0 divide-y divide-chrome-line overflow-y-auto px-1">
        <For each={store.user.workBatches()} fallback={<div class="p-2 text-[12px] text-neutral-500">No background work.</div>}>
          {batch => <WorkBatchRow batch={batch} />}
        </For>
      </div>
    </>}
  </QueryPickerPopover>;
}

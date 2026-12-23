/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import type { JSX } from "solid-js";

/** Stack the labels when Chats shares the window with a wide list or dock. */
export function NewChatSetting(props: { label: string, children: JSX.Element }) {
  return <div role="group" aria-label={props.label}
    class="grid min-w-0 gap-x-3 gap-y-1 @min-[440px]:grid-cols-[72px_minmax(0,1fr)]">
    <div class="font-medium text-neutral-600 @min-[440px]:leading-8">{props.label}</div>
    <div class="flex min-h-8 min-w-0 flex-wrap items-center gap-x-3 gap-y-1.5">{props.children}</div>
  </div>;
}

export const shortcutClass = "max-w-full cursor-pointer truncate rounded-control px-2 py-1 text-[13px] text-neutral-600 enabled:hover:bg-control-hover enabled:hover:text-black disabled:cursor-default disabled:opacity-50";

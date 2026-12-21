/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, createEffect, createSignal, on, onCleanup } from "solid-js";
import { navigateToSearchStatus } from "../../layout/navigation";
import { requestContainerSyncSoon, type SearchStatus } from "../../server";
import { useStore } from "../../store/StoreProvider";

export function QuerySearchStatusLinks(props: { style: string }) {
  const store = useStore();
  const [status, setStatus] = createSignal<SearchStatus | null>(null);

  createEffect(on(() => store.user.getUserMaybe()?.userId, userId => {
    setStatus(null);
    if (!userId) { return; }
    onCleanup(store.search.subscribeStatus(setStatus));
    requestContainerSyncSoon(store);
  }));

  const pages = () => {
    const user = store.user.getUserMaybe();
    if (!user) { return []; }
    return [
      { id: user.searchAttentionPageId, icon: "bi-exclamation-triangle", name: "Search needs attention", attention: true },
      { id: user.searchProcessingPageId, icon: "bi-hourglass-split", name: "Search processing", attention: false },
    ];
  };

  return (
    <div class="absolute flex items-center gap-3 text-[12px] text-neutral-400" style={props.style}>
      <For each={pages()}>{page => {
        const count = () => (page.attention ? status()?.attentionCount : status()?.processingCount) ?? 0;
        const title = () => {
          const current = status();
          if (!current) { return ""; }
          const notes = [String(count())];
          if (count() > current.pageLimit) { notes.push(`showing ${current.pageLimit}`); }
          if (current.checking) { notes.push("checking"); }
          return `${page.name} (${notes.join(", ")})`;
        };
        return (
          <button type="button" class="flex cursor-pointer items-center gap-1 hover:text-neutral-700"
            classList={{ "hidden": status() == null, "text-amber-600": page.attention && count() > 0 }}
            title={title()} aria-label={title()}
            onMouseDown={ev => {
              ev.preventDefault();
              ev.stopPropagation();
              void navigateToSearchStatus(store, page.id);
            }}
            onMouseUp={ev => {
              ev.preventDefault();
              ev.stopPropagation();
            }}>
            <i class={page.icon} />
            <span>{count()}</span>
          </button>
        );
      }}</For>
    </div>
  );
}

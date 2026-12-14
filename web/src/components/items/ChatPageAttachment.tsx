/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { dismissChatPanelImplicitPage } from "../../items/chat-panel";
import { itemState } from "../../store/ItemState";
import { useStore } from "../../store/StoreProvider";
import type { Uid } from "../../util/uid";

/** The dashed chip follows the draft into Queries. Its contents are only read on send. */
export function ChatPageAttachment(props: { pageId: Uid }) {
  const store = useStore();
  const title = () => (itemState.get(props.pageId) as { title?: string } | undefined)?.title?.trim() || "Untitled";
  return (
    <span class="inline-flex max-w-[180px] shrink-0 items-center gap-1 rounded-control border border-dashed border-neutral-400 bg-white px-1.5 text-[12px] leading-[20px] text-neutral-700"
      title={`${title()} will be sent with your message. Remove it to send without its contents.`}>
      <i class="bi-file-earmark text-neutral-500" aria-hidden="true" />
      <span class="min-w-0 truncate">{title()}</span>
      <button type="button" class="cursor-pointer text-neutral-500 hover:text-neutral-900"
        title="Don't send this page's contents" aria-label={`Don't send the contents of ${title()}`}
        onClick={() => dismissChatPanelImplicitPage(store)}>×</button>
    </span>
  );
}

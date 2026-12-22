/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Show } from "solid-js";
import { showChatMessage } from "../../items/chat";
import { type ChatDraftAttachment, chatAttachmentSizeBytes, estimateChatAttachmentTokens } from "../../items/chat-attachment";
import { useStore } from "../../store/StoreProvider";
import { TransientMessageType } from "../../store/StoreProvider_Overlay";
import { formatBytes } from "../../util/item-metadata";
import { openPlainTextInNewTab } from "../../util/remoteFile";

export function ChatDraftAttachmentButton(props: { attachment: ChatDraftAttachment, compact?: boolean }) {
  const store = useStore();
  const label = () => `Open ${props.attachment.title} in a new tab`;
  const open = async () => {
    try {
      await openPlainTextInNewTab(async () => props.attachment.text);
    } catch (error) {
      showChatMessage(store, error instanceof Error ? error.message : "Could not open the attachment.", TransientMessageType.Error);
    }
  };
  return (
    <button type="button" title={label()} aria-label={label()}
      class={`group flex min-w-0 cursor-pointer items-center ${props.compact ? "gap-1" : "h-full gap-1.5"}`}
      onMouseDown={ev => ev.preventDefault()} onClick={() => void open()}>
      <i class="bi-file-earmark-text shrink-0 text-control-text" aria-hidden="true" />
      <span class="min-w-0 truncate group-hover:underline">{props.attachment.title}</span>
      <Show when={!props.compact}>
        <span class="shrink-0 text-[11px] tabular-nums text-[#777]">
          {formatBytes(chatAttachmentSizeBytes(props.attachment.text))} · ~{estimateChatAttachmentTokens([props.attachment]).toLocaleString("en-US")} tokens
        </span>
      </Show>
    </button>
  );
}

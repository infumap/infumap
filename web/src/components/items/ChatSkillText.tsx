/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, createMemo } from "solid-js";
import { ClientOnlyItemKind } from "../../items/base/item";
import { showChatMessage } from "../../items/chat";
import { getChatRuntime } from "../../items/chat-runtime";
import { savedSkillSegments } from "../../items/query-skill";
import { server } from "../../server";
import { itemState } from "../../store/ItemState";
import { type StoreContextModel, useStore } from "../../store/StoreProvider";
import { TransientMessageType } from "../../store/StoreProvider_Overlay";
import { openPlainTextInNewTab } from "../../util/remoteFile";
import type { Uid } from "../../util/uid";

/** Only resolve mentions against the snapshots of this particular user message. */
export function chatPromptSkills(store: StoreContextModel, rootId: Uid) {
  const root = itemState.get(rootId);
  const page = root && itemState.get(root.parentId);
  if (page?.clientOnlyKind != ClientOnlyItemKind.QueryChatPage) { return null; }
  const query = itemState.get(page.parentId);
  if (!query) { return null; }
  const turn = getChatRuntime(store, query.id).transcript.userTurns[rootId];
  if (!turn?.attachments.some(a => a.inlineSkill)) { return null; }
  return { queryId: query.id, origin: query.origin, attachments: turn.attachments };
}

export function ChatSkillText(props: { text: string, skills: NonNullable<ReturnType<typeof chatPromptSkills>> }) {
  const store = useStore();
  const attachments = createMemo(() => props.skills.attachments);
  const segments = createMemo(() => savedSkillSegments(props.text,
    new Map(attachments().filter(a => a.inlineSkill).map(a => [a.title, a.id]))));
  const open = async (id: Uid) => {
    const { queryId, origin } = props.skills;
    try {
      await openPlainTextInNewTab(() => server.loadChatAttachment(queryId, id, origin));
    } catch (error) {
      showChatMessage(store, error instanceof Error ? error.message : "Could not open the saved skill.", TransientMessageType.Error);
    }
  };
  return <For each={segments()}>{segment => {
    const id = segment.attachmentId;
    if (!id) { return segment.text; }
    return <span role="link" tabIndex={0} title="Open the instructions sent with this message in a new tab"
      class="cursor-pointer text-blue-600 underline underline-offset-2 hover:text-blue-800"
      onKeyDown={event => {
        if (event.key != "Enter") { return; }
        event.preventDefault();
        event.stopPropagation();
        void open(id);
      }}
      onClick={event => {
        event.stopPropagation();
        if (window.getSelection()?.isCollapsed !== false) { void open(id); }
      }}>{segment.text}</span>;
  }}</For>;
}

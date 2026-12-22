/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { createSignal } from "solid-js";
import type { StoreContextModel } from "../store/StoreProvider";
import type { Uid } from "../util/uid";
import { CHAT_ATTACHMENTS_MAX_COUNT, pastedItemAttachment, type ChatDraftAttachment } from "./chat-attachment";
import type { DraftSkillSelection } from "./query-skill";

export const ATTACHMENT_LIMIT_MESSAGE = `A message can have at most ${CHAT_ATTACHMENTS_MAX_COUNT} attachments.`;
const EMPTY_SKILL_SELECTION: DraftSkillSelection = { text: "", mentions: [] };

/** The attachment queue belongs to the draft so a paste can finish after the user switches composers. */
export function createChatDraft() {
  const [text, setText] = createSignal("");
  const [attachments, setAttachments] = createSignal<Array<ChatDraftAttachment>>([]);
  const [skills, setSkills] = createSignal(EMPTY_SKILL_SELECTION);
  const [pending, setPending] = createSignal(0);
  const [steering, setSteering] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  let generation = 0;
  let queue = Promise.resolve();

  const reset = () => {
    generation++;
    queue = Promise.resolve();
    setText("");
    setAttachments([]);
    setSkills(EMPTY_SKILL_SELECTION);
    setPending(0);
    setSteering(false);
    setError(null);
  };

  const atLimit = () => attachments().length + pending() >= CHAT_ATTACHMENTS_MAX_COUNT;
  const attachItems = (store: StoreContextModel, itemIds: Array<Uid>) => {
    const userId = store.user.getUserMaybe()?.userId;
    if (userId == null) { return; }
    if (pending() == 0) { setError(null); }
    const current = generation;
    for (const id of itemIds) {
      if (atLimit()) {
        setError(ATTACHMENT_LIMIT_MESSAGE);
        return;
      }
      setPending(count => count + 1);
      queue = queue.then(async () => {
        if (current != generation) { return; }
        const attachment = store.user.getUserMaybe()?.userId == userId ? await pastedItemAttachment(id, userId) : null;
        if (current != generation) { return; }
        setPending(count => count - 1);
        if (attachment == null || store.user.getUserMaybe()?.userId != userId) { return; }
        if (typeof attachment == "string") {
          setError(attachment);
        } else {
          setAttachments(items => [...items, attachment]);
        }
      });
    }
  };

  return {
    text, setText, attachments, setAttachments, skills, setSkills, pending, setPending, error, setError,
    reset, atLimit, attachItems, steering, setSteering, generation: () => generation,
  };
}

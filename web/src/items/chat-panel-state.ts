/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { createSignal } from "solid-js";
import type { Uid } from "../util/uid";

interface Panel {
  chatId: Uid | null,
  /** Where an unpinned panel is displayed, which can differ from where the conversation started. */
  pageId: Uid | null,
  pinned: boolean,
}

interface LastChat {
  chatId: Uid,
  pageId: Uid,
}

/** Only the last conversation can resume. Looking at New Chat on another page doesn't start a conversation. */
export function createChatPanelState() {
  const [panel, setPanel] = createSignal<Panel | null>(null);
  let last: LastChat | null = null;
  let storageKey: string | null = null;

  // Reloading always closes the panel. Keep just the shortcut's destination in this tab, separately for each account.
  function reset(userId: Uid | null) {
    setPanel(null);
    last = null;
    storageKey = userId == null ? null : `infumap.lastChat.${userId}`;
    if (storageKey == null) { return; }
    try {
      const saved = JSON.parse(sessionStorage.getItem(storageKey) ?? "null");
      if (typeof saved?.chatId == "string" && typeof saved.pageId == "string") { last = saved; }
    } catch { /* storage off or unreadable */ }
  }

  function remember(chat: LastChat | null) {
    last = chat;
    if (storageKey == null) { return; }
    try {
      if (last == null) { sessionStorage.removeItem(storageKey); }
      else { sessionStorage.setItem(storageKey, JSON.stringify(last)); }
    } catch { /* storage full or off */ }
  }

  function open(pageId: Uid | null) {
    if (panel() != null) { return; }
    const chatId = last != null && last.pageId == pageId ? last.chatId : null;
    setPanel({ pageId, chatId, pinned: false });
  }

  function select(chatId: Uid) {
    setPanel(current => current && { ...current, chatId });
  }

  function newChat() {
    remember(null);
    setPanel(current => current && { ...current, chatId: null });
  }

  function startChat(chatId: Uid, pageId: Uid | null) {
    remember(pageId == null ? null : { chatId, pageId });
    // Preparing the first message can outlive the panel. Leave a different chat or page alone.
    const current = panel();
    if (current && current.chatId == null && (current.pinned || current.pageId == pageId)) { select(chatId); }
  }

  function pin(chatId: Uid) {
    setPanel({ chatId, pageId: null, pinned: true });
  }

  function togglePin(pageId: Uid | null) {
    setPanel(current => current && { ...current, pageId, pinned: !current.pinned });
  }

  function close() { setPanel(null); }

  function changePage(pageId: Uid | null) {
    const current = panel();
    if (current && !current.pinned && current.pageId != pageId) { close(); }
  }

  return {
    isOpen: () => panel() != null,
    pinned: () => panel()?.pinned == true,
    chatId: () => panel()?.chatId ?? null,
    reset, remember, open, select, newChat, startChat, pin, togglePin, close, changePage,
  };
}

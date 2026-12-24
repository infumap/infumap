/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import assert from "node:assert/strict";
import test from "node:test";
import { createChatPanelState } from "../src/items/chat-panel-state.ts";

test("an unpinned panel closes on page changes and resumes only on the first message's page", () => {
  const panel = createChatPanelState();
  panel.open("home");
  assert.equal(panel.pinned(), false);
  panel.startChat("one", "home");
  panel.changePage("home");
  assert.equal(panel.chatId(), "one");
  panel.changePage("work");
  assert.equal(panel.isOpen(), false);
  panel.open("work");
  assert.equal(panel.chatId(), null);
  panel.close();
  panel.open("home");
  assert.equal(panel.chatId(), "one");
});

test("only the last chat can resume, and choosing New Chat overrides it", () => {
  const panel = createChatPanelState();
  panel.open("home");
  panel.startChat("one", "home");
  panel.changePage("work");
  panel.open("work");
  panel.startChat("two", "work");
  panel.close();
  panel.open("home");
  assert.equal(panel.chatId(), null);
  panel.close();
  panel.open("work");
  assert.equal(panel.chatId(), "two");
  panel.newChat();
  panel.close();
  panel.open("work");
  assert.equal(panel.chatId(), null);
});

test("pinning before the first message keeps the panel open and refocusing preserves the conversation", () => {
  const panel = createChatPanelState();
  panel.open("home");
  panel.togglePin("home");
  panel.changePage("work");
  assert.equal(panel.pinned(), true);
  panel.startChat("one", "work");
  panel.changePage("home");
  panel.open("home");
  assert.equal(panel.chatId(), "one");
  assert.equal(panel.pinned(), true);
  panel.togglePin("home");
  panel.changePage("home");
  assert.equal(panel.chatId(), "one");
  panel.changePage("work");
  assert.equal(panel.isOpen(), false);
  panel.open("work");
  assert.equal(panel.chatId(), "one");
  assert.equal(panel.pinned(), false);
});

test("a slow first send cannot reopen a closed panel or replace a different page's chat", () => {
  const panel = createChatPanelState();
  panel.open("home");
  panel.close();
  panel.startChat("one", "home");
  assert.equal(panel.isOpen(), false);
  panel.open("work");
  panel.startChat("two", "home");
  assert.equal(panel.chatId(), null);
  panel.close();
  panel.open("home");
  assert.equal(panel.chatId(), "two");
});

test("reload clears the pin and keeps only the signed-in user's shortcut destination", () => {
  const panel = createChatPanelState();
  panel.reset("alice");
  panel.open("home");
  panel.startChat("one", "home");
  panel.togglePin("home");
  const reloaded = createChatPanelState();
  reloaded.reset("alice");
  assert.equal(reloaded.isOpen(), false);
  assert.equal(reloaded.pinned(), false);
  reloaded.open("home");
  assert.equal(reloaded.chatId(), "one");
  reloaded.reset("bob");
  reloaded.open("home");
  assert.equal(reloaded.chatId(), null);
});

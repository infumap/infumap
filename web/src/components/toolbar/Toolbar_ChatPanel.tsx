/*
  Copyright (C) The Infumap Authors
  This file is part of Infumap.

  This program is free software: you can redistribute it and/or modify
  it under the terms of the GNU Affero General Public License as
  published by the Free Software Foundation, either version 3 of the
  License, or (at your option) any later version.

  This program is distributed in the hope that it will be useful,
  but WITHOUT ANY WARRANTY; without even the implied warranty of
  MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
  GNU Affero General Public License for more details.

  You should have received a copy of the GNU Affero General Public License
  along with this program.  If not, see <https://www.gnu.org/licenses/>.
*/

import { Match, Show, Switch, onCleanup } from "solid-js";
import {
  chatPanelChatItem, chatPanelChatTitle, chatPanelOpen, openChatPanelChatInQueries, pinnedChatStatus, toggleChatPanel,
} from "../../items/chat-panel";
import { useStore } from "../../store/StoreProvider";
import { setChatPanelButtonWidthPx } from "./toolbarDividers";

/**
 * The toolbar's chat button: shows and hides the chat panel. With a chat pinned it names it, as the Collections button
 * names the collection being curated, so the pinned chat is always visible as a fact, even while the panel is hidden,
 * and says when it is responding, waiting for an approval, or has answered since the panel was last shown. In the
 * Queries page, where the panel is not shown, it goes to the pinned chat there.
 */
export function Toolbar_ChatPanel() {
  const store = useStore();
  const chatItem = () => chatPanelChatItem(store);
  const onQueriesPage = () => store.history.currentPageVeid()?.itemId == store.user.getUserMaybe()?.queriesPageId;
  const chatTitle = () => chatPanelChatTitle(store);
  const status = () => pinnedChatStatus(store);
  const statusText = () => {
    switch (status()) {
      case "approval": return " A tool is waiting for your approval.";
      case "running": return " Responding.";
      case "unseen": return " Answered since you last looked.";
      default: return "";
    }
  };
  const title = () => {
    if (onQueriesPage()) {
      return chatItem() == null
        ? "No chat is pinned. Pin a chat from the button beside its model to keep it with you on other pages."
        : `Go to ${chatTitle()}, the pinned chat.${statusText()}`;
    }
    if (chatItem() == null) {
      return chatPanelOpen() ? "Hide the chat panel" : "Show the chat panel: a chat that stays with you as you move between pages";
    }
    return `${chatPanelOpen() ? "Hide" : "Show"} ${chatTitle()}, the pinned chat.${statusText()}`;
  };
  const click = (ev: MouseEvent) => {
    ev.stopPropagation();
    (ev.currentTarget as HTMLElement).blur();
    if (onQueriesPage()) {
      if (chatItem() != null) { void openChatPanelChatInQueries(store); }
      return;
    }
    toggleChatPanel();
  };

  // The toolbar's divider lines are placed from the window's right edge, so they move with this button's width.
  const measure = (el: HTMLElement) => {
    const observer = new ResizeObserver(() => { if (el.isConnected) { setChatPanelButtonWidthPx(el.offsetWidth); } });
    observer.observe(el);
    onCleanup(() => observer.disconnect());
  };

  // Styled as the toolbar's other icon buttons, and as the Collections button when it names something.
  return <Show when={chatItem()} fallback={
    <button type="button" ref={measure} title={title()} aria-label={title()} aria-pressed={chatPanelOpen()}
      class={"relative ml-[3px] inline-block h-[21px] w-[21px] cursor-pointer rounded-control text-center align-top text-[14px] text-neutral-800 " +
        (chatPanelOpen() && !onQueriesPage() ? "bg-control-selected" : "hover:bg-control-hover")}
      style="line-height: 21px; top: 2px;"
      onMouseDown={ev => ev.stopPropagation()} onMouseUp={ev => ev.stopPropagation()} onClick={click}>
      <i class="bi-chat-dots" aria-hidden="true" />
    </button>
  }>
    <button type="button" ref={measure} title={title()} aria-label={title()} aria-pressed={chatPanelOpen()}
      class={"relative ml-[3px] inline-flex h-[21px] max-w-[180px] cursor-pointer items-center gap-1 rounded-control border px-1 align-top text-[13px] text-neutral-800 " +
        (chatPanelOpen() && !onQueriesPage() ? "border-control-border bg-control-selected" : "border-control-border hover:bg-control-hover")}
      style="top: 2px;"
      onMouseDown={ev => ev.stopPropagation()} onMouseUp={ev => ev.stopPropagation()} onClick={click}>
      <Switch fallback={<i class="bi-chat-dots shrink-0 text-[13px]" aria-hidden="true" />}>
        <Match when={status() == "running"}>
          <i class="bi-arrow-repeat inline-block shrink-0 animate-spin text-[13px]" aria-hidden="true" />
        </Match>
      </Switch>
      <span class="min-w-0 truncate leading-none">{chatTitle()}</span>
      <Show when={status() == "approval" || status() == "unseen"}>
        <span class={"h-[6px] w-[6px] shrink-0 rounded-full " + (status() == "approval" ? "bg-amber-500" : "bg-blue-600")}
          aria-hidden="true" />
      </Show>
    </button>
  </Show>;
}

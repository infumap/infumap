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

import { Show, onCleanup } from "solid-js";
import {
  chatPanelChatItem, chatPanelChatTitle, chatPanelOpen, openChatPanelChatInQueries, selectedQueriesChat, showChatInPanel,
  toggleChatPanel,
} from "../../items/chat-panel";
import { useStore } from "../../store/StoreProvider";
import { setChatPanelButtonWidthPx } from "./toolbarDividers";

/**
 * The toolbar's chat button: shows and hides the chat panel. With a chat in the panel it names it, as the Collections
 * button names the collection being curated, so the chat that follows the user around is always visible as a fact,
 * even while the panel is hidden. In the Queries page, where the panel is not shown, it opens the panel's chat there.
 */
export function Toolbar_ChatPanel() {
  const store = useStore();
  const chatItem = () => chatPanelChatItem(store);
  const onQueriesPage = () => store.history.currentPageVeid()?.itemId == store.user.getUserMaybe()?.queriesPageId;
  const chatTitle = () => chatPanelChatTitle(store);
  // In the Queries page, where the panel is not shown, the button puts the chat being read into the panel, or goes to
  // the panel's chat.
  const selectedChat = () => onQueriesPage() ? selectedQueriesChat(store) : null;
  const offersSelected = () => selectedChat() != null && selectedChat()!.id != chatItem()?.id;
  const title = () => {
    if (onQueriesPage()) {
      if (offersSelected()) {
        const selectedTitle = selectedChat()!.title.trim() == "" ? "this chat" : selectedChat()!.title.trim();
        return `Show ${selectedTitle} in the chat panel, which stays with you on other pages`;
      }
      return chatItem() == null ? "The chat panel is shown on other pages" : `Go to ${chatTitle()}, the chat panel's chat`;
    }
    const action = chatPanelOpen() ? "Hide the chat panel" : "Show the chat panel";
    return chatItem() == null ? `${action}: a chat that stays with you as you move between pages` : `${action} (${chatTitle()})`;
  };
  const click = (ev: MouseEvent) => {
    ev.stopPropagation();
    (ev.currentTarget as HTMLElement).blur();
    if (onQueriesPage()) {
      if (offersSelected()) {
        showChatInPanel(store, selectedChat()!);
      } else if (chatItem() != null) {
        void openChatPanelChatInQueries(store);
      }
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
      <i class="bi-chat-dots shrink-0 text-[13px]" aria-hidden="true" />
      <span class="min-w-0 truncate leading-none">{chatTitle()}</span>
    </button>
  </Show>;
}

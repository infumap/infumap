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

import { onCleanup } from "solid-js";
import { chatPanelChatItem, chatPanelOpen, openChatPanelChatInQueries, toggleChatPanel } from "../../items/chat-panel";
import { useStore } from "../../store/StoreProvider";
import { MOD } from "../../util/platform";
import { setChatPanelButtonWidthPx } from "./toolbarDividers";

/**
 * The toolbar's chat button: shows and hides the chat panel. It is only ever the icon. Hiding the panel unpins its chat,
 * so there is no hidden chat for the button to name or report on, and showing it again starts a new chat. In the
 * Queries page, where the panel is not drawn, it goes to the panel's chat there, if there is one.
 */
export function Toolbar_ChatPanel() {
  const store = useStore();
  const chatItem = () => chatPanelChatItem(store);
  const onQueriesPage = () => store.history.currentPageVeid()?.itemId == store.user.getUserMaybe()?.queriesPageId;
  const title = () => {
    if (onQueriesPage()) {
      return chatItem() == null
        ? "No chat is pinned. Pin a chat from the button beside its model to keep it with you on other pages."
        : "Go to the pinned chat";
    }
    return chatPanelOpen() ? "Hide the chat panel"
      : `Show the chat panel (${MOD}+Shift+F): a new chat that stays with you as you move between pages`;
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

  // Styled as the toolbar's other icon buttons.
  return (
    <button type="button" ref={measure} title={title()} aria-label={title()} aria-pressed={chatPanelOpen()}
      class={"relative ml-[3px] inline-block h-[21px] w-[21px] cursor-pointer rounded-control text-center align-top text-[14px] text-neutral-800 " +
        (chatPanelOpen() && !onQueriesPage() ? "bg-control-selected" : "hover:bg-control-hover")}
      style="line-height: 21px; top: 2px;"
      onMouseDown={ev => ev.stopPropagation()} onMouseUp={ev => ev.stopPropagation()} onClick={click}>
      <i class="bi-chat-dots" aria-hidden="true" />
    </button>
  );
}

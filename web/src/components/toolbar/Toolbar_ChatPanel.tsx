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
import { chatPanelOpen, toggleChatPanel } from "../../items/chat-panel";
import { useStore } from "../../store/StoreProvider";
import { MOD } from "../../util/platform";
import { setChatPanelButtonWidthPx } from "./toolbarDividers";

/**
 * The panel stays pinned while visiting Queries, but it isn't visible there. Only show the button as pressed
 * on pages where the panel can be used.
 */
export function Toolbar_ChatPanel() {
  const store = useStore();
  const onQueriesPage = () => store.history.currentPageVeid()?.itemId == store.user.getUserMaybe()?.queriesPageId;
  const panelVisible = () => !onQueriesPage() && chatPanelOpen();
  const title = () => {
    if (onQueriesPage()) { return "The chat panel is unavailable in Queries"; }
    return chatPanelOpen() ? "Hide the chat panel"
      : `Show the chat panel (${MOD}+Shift+K): a new chat that stays with you as you move between pages`;
  };
  const click = (ev: MouseEvent) => {
    ev.stopPropagation();
    (ev.currentTarget as HTMLElement).blur();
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
    <button type="button" ref={measure} title={title()} aria-label={title()} aria-pressed={panelVisible()} disabled={onQueriesPage()}
      class={"relative ml-[3px] inline-block h-[21px] w-[21px] rounded-control text-center align-top text-[14px] text-neutral-800 " +
        "enabled:cursor-pointer disabled:cursor-default disabled:opacity-40 " +
        (panelVisible() ? "bg-control-selected" : "enabled:hover:bg-control-hover")}
      style="line-height: 21px; top: 2px;"
      onMouseDown={ev => ev.stopPropagation()} onMouseUp={ev => ev.stopPropagation()} onClick={click}>
      <i class="bi-chat-dots" aria-hidden="true" />
    </button>
  );
}

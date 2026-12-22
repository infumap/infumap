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

import { Component, Show } from "solid-js";
import { NATURAL_BLOCK_SIZE_PX } from "../../constants";
import { CHAT_ICON_CLASS } from "../../items/query-item";
import { useStore } from "../../store/StoreProvider";
import { navigateBack, navigateToLocalRoot, navigateToQueries, navigateToSearch, navigateUp } from '../../layout/navigation';
import { MOD } from '../../util/platform';
import { InfuIconButton } from "../library/InfuIconButton";


export const Toolbar_Navigation: Component = () => {
  const store = useStore();

  // Reserve three dock blocks for the logo, gap and margins. Each button takes one more block.
  const hasRoomFor = (buttons: number) => store.getCurrentDockWidthPx() >= (3 + buttons) * NATURAL_BLOCK_SIZE_PX.w;

  const handleHome = () => {
    void navigateToLocalRoot(store, "push");
  };

  const handleBack = async () => { await navigateBack(store); };

  const handleUp = async () => { await navigateUp(store, "push"); };

  const handleSearchClick = () => navigateToSearch(store);
  const handleChatsClick = () => void navigateToQueries(store);

  return (
    <div class="inline-block py-[4px]" style="height: 30px; overflow-y: hidden;">
      <Show when={store.user.getUserMaybe()}>
        <Show when={hasRoomFor(4)}>
          <InfuIconButton icon="bi-house-fill" highlighted={false} clickHandler={handleHome} title={`Home (${MOD}+Shift+H)`} />
        </Show>
        <Show when={hasRoomFor(2)}>
          <InfuIconButton icon="bi-search" highlighted={false} clickHandler={handleSearchClick} title={`Search (${MOD}+Shift+F)`} />
        </Show>
        <Show when={hasRoomFor(3)}>
          <InfuIconButton icon={CHAT_ICON_CLASS} highlighted={false} clickHandler={handleChatsClick} title={`Chats (${MOD}+Shift+K)`} />
        </Show>
      </Show>
      <Show when={hasRoomFor(1)}>
        <InfuIconButton icon="bi-arrow-up-circle-fill" highlighted={false} clickHandler={handleUp} title="Up" />
      </Show>
      <Show when={hasRoomFor(5)}>
        <InfuIconButton icon="bi-arrow-left-circle-fill" highlighted={false} clickHandler={handleBack} title="Back (right-click)" />
      </Show>
    </div>
  )
}

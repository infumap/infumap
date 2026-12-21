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
import { useStore } from "../../store/StoreProvider";
import { navigateBack, navigateToLocalRoot, navigateToQueries, navigateToSearch, navigateUp } from '../../layout/navigation';
import { MOD } from '../../util/platform';
import { InfuIconButton } from "../library/InfuIconButton";


export const Toolbar_Navigation: Component = () => {
  const store = useStore();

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
        <InfuIconButton icon="bi-house-fill" highlighted={false} clickHandler={handleHome} title={`Home (${MOD}+Shift+H)`} />
        <InfuIconButton icon="bi-search" highlighted={false} clickHandler={handleSearchClick} title={`Search (${MOD}+Shift+F)`} />
        {/* Keep Up and Back visible when the dock has less than five buttons’ worth of space beside the logo. */}
        <Show when={store.getCurrentDockWidthPx() >= 7 * NATURAL_BLOCK_SIZE_PX.w}>
          <InfuIconButton icon="bi-chat-left-text" highlighted={false} clickHandler={handleChatsClick} title={`Chats (${MOD}+Shift+K)`} />
        </Show>
      </Show>
      <InfuIconButton icon="bi-arrow-up-circle-fill" highlighted={false} clickHandler={handleUp} title="Up" />
      <InfuIconButton icon="bi-arrow-left-circle-fill" highlighted={false} clickHandler={handleBack} title="Back (right-click)" />
    </div>
  )
}

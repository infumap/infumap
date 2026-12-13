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
import { useStore } from "../../../store/StoreProvider";
import { toolbarInfoDividerRightPx } from "../toolbarDividers";
import { Toolbar_Attachments } from "./Toolbar_Attachments";
import { Toolbar_InfoAndId } from "./Toolbar_InfoAndId";
import { Toolbar_ItemOrdering } from "./Toolbar_ItemOrdering";
import { Toolbar_MoreActions } from "./Toolbar_MoreActions";

export const Toolbar_ItemActions: Component<{ moreActions?: boolean }> = (props) => {
  const store = useStore();

  // Keep optional controls to the left so the menu stays aligned when the focused item changes.
  return (
    <div class="inline-block whitespace-nowrap">
      <Toolbar_ItemOrdering />
      <Toolbar_Attachments />
      <Show when={props.moreActions}>
        <Toolbar_MoreActions />
      </Show>
      <div class="fixed border-r border-chrome-line" style={`height: 25px; right: ${toolbarInfoDividerRightPx(store)}px; top: 7px;`} />
      <Toolbar_InfoAndId infoClass="inline-block pl-[16px]" />
    </div>
  );
};

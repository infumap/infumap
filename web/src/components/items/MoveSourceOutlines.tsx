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

import { Component, For, Show } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { MoveSourceOutline } from "../../layout/visual-element";
import { MOVE_SOURCE_BORDER_COLOR, MOVE_SOURCE_FILL_COLOR } from "../../style";


/**
 * Outlines where the items being dragged from a container were (see VisualElement.moveSourceOutlines), in the colours
 * calendar pages mark the day an item is dragged from. offsetYPx shifts them, e.g. by a table's scroll position.
 */
export const MoveSourceOutlines: Component<{ outlines: Array<MoveSourceOutline>, offsetYPx?: number }> = (props) => {
  const store = useStore();
  return (
    <Show when={store.anItemIsMoving.get() && props.outlines.length > 0}>
      <For each={props.outlines}>{outline =>
        <div class="absolute pointer-events-none"
          style={`left: ${outline.boundsPx.x}px; top: ${outline.boundsPx.y + (props.offsetYPx ?? 0)}px; ` +
            `width: ${outline.boundsPx.w}px; height: ${outline.boundsPx.h}px; ` +
            `background-color: ${MOVE_SOURCE_FILL_COLOR}; border: 1px solid ${MOVE_SOURCE_BORDER_COLOR};`} />
      }</For>
    </Show>
  );
};

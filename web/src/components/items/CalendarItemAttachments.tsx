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
import { Z_INDEX_LOCAL_OVERLAY } from "../../constants";
import { useStore } from "../../store/StoreProvider";
import { VesCache } from "../../layout/ves-cache";
import { VeFns, VisualElement } from "../../layout/visual-element";
import { VisualElement_Desktop } from "../VisualElement";
import { AttachmentsOverflowMarker } from "./HiddenAttachmentsMarker";


/**
 * The attachments of an item in a calendar page, drawn along the right of its line (see
 * arrangeCalendarItemAttachments), and the insertion bar while an item is dragged over the strip they occupy. The line
 * item components don't draw attachments, so this is rendered by the page, after the item. Attachment bounds are
 * relative to the item, as for a spatial item.
 */
export const CalendarItemAttachments: Component<{ itemVe: VisualElement }> = props => {
  const vePath = () => VeFns.veToPath(props.itemVe);
  const boundsPx = () => props.itemVe.boundsPx;
  return (
    <div class="absolute pointer-events-none"
      style={`left: ${boundsPx().x}px; top: ${boundsPx().y}px; width: 0px; height: 0px;`}>
      <For each={VesCache.render.getAttachments(vePath())()}>{attachment =>
        <VisualElement_Desktop visualElement={attachment.get()} />
      }</For>
      <AttachmentsOverflowMarker visualElement={props.itemVe} />
      <LineAttachmentInsertBar itemVe={props.itemVe} />
    </div>
  );
}

export const LineAttachmentInsertBar: Component<{ itemVe: VisualElement, inTable?: boolean }> = props => {
  const store = useStore();
  const path = () => VeFns.veToPath(props.itemVe);
  const index = () => store.perVe.getMoveOverAttachmentIndex(path());
  const bounds = () => props.itemVe.boundsPx;
  const block = () => props.itemVe.attachmentBlockSizePx ?? bounds().h;
  const left = () => (props.inTable ? bounds().x : 0) + (props.itemVe.attachmentAnchorRightPx ?? bounds().w)
    - index() * block() + (index() == 0 ? -4 : -2);
  return (
    <Show when={store.perVe.getMovingItemIsOverAttach(path()) && index() >= 0}>
      <div class="absolute pointer-events-none bg-black"
        style={`left: ${left()}px; top: ${props.inTable ? bounds().y : 0}px; width: 4px; height: ${block()}px; z-index: ${props.inTable ? Z_INDEX_LOCAL_OVERLAY : "auto"};`} />
    </Show>
  );
}

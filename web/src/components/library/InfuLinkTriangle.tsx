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

import { LINK_TRIANGLE_SIZE_PX } from "../../constants";
import { ItemType } from "../../items/base/item";
import { VisualElement } from "../../layout/visual-element";
import { LINK_TRIANGLE_COLOR, WORK_TRIANGLE_COLOR } from "../../style";


/**
 * The corner triangle of an item drawn through another: red for a link, blue for a work item drawn as its answer. A
 * popup's own link is synthetic, so the item it was opened through (actualLinkItemMaybe) decides.
 */
export const InfuLinkTriangle = (props: { visualElement: VisualElement }) => {
  const color = () => {
    const ve = props.visualElement;
    const standIn = ve.actualLinkItemMaybe ?? ve.linkItemMaybe;
    return standIn?.itemType == ItemType.Work ? WORK_TRIANGLE_COLOR : LINK_TRIANGLE_COLOR;
  };
  return (
    <div class="absolute"
         style={"width: 0px; height: 0px; top: 0px; left: 0px; " +
                `border-bottom-width: ${LINK_TRIANGLE_SIZE_PX}px; border-bottom-style: solid; border-bottom-color: transparent; ` +
                `border-left-width: ${LINK_TRIANGLE_SIZE_PX}px; border-left-style: solid; border-left-color: ${color()};`} />
  );
};

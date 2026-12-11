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

import { Show } from "solid-js";
import { LINK_TRIANGLE_SIZE_PX } from "../../constants";
import { ItemType } from "../../items/base/item";
import { asWorkItem, workAnswerState, workItemIsPending, workItemStatusLabel } from "../../items/work-item";
import { VisualElement } from "../../layout/visual-element";
import { LINK_TRIANGLE_COLOR, WORK_TRIANGLE_COLOR, WORK_TRIANGLE_FAILED_COLOR, WORK_TRIANGLE_STALE_COLOR } from "../../style";


/**
 * The corner triangle of an item drawn through another: red for a link; for a work item drawn as its answer, the
 * answer's state (blue current, amber stale, red when the last run failed), with an hourglass or a spinner beside it
 * while a run is queued or running. A popup's own link is synthetic, so the item it was opened through
 * (actualLinkItemMaybe) decides.
 */
export const InfuLinkTriangle = (props: { visualElement: VisualElement }) => {
  const work = () => {
    const ve = props.visualElement;
    const standIn = ve.actualLinkItemMaybe ?? ve.linkItemMaybe;
    return standIn?.itemType == ItemType.Work ? asWorkItem(standIn) : null;
  };
  const color = () => {
    const w = work();
    if (w == null) { return LINK_TRIANGLE_COLOR; }
    switch (workAnswerState(w)) {
      case "failed": return WORK_TRIANGLE_FAILED_COLOR;
      case "stale": return WORK_TRIANGLE_STALE_COLOR;
      default: return WORK_TRIANGLE_COLOR;
    }
  };
  const pendingIconClass = () => {
    const w = work();
    if (w == null || !workItemIsPending(w)) { return null; }
    return w.workRun?.status == "running" ? "fa fa-circle-notch fa-spin" : "fa fa-hourglass-half";
  };
  return (
    <>
      <div class="absolute"
           title={work() != null ? workItemStatusLabel(work()!) : undefined}
           style={"width: 0px; height: 0px; top: 0px; left: 0px; " +
                  `border-bottom-width: ${LINK_TRIANGLE_SIZE_PX}px; border-bottom-style: solid; border-bottom-color: transparent; ` +
                  `border-left-width: ${LINK_TRIANGLE_SIZE_PX}px; border-left-style: solid; border-left-color: ${color()};`} />
      {/* Beside the triangle, not in it: at 10px there's no room inside for an icon that reads. */}
      <Show when={pendingIconClass()}>
        <div class="absolute pointer-events-none text-neutral-500"
             style={`left: ${LINK_TRIANGLE_SIZE_PX + 1}px; top: 0px; font-size: ${LINK_TRIANGLE_SIZE_PX - 1}px; ` +
                    `line-height: ${LINK_TRIANGLE_SIZE_PX}px;`}>
          <i class={pendingIconClass()!} />
        </div>
      </Show>
    </>
  );
};

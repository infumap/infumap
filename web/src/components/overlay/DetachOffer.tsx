/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, onCleanup, onMount } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { Z_INDEX_GLOBAL_APP_OVERLAY } from "../../constants";
import { CursorEventState } from "../../input/state";
import { DetachOfferGesture } from "../../store/StoreProvider_Overlay";
import {
  DIALOG_PRIMARY_BUTTON_CLASS, FLOATING_DIALOG_SURFACE_CLASS, DialogHeader, dialogButtonClass,
} from "../library/dialogStyle";

const WIDTH_PX = 300;
const GAP_PX = 6;
const MARGIN_PX = 8;
const APPROX_HEIGHT_PX = 120;

const TO_DO: Record<DetachOfferGesture, string> = {
  edit: "edit it",
  drop: "put the item in it",
  column: "change its columns",
};

/**
 * Offers Detach for a gesture that would change a work item's answer (input/answer_detach.ts), next to the answer.
 * Modal, as the gesture waits on it (a drop is held where it was let go): a press anywhere else, a right click or
 * Escape declines, Enter accepts.
 */
export const DetachOffer: Component = () => {
  const store = useStore();
  const info = () => store.overlay.detachOfferInfo.get()!;

  // Below the answer, or above it if there's more room there; drawn over the whole window, so offset by the toolbar.
  const positionPx = () => {
    const answer = info().answerBoundsPx;
    const desktop = store.desktopBoundsPx();
    const topPx = store.topToolbarHeightPx();
    const x = Math.max(MARGIN_PX, Math.min(answer.x, desktop.w - WIDTH_PX - MARGIN_PX));
    const roomBelowPx = desktop.h - (answer.y + answer.h);
    const above = roomBelowPx < APPROX_HEIGHT_PX && answer.y > roomBelowPx;
    const y = topPx + (above ? Math.max(MARGIN_PX, answer.y - GAP_PX) : answer.y + answer.h + GAP_PX);
    return { x, y, above };
  };

  const keyListener = (ev: KeyboardEvent) => {
    if (ev.key == "Enter") { info().accept(); }
    else if (ev.key == "Escape") { info().cancel(); }
    else { return; }
    ev.preventDefault();
    ev.stopPropagation();
  };
  onMount(() => window.addEventListener("keydown", keyListener, true));
  onCleanup(() => window.removeEventListener("keydown", keyListener, true));

  const backdropMouseDown = (ev: MouseEvent) => {
    ev.stopPropagation();
    CursorEventState.setFromMouseEvent(ev);
    info().cancel();
  };

  return (
    <div class="absolute left-0 top-0 right-0 bottom-0"
         style={`z-index: ${Z_INDEX_GLOBAL_APP_OVERLAY};`}
         onmousedown={backdropMouseDown}
         onmousemove={ev => { CursorEventState.setFromMouseEvent(ev); ev.stopPropagation(); }}
         onmouseup={ev => ev.stopPropagation()}
         oncontextmenu={ev => ev.preventDefault()}>
      <div class={`absolute flex flex-col overflow-hidden ${FLOATING_DIALOG_SURFACE_CLASS}`}
           style={`left: ${positionPx().x}px; top: ${positionPx().y}px; width: ${WIDTH_PX}px; ` +
                  `${positionPx().above ? "transform: translateY(-100%);" : ""}`}
           onmousedown={ev => ev.stopPropagation()}>
        <DialogHeader title="This is a work item's answer"
          description={`To ${TO_DO[info().gesture]}, replace the work item with its answer. ` +
            "You can no longer rerun this work item. Any shared recipe stays unchanged."} />
        <div class="flex items-center justify-end gap-2 px-3 py-2">
          <button type="button" class={dialogButtonClass()} onClick={() => info().cancel()}>Cancel</button>
          <button type="button" class={DIALOG_PRIMARY_BUTTON_CLASS} onClick={() => info().accept()}>Replace with answer</button>
        </div>
      </div>
    </div>
  );
};

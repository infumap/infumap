/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component, createSignal, onCleanup, onMount, Show } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { Z_INDEX_GLOBAL_APP_OVERLAY } from "../../constants";
import { CursorEventState } from "../../input/state";
import {
  DIALOG_PRIMARY_BUTTON_CLASS, FLOATING_DIALOG_SURFACE_CLASS, DialogHeader, dialogButtonClass,
} from "../library/dialogStyle";

const WIDTH_PX = 460;
const GAP_PX = 12;
const MARGIN_PX = 8;
const APPROX_HEIGHT_PX = 170;

/**
 * Offers what to do about the work items using recipes dropped into the trash, next to where the drop was let go.
 * Modal, as the drop is held while it's shown: a press anywhere else, a right click or Escape declines (the recipes go
 * back), Enter detaches the recipe, which keeps every work item as it is.
 */
export const RecipeTrashOffer: Component = () => {
  const store = useStore();
  const info = () => store.overlay.recipeTrashOfferInfo.get()!;
  // Keep the drop modal, but avoid flashing a dialog on a fast check with no users.
  const [showProgress, setShowProgress] = createSignal(false);
  const timer = window.setTimeout(() => setShowProgress(true), 250);
  onCleanup(() => window.clearTimeout(timer));

  const positionPx = () => {
    const at = info().atClientPx;
    const width = Math.min(WIDTH_PX, window.innerWidth - 2 * MARGIN_PX);
    const x = Math.max(MARGIN_PX, Math.min(at.x - width / 2, window.innerWidth - width - MARGIN_PX));
    const below = at.y + GAP_PX + APPROX_HEIGHT_PX < window.innerHeight - MARGIN_PX;
    const y = below ? at.y + GAP_PX : Math.max(MARGIN_PX, at.y - GAP_PX);
    return { x, y, width, above: !below };
  };

  const one = () => info().recipeIds.length == 1;
  const count = () => info().instanceCount;
  const title = () => count() == null ? "Checking recipe usage…" : one() ? "This recipe is in use" : "These recipes are in use";
  const description = () => {
    if (count() == null) { return undefined; }
    const users = `${count()} work item${count() == 1 ? " uses" : "s use"} ${one() ? "it" : "them"}`;
    return `${users}. Trashing without changes can break future runs. ` +
      "“Make independent” copies the settings so work can run again. " +
      "“Replace with answers” keeps the results and makes any remaining work independent.";
  };

  const keyListener = (ev: KeyboardEvent) => {
    if (ev.key == "Enter") { info().choose?.("detach-recipe"); }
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
      <Show when={count() != null || showProgress()}>
        <div class={`absolute flex flex-col overflow-hidden ${FLOATING_DIALOG_SURFACE_CLASS}`}
             style={`left: ${positionPx().x}px; top: ${positionPx().y}px; width: ${positionPx().width}px; ` +
                    `${positionPx().above ? "transform: translateY(-100%);" : ""}`}
             onmousedown={ev => ev.stopPropagation()}>
          <DialogHeader title={title()} description={description()} />
          <div class="flex flex-wrap items-center justify-end gap-2 px-3 py-2">
            <button type="button" class={dialogButtonClass()} onClick={() => info().cancel()}>Cancel</button>
            <Show when={info().choose} keyed>{choose =>
              <>
                <button type="button" class={dialogButtonClass()} onClick={() => choose("trash")}>Trash anyway</button>
                <button type="button" class={dialogButtonClass()} onClick={() => choose("detach-all")}>Replace with answers</button>
                <button type="button" class={DIALOG_PRIMARY_BUTTON_CLASS} onClick={() => choose("detach-recipe")}>Make independent</button>
              </>
            }</Show>
          </div>
        </div>
      </Show>
    </div>
  );
};

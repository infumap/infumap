/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { onCleanup, onMount, ParentComponent } from "solid-js";
import { MOUSE_LEFT, MOUSE_RIGHT } from "../../input/mouse_down";
import { useStore } from "../../store/StoreProvider";
import { DIALOG_SURFACE_CLASS } from "../library/dialogStyle";
import { toolbarPopupTopPx } from "../toolbar/toolbarPopupStyle";

const POPUP_WIDTH_PX = 550;

function insideAttachmentsPopup(dialog: HTMLDialogElement, ev: MouseEvent): boolean {
  const bounds = dialog.getBoundingClientRect();
  return ev.clientX >= bounds.left && ev.clientX <= bounds.right && ev.clientY >= bounds.top && ev.clientY <= bounds.bottom;
}

/** Keep the same position and dismissal controls while the attachment editor loads. */
export const AttachmentsPopupFrame: ParentComponent<{
  onClose?: () => void,
  onOpen?: () => void,
  onRightClick?: () => void,
  onEscape?: () => void,
}> = props => {
  const store = useStore();
  const anchorX = store.overlay.attachmentsPopup.get()!.anchorXPx;
  const top = () => toolbarPopupTopPx(store);
  let dialog!: HTMLDialogElement;

  function close() {
    if (props.onClose) { props.onClose(); } else { store.overlay.attachmentsPopup.set(null); }
  }

  onMount(() => {
    // The transparent backdrop keeps outside presses off the canvas.
    dialog.showModal();
    props.onOpen?.();
  });
  onCleanup(() => dialog.close());

  return (
    <dialog ref={dialog} aria-label="Attachments" class={`fixed m-0 p-0 backdrop:bg-transparent ${DIALOG_SURFACE_CLASS}`}
      style={`top:${top()}px; left:clamp(5px, ${anchorX}px, 100vw - ${POPUP_WIDTH_PX + 5}px);
        width:${POPUP_WIDTH_PX}px; max-width:calc(100vw - 10px); max-height:calc(100dvh - ${top() + 5}px); overflow:visible`}
      on:mousedown={ev => {
        ev.stopPropagation();
        if (ev.button == MOUSE_RIGHT) {
          ev.preventDefault();
          if (props.onRightClick) { props.onRightClick(); } else { close(); }
        } else if (ev.button == MOUSE_LEFT && !insideAttachmentsPopup(dialog, ev)) {
          // The border and the backdrop both target the dialog itself.
          ev.preventDefault();
          close();
        }
      }}
      // Mousedown already handled the right-click, and blur may have finished the edit.
      on:contextmenu={ev => ev.preventDefault()}
      on:mouseup={ev => ev.stopPropagation()} on:mousemove={ev => ev.stopPropagation()}
      on:dblclick={ev => ev.stopPropagation()} on:touchstart={ev => ev.stopPropagation()}
      on:paste={ev => ev.stopPropagation()}
      on:keydown={ev => {
        ev.stopPropagation();
        if (ev.key != "Escape" || ev.isComposing) { return; }
        ev.preventDefault();
        if (props.onEscape) { props.onEscape(); } else { close(); }
      }}
      on:cancel={ev => { ev.preventDefault(); close(); }}>
      {props.children}
    </dialog>
  );
};

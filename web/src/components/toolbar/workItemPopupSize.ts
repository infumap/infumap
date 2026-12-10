/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

// Apart from the dialog, which is loaded on demand, so the toolbar can place and open it without loading it.

import { StoreContextModel } from "../../store/StoreProvider";
import { ToolbarPopupType } from "../../store/StoreProvider_Overlay";
import { toolbarPopupTopPx } from "./toolbarPopupStyle";

export const WORK_ITEM_POPUP_WIDTH_PX = 460;
/** Before the content is measured. */
export const WORK_ITEM_POPUP_HEIGHT_PX = 480;

/** The work item toolbar's Edit button, which the dialog is placed under. */
export const WORK_ITEM_EDIT_BUTTON_ID = "toolbarWorkItemEdit";

/** Opens the focused work item's dialog, under its Edit button. Does nothing if the button isn't shown. */
export function openWorkItemEditor(store: StoreContextModel): void {
  const button = document.getElementById(WORK_ITEM_EDIT_BUTTON_ID);
  if (button == null) { return; }
  store.overlay.toolbarPopupInfoMaybe.set(
    { topLeftPx: { x: button.getBoundingClientRect().x, y: toolbarPopupTopPx(store) }, type: ToolbarPopupType.WorkItem });
}

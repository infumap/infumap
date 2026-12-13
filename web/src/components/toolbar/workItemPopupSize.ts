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

/** A click on the item's marker supplies its own anchor, so it also works with the toolbar hidden. */
export function openWorkItemEditor(store: StoreContextModel, markerXPx?: number): void {
  const x = markerXPx ?? document.getElementById(WORK_ITEM_EDIT_BUTTON_ID)?.getBoundingClientRect().x;
  if (x == null) { return; }
  store.overlay.toolbarPopupInfoMaybe.set(
    { topLeftPx: { x, y: toolbarPopupTopPx(store) }, type: ToolbarPopupType.WorkItem });
}

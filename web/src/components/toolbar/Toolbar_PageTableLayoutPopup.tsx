/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { asPageItem } from "../../items/page-item";
import { getToolbarFocusItem } from "./toolbarFocus";
import {
  ToolbarDialogPageShapeSection, closeToolbarDialog, toolbarDialogContentRef,
} from "./toolbarDialog";
import { DialogHeader } from "../library/dialogStyle";
import { TableColumnStepper } from "./Toolbar_TableColumnsPopup";


/**
 * Sets the columns of a table page, and, separately, the page's shape where it is shown inside something else. Column
 * widths and names are set on the table itself, by dragging and editing its headings.
 */
export const Toolbar_PageTableLayoutPopup: Component = () => {
  const store = useStore();

  const pageItem = () => asPageItem(getToolbarFocusItem(store));
  const close = () => closeToolbarDialog(store);

  return (
    <div ref={el => toolbarDialogContentRef(el)} class="flex flex-col" onKeyDown={ev => { if (ev.key == "Escape") { ev.stopPropagation(); close(); } }}>
      <DialogHeader title="Table layout"
        description="Each row shows the item and its unnamed attachments, followed by the fields you choose." />

      <div class="px-3 py-3">
        <TableColumnStepper item={pageItem} />
      </div>

      <ToolbarDialogPageShapeSection page={pageItem} />
    </div>
  );
}

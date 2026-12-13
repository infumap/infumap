/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Component } from "solid-js";
import { useStore } from "../../store/StoreProvider";
import { asPageItem } from "../../items/page-item";
import { getToolbarFocusItem } from "./toolbarFocus";
import {
  ToolbarDialogPageShapeSection, closeToolbarDialog, toolbarDialogContentRef,
} from "./toolbarDialog";
import { DialogHeader } from "../library/dialogStyle";
import { TableColumnManager } from "./Toolbar_TableColumnsPopup";


export const Toolbar_PageTableLayoutPopup: Component = () => {
  const store = useStore();

  const pageItem = () => asPageItem(getToolbarFocusItem(store));
  const close = () => closeToolbarDialog(store);

  return (
    <div ref={el => toolbarDialogContentRef(el)} class="shrink-0 overflow-y-auto" style={{ "max-height": `${store.desktopBoundsPx().h - 16}px` }}
      onKeyDown={ev => { if (ev.key == "Escape") { ev.stopPropagation(); close(); } }}>
      <DialogHeader title="Table layout"
        description="Each row shows the item and its unnamed attachments, followed by the fields you choose." />

      <TableColumnManager item={pageItem} />

      <ToolbarDialogPageShapeSection page={pageItem} />
    </div>
  );
}

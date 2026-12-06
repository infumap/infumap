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

import { Component, Show } from "solid-js";
import { ClickState } from "../../../input/state";
import { collectionTogglePageMaybe } from "../../../items/collection";
import { itemHasMarkdownExport } from "../../../items/markdown-export";
import { itemHasPageExport } from "../../../items/page-export";
import { pageCompositeConversionEligibility } from "../../../items/page-composite-conversion";
import { pageTableConversionEligibility } from "../../../items/page-table-conversion";
import { useStore } from "../../../store/StoreProvider";
import { ToolbarPopupType } from "../../../store/StoreProvider_Overlay";
import { getToolbarFocusItem, getToolbarFocusPathMaybe, toolbarFocusIsCurrentPage } from "../toolbarFocus";
import { toolbarPopupTopPx } from "../toolbarPopupStyle";

export const Toolbar_MoreActions: Component = () => {
  const store = useStore();
  let button: HTMLButtonElement | undefined;

  const canConvert = () => {
    store.touchToolbarDependency();
    // The focused page can change before its visual element reaches the current scene.
    // topTitledPages updates after scene promotion, when eligibility can be checked again.
    store.topTitledPages.get();
    const focusPath = getToolbarFocusPathMaybe(store);
    return pageTableConversionEligibility(store, focusPath).allowed ||
      pageCompositeConversionEligibility(store, focusPath).allowed;
  };

  const canToggleCollection = () => {
    store.touchToolbarDependency();
    return collectionTogglePageMaybe(store, getToolbarFocusPathMaybe(store)) != null;
  };

  const handleClick = () => {
    if (store.overlay.toolbarPopupInfoMaybe.get()?.type == ToolbarPopupType.MoreActions) {
      store.overlay.toolbarPopupInfoMaybe.set(null);
      return;
    }
    const bounds = button!.getBoundingClientRect();
    store.overlay.toolbarPopupInfoMaybe.set({
      type: ToolbarPopupType.MoreActions,
      topLeftPx: { x: bounds.x, y: toolbarPopupTopPx(store) },
    });
  };

  const handleMouseDown = () => {
    ClickState.setButtonClickBoundsPx(button!.getBoundingClientRect());
  };

  return (
    <Show when={canConvert() || canToggleCollection() || itemHasMarkdownExport(store, getToolbarFocusItem(store)) ||
      itemHasPageExport(store, getToolbarFocusItem(store)) || toolbarFocusIsCurrentPage(store)}>
      <button ref={button} type="button" title="More actions" aria-label="More actions"
        aria-expanded={store.overlay.toolbarPopupInfoMaybe.get()?.type == ToolbarPopupType.MoreActions}
        class={`inline-block ml-[3px] font-bold rounded-control w-[21px] h-[21px] text-center cursor-pointer text-[14px] relative text-neutral-800 ` +
          (store.overlay.toolbarPopupInfoMaybe.get()?.type == ToolbarPopupType.MoreActions
            ? "bg-control-selected" : "hover:bg-control-hover")}
        onMouseDown={handleMouseDown}
        onClick={handleClick}>
        <i class="bi-three-dots" aria-hidden="true" />
      </button>
    </Show>
  );
};

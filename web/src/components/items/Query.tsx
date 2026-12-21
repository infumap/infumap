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

import { Show, type Component } from "solid-js";
import { FONT_SIZE_PX, LINE_HEIGHT_PX, NOTE_PADDING_PX } from "../../constants";
import { itemCanResize } from "../../items/base/capabilities-item";
import { QueryFns, asQueryItem, queryIconClass } from "../../items/query-item";
import { showsQueryWorkspace } from "../../layout/arrange/item";
import { desktopPopupIconTextIndentPx, getTextStyleForNote } from "../../layout/text";
import { VeFns, VisualElementFlags } from "../../layout/visual-element";
import { useStore } from "../../store/StoreProvider";
import { FIND_HIGHLIGHT_COLOR } from "../../style";
import { SEARCH_WORKSPACE_UID } from "../../util/uid";
import type { VisualElementProps } from "../VisualElement";
import { InfuResizeTriangle } from "../library/InfuResizeTriangle";
import { ChatWorkspace } from "./ChatWorkspace";
import { SearchWorkspace } from "./SearchWorkspace";
import { POPUP_CORNER_RADIUS_PX, PopupBorder, PopupShadow, PopupTitleBar } from "./PopupFrame";
import { autoMovedIntoViewWarningStyle, desktopStackRootStyle, highlightStyle } from "./helper";

export const Query_Desktop: Component<VisualElementProps> = (props: VisualElementProps) => {
  // The list reuses its detail view when changing rows. Remount the composer for each chat.
  // Its stream continues independently of the view.
  return (
    <Show keyed when={props.visualElement.displayItem.id}>
      <QueryView {...props} />
    </Show>
  );
};

const QueryView: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();
  const isPopup = () => !!(props.visualElement.flags & VisualElementFlags.Popup);
  const isWorkspace = () => showsQueryWorkspace(props.visualElement);
  const queryItem = () => asQueryItem(props.visualElement.displayItem);
  const boundsPx = () => props.visualElement.boundsPx;
  const vePath = () => VeFns.veToPath(props.visualElement);

  if (isWorkspace()) {
    // The client-only search and persisted chats share item geometry, but have independent lifetimes.
    const Workspace = queryItem().id == SEARCH_WORKSPACE_UID ? SearchWorkspace : ChatWorkspace;
    const workspace = (
      <div data-query-workspace class="bg-white" classList={{ "overflow-hidden": isPopup() }}
        style={(isPopup() ? `border-radius: ${POPUP_CORNER_RADIUS_PX}px; ` : "") +
          `position: ${props.visualElement.flags & VisualElementFlags.Fixed ? "fixed" : "absolute"}; ` +
          `left: ${boundsPx().x}px; top: ${boundsPx().y + (props.visualElement.flags & VisualElementFlags.Fixed ? store.topToolbarHeightPx() : 0)}px; ` +
          `width: ${boundsPx().w}px; height: ${boundsPx().h}px; ${desktopStackRootStyle(props.visualElement)}`}>
        <Show when={props.visualElement.flags & VisualElementFlags.FindHighlighted}>
          <div class="absolute pointer-events-none"
            style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
              `background-color: ${FIND_HIGHLIGHT_COLOR};`} />
        </Show>
        <Workspace {...props} />
        <Show when={store.perVe.getAutoMovedIntoView(vePath())}>
          <div class="absolute pointer-events-none rounded-item"
            style={autoMovedIntoViewWarningStyle(boundsPx().w, boundsPx().h)} />
        </Show>
      </div>
    );
    if (!isPopup()) { return workspace; }
    return (
      <>
        <PopupShadow visualElement={props.visualElement} />
        {workspace}
        <PopupTitleBar visualElement={props.visualElement} colorIndex={0}>
          <span class="block truncate">{QueryFns.displayTitle(queryItem())}</span>
        </PopupTitleBar>
        <PopupBorder visualElement={props.visualElement} colorIndex={0} />
      </>
    );
  }

  const canResize = () => itemCanResize(queryItem());
  const desktopTextStyle = () => getTextStyleForNote(0);
  const desktopSizeBl = () => QueryFns.calcSpatialDimensionsBl(queryItem());
  const desktopNaturalWidthPx = () => Math.max(desktopSizeBl().w * LINE_HEIGHT_PX - NOTE_PADDING_PX * 2, 0);
  const desktopNaturalHeightPx = () => Math.max(desktopSizeBl().h * LINE_HEIGHT_PX, 1);
  const desktopBlockSizePx = () => ({
    w: boundsPx().w / Math.max(desktopSizeBl().w, 1),
    h: boundsPx().h / Math.max(desktopSizeBl().h, 1),
  });
  const desktopTextBlockScale = () =>
    desktopNaturalWidthPx() <= 0 ? 1 : Math.max((boundsPx().w - NOTE_PADDING_PX * 2) / desktopNaturalWidthPx(), 0);
  const desktopLineHeightScale = () => {
    const textScale = desktopTextBlockScale();
    if (textScale <= 0) {
      return 1;
    }
    const heightScale = (boundsPx().h - NOTE_PADDING_PX * 2 + (LINE_HEIGHT_PX - FONT_SIZE_PX)) / desktopNaturalHeightPx();
    return heightScale / textScale;
  };
  const desktopIconScale = () => Math.max((desktopBlockSizePx().h / LINE_HEIGHT_PX) * 0.94, 0.01);
  const desktopIconTopPx = () => -Math.max(desktopBlockSizePx().h * 0.03, 0.5);
  const desktopTextIndentPx = () => desktopPopupIconTextIndentPx(desktopSizeBl().w);

  return (
    <div class="absolute rounded-item border border-item-border bg-white text-black overflow-hidden"
      style={`left: ${boundsPx().x}px; top: ${boundsPx().y}px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
        `pointer-events: none; ${desktopStackRootStyle(props.visualElement)}`}>
      <Show when={(props.visualElement.flags & VisualElementFlags.FindHighlighted) || (props.visualElement.flags & VisualElementFlags.SelectionHighlighted)}>
        <div class="absolute pointer-events-none"
          style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
            `${highlightStyle(props.visualElement.flags)}`} />
      </Show>
      <Show when={store.perVe.getMouseIsOverOpenPopup(vePath())}>
        <div class="absolute top-0 left-0 rounded-item border border-item-line bg-[#0044ff0a] pointer-events-none"
          style={`width: ${desktopBlockSizePx().w}px; height: ${desktopBlockSizePx().h}px;`} />
      </Show>
      <div class="absolute text-center pointer-events-none"
        style={`left: 0px; top: ${desktopIconTopPx()}px; ` +
          `width: ${desktopBlockSizePx().w / desktopIconScale()}px; height: ${desktopBlockSizePx().h / desktopIconScale()}px; ` +
          `transform: scale(${desktopIconScale()}); transform-origin: top left;`}>
        <i class={queryIconClass(queryItem())} />
      </div>
      <span
        class={`absolute block pointer-events-none ${desktopTextStyle().alignClass}`}
        style={`left: ${NOTE_PADDING_PX * desktopTextBlockScale()}px; top: ${(NOTE_PADDING_PX - LINE_HEIGHT_PX / 4) * desktopTextBlockScale()}px; ` +
          `width: ${desktopNaturalWidthPx()}px; ` +
          `line-height: ${LINE_HEIGHT_PX * desktopLineHeightScale() * desktopTextStyle().lineHeightMultiplier}px; ` +
          `transform: scale(${desktopTextBlockScale()}); transform-origin: top left; ` +
          `font-size: ${desktopTextStyle().fontSize}px; ` +
          `overflow-wrap: break-word; white-space: pre-wrap; text-indent: ${desktopTextIndentPx()}px; ` +
          `${desktopTextStyle().isBold ? "font-weight: bold; " : ""}` +
          `outline: 0px solid transparent; ` +
          `display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 1; overflow: hidden; text-overflow: ellipsis;`}>
        {QueryFns.displayTitle(queryItem())}
      </span>
      <Show when={canResize()}>
        <InfuResizeTriangle />
      </Show>
      <Show when={store.perVe.getAutoMovedIntoView(vePath())}>
        <div class="absolute pointer-events-none rounded-item"
          style={autoMovedIntoViewWarningStyle(boundsPx().w, boundsPx().h)} />
      </Show>
    </div>
  );
}

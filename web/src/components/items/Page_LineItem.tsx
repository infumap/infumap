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

import { edit_inputListener } from "../../input/edit";
import { Component, Match, Show, Switch } from "solid-js";
import { VisualElementProps } from "../VisualElement";
import { useStore } from "../../store/StoreProvider";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { asPageItem } from "../../items/page-item";
import { VeFns, VisualElementFlags } from "../../layout/visual-element";
import { createHighlightBoundsPxFn, createLineHighlightBoundsPxFn, handleLineItemTitleKeyDown, expandableTitleWidthCssPx, lineItemControlsRightPx, pageIsFocusedOpenPopupSource, shouldShowFocusRingForVisualElement } from "./helper";
import { LINE_HEIGHT_PX, PADDING_PROP, Z_INDEX_LOCAL_OVERLAY, Z_INDEX_LOCAL_HIGHLIGHT } from "../../constants";
import { FIND_HIGHLIGHT_COLOR } from "../../style";
import { ItemFns } from "../../items/base/item-polymorphism";
import { hexToRGBA } from "../../util/color";
import { Colors, SELECTED_DARK, SELECTED_LIGHT, FOCUS_RING_BOX_SHADOW } from "../../style";
import { cloneBoundingBox } from "../../util/geometry";
import { linkHasTriangle } from "../../layout/link-triangle";
import { InfuLinkTriangle } from "../library/InfuLinkTriangle";
import { COLLECTION_ICON_CLASS } from "../library/CollectionGlyph";
import { isCollectionPage } from "../../items/collection";
import { MOUSE_LEFT } from "../../input/mouse_down";
import { ClickState } from "../../input/state";
import { appendNewlineIfEmpty } from "../../util/string";
import { itemCanExpandInLineItem } from "../../items/base/flags-item";


// REMINDER: it is not valid to access VesCache in the item components (will result in heisenbugs)

export const Page_LineItem: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();

  const pageItem = () => asPageItem(props.visualElement.displayItem);
  const canEdit = () => itemCanEdit(pageItem());
  const vePath = () => VeFns.veToPath(props.visualElement);
  const boundsPx = () => props.visualElement.boundsPx;
  const highlightBoundsPx = createHighlightBoundsPxFn(() => props.visualElement);
  const lineHighlightBoundsPx = createLineHighlightBoundsPxFn(() => props.visualElement);
  const scale = () => boundsPx().h / LINE_HEIGHT_PX;
  const smallScale = () => scale() * 0.7;
  const oneBlockWidthPx = () => props.visualElement.blockSizePx?.w ?? 0;
  const dimensionsBl = () => ItemFns.calcSpatialDimensionsBl(pageItem());
  const aspect = () => dimensionsBl().w / dimensionsBl().h;
  const thumbBoundsPx = () => {
    if (aspect() >= 1.0) {
      const w = oneBlockWidthPx() * 0.75;
      let h = w / aspect() * boundsPx().h / oneBlockWidthPx();
      if (h < 3 && w > 4) { h = 3; }
      const x = (oneBlockWidthPx() - w) / 2.0;
      const y = (boundsPx().h - h) / 2.0 + boundsPx().y;
      const result = { x, y, w, h };
      return result;
    }
    const h = boundsPx().h * 0.75;
    let w = h * aspect() * oneBlockWidthPx() / boundsPx().h;
    if (w < 3 && h > 4) { w = 3; }
    const x = (oneBlockWidthPx() - w) / 2.0;
    const y = (boundsPx().h - h) / 2.0 + boundsPx().y;
    const result = { x, y, w, h };
    return result;
  };
  const showTriangleDetail = () => (boundsPx().h / LINE_HEIGHT_PX) > 0.5;

  const isPoppedUp = () =>
    store.history.currentPopupSpecVeid() != null &&
    VeFns.compareVeids(VeFns.actualVeidFromVe(props.visualElement), store.history.currentPopupSpecVeid()!) == 0;
  const tableDropTargetOwnerPath = () => {
    if (!(props.visualElement.flags & VisualElementFlags.InsideTable) || props.visualElement.parentPath == null) {
      return null;
    }
    if (props.visualElement.flags & VisualElementFlags.Attachment) {
      const tablePath = VeFns.parentPath(props.visualElement.parentPath);
      return tablePath != "" ? tablePath : null;
    }
    return props.visualElement.parentPath;
  };
  const isTableChildDropTarget = () =>
    (store.anItemIsMoving.get() || store.externalFileDragActive.get()) &&
    tableDropTargetOwnerPath() != null &&
    store.perVe.getMoveOverChildContainerPath(tableDropTargetOwnerPath()!) === vePath();
  const tableChildDropHighlightBoundsPx = () =>
    (props.visualElement.flags & VisualElementFlags.InsideTable) &&
      !(props.visualElement.flags & VisualElementFlags.Attachment)
      ? boundsPx()
      : highlightBoundsPx();

  const bgOpaqueVal = () => `background-image: linear-gradient(270deg, ${hexToRGBA(Colors[pageItem().backgroundColorIndex], 0.7)}, ${hexToRGBA(Colors[pageItem().backgroundColorIndex], 0.75)});`;

  const renderHighlightsMaybe = () => {
    // Always highlight just the icon area when hovering over OpenPopup hitbox
    const openPopupBoundsPx = () => {
      const r = cloneBoundingBox(boundsPx())!;
      r.w = oneBlockWidthPx();
      return r;
    };
    return (
      <Switch>
        <Match when={props.visualElement.flags & VisualElementFlags.FindHighlighted}>
          <div class="absolute pointer-events-none"
            style={`left: ${boundsPx().x}px; top: ${boundsPx().y}px; ` +
              `width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
              `background-color: ${FIND_HIGHLIGHT_COLOR}; ` +
              `z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`} />
        </Match>
        <Match when={isTableChildDropTarget()}>
          <div class="absolute border border-item-line rounded-xs pointer-events-none"
            style={`left: ${tableChildDropHighlightBoundsPx().x + 2}px; top: ${tableChildDropHighlightBoundsPx().y + 2}px; ` +
              `width: ${tableChildDropHighlightBoundsPx().w - 4}px; height: ${tableChildDropHighlightBoundsPx().h - 4}px; ` +
              `z-index: ${Z_INDEX_LOCAL_OVERLAY}; ` +
              `background-color: #0044ff0a;`} />
        </Match>
        <Match when={store.perVe.getMovingItemIsOver(vePath())}>
          <div class="absolute border border-item-line rounded-xs pointer-events-none"
            style={`left: ${openPopupBoundsPx().x + 2}px; top: ${openPopupBoundsPx().y + 2}px; ` +
              `width: ${openPopupBoundsPx().w - 4}px; height: ${openPopupBoundsPx().h - 4}px; ` +
              `z-index: ${Z_INDEX_LOCAL_OVERLAY}; ` +
              `background-color: #0044ff0a;`} />
        </Match>
        <Match when={store.perVe.getMouseIsOverOpenPopup(vePath())}>
          <div class="absolute border border-item-line rounded-xs pointer-events-none"
            style={`left: ${openPopupBoundsPx().x + 2}px; top: ${openPopupBoundsPx().y + 2}px; ` +
              `width: ${openPopupBoundsPx().w - 4}px; height: ${openPopupBoundsPx().h - 4}px; ` +
              `z-index: ${Z_INDEX_LOCAL_OVERLAY}; ` +
              `background-color: #0044ff0a;`} />
          <Show when={lineHighlightBoundsPx() != null}>
            <div class="absolute border border-item-line rounded-xs"
              style={`left: ${lineHighlightBoundsPx()!.x + 2}px; top: ${lineHighlightBoundsPx()!.y + 2}px; ` +
                `width: ${lineHighlightBoundsPx()!.w - 4}px; height: ${lineHighlightBoundsPx()!.h - 4}px; ` +
                `z-index: ${Z_INDEX_LOCAL_OVERLAY}; `} />
          </Show>
        </Match>
        <Match when={!store.perVe.getMouseIsOverOpenPopup(vePath()) && store.perVe.getMouseIsOver(vePath())}>
          <div class="absolute border border-item-line rounded-xs pointer-events-none"
            style={`left: ${highlightBoundsPx().x + 2}px; top: ${highlightBoundsPx().y + 2}px; ` +
              `width: ${highlightBoundsPx().w - 4}px; height: ${highlightBoundsPx().h - 4}px; ` +
              `z-index: ${Z_INDEX_LOCAL_OVERLAY}; ` +
              `background-color: #0044ff0a;`} />
          <Show when={lineHighlightBoundsPx() != null}>
            <div class="absolute border border-item-line rounded-xs"
              style={`left: ${lineHighlightBoundsPx()!.x + 2}px; top: ${lineHighlightBoundsPx()!.y + 2}px; ` +
                `width: ${lineHighlightBoundsPx()!.w - 4}px; height: ${lineHighlightBoundsPx()!.h - 4}px; ` +
                `z-index: ${Z_INDEX_LOCAL_OVERLAY}; `} />
          </Show>
        </Match>
        <Match when={(props.visualElement.flags & VisualElementFlags.Selected) || isPoppedUp()}>
          <div class="absolute"
            style={`left: ${boundsPx().x + 1}px; top: ${boundsPx().y}px; width: ${boundsPx().w - 3}px; height: ${boundsPx().h}px; ` +
              `background-color: ${props.visualElement.flags & VisualElementFlags.FocusPageSelected ? SELECTED_DARK : SELECTED_LIGHT};`} />
        </Match>
      </Switch>);
  };

  // A collection shows its glyph in the page colour in place of the thumbnail, in the same one-block slot, so the
  // title's position and clipping are unchanged. Inside the thumbnail it was unreadable: a page thumbnail is often
  // well under 10px tall.
  const renderThumbnail = () =>
    <Show when={isCollectionPage(pageItem())}
      fallback={
        <div class="absolute border border-neutral-700 rounded-xs shadow-xs"
          style={`left: ${boundsPx().x + thumbBoundsPx().x}px; top: ${thumbBoundsPx().y}px; width: ${thumbBoundsPx().w}px; height: ${thumbBoundsPx().h}px; ` +
            bgOpaqueVal()} />}>
      <div class="absolute flex items-center justify-center pointer-events-none"
        style={`left: ${boundsPx().x}px; top: ${boundsPx().y}px; width: ${oneBlockWidthPx()}px; height: ${boundsPx().h}px;`}>
        <i class={COLLECTION_ICON_CLASS} aria-label="Collection"
          style={`font-size: ${Math.min(oneBlockWidthPx(), boundsPx().h) * 0.8}px; line-height: 1; ` +
            `color: ${hexToRGBA(Colors[pageItem().backgroundColorIndex], 1.0)};`} />
      </div>
    </Show>;

  const renderExpandIcon = () =>
    <Show when={itemCanExpandInLineItem(pageItem()) &&
      !(props.visualElement.flags & VisualElementFlags.Attachment) &&
      !(props.visualElement.flags & VisualElementFlags.DisableLineItemExpand) &&
      (props.visualElement.flags & VisualElementFlags.LineItem)}>
      <div class="absolute text-center text-neutral-400"
        style={`left: ${lineItemControlsRightPx(props.visualElement) - oneBlockWidthPx() * 0.85}px; top: ${boundsPx().y + boundsPx().h * PADDING_PROP}px; ` +
          `width: ${oneBlockWidthPx() / smallScale() * 0.8}px; height: ${boundsPx().h / smallScale() * 0.8}px; ` +
          `transform: scale(${smallScale()}); transform-origin: top left;`}>
        <i class={`fas ${store.perVe.getIsExpanded(vePath()) ? 'fa-minus' : 'fa-plus'}`} />
      </div>
    </Show>;

  // Link click events are handled in the global mouse up handler. However, calculating the text
  // hitbox is difficult, so this hook is here to enable the browser to conveniently do it for us.
  const aHrefMouseDown = (ev: MouseEvent) => {
    if (ev.button == MOUSE_LEFT) { ClickState.setLinkWasClicked(true); }
    ev.preventDefault();
  };
  const aHrefClick = (ev: MouseEvent) => { ev.preventDefault(); };
  const aHrefMouseUp = (ev: MouseEvent) => { ev.preventDefault(); };
  const titleRegionMouseDown = (ev: MouseEvent) => {
    if (store.overlay.textEditInfo()?.itemPath === vePath()) { return; }
    if (ev.button == MOUSE_LEFT) { ClickState.setLinkWasClicked(true); }
    ev.preventDefault();
  };
  const titleRegionClick = (ev: MouseEvent) => {
    if (store.overlay.textEditInfo()?.itemPath === vePath()) { return; }
    ev.preventDefault();
  };
  const titleRegionMouseUp = (ev: MouseEvent) => {
    if (store.overlay.textEditInfo()?.itemPath === vePath()) { return; }
    ev.preventDefault();
  };

  const inputListener = (ev: InputEvent) => {
    ev.stopPropagation();
    edit_inputListener(store, ev, false);
  }

  const keyDownHandler = (ev: KeyboardEvent) => {
    handleLineItemTitleKeyDown(store, ev, props.visualElement);
  }

  const renderText = () =>
    <div class="absolute overflow-hidden whitespace-nowrap"
      style={`left: ${boundsPx().x + oneBlockWidthPx()}px; ` +
        `top: ${boundsPx().y}px; ` +
        `width: ${expandableTitleWidthCssPx(props.visualElement, oneBlockWidthPx(), scale())}px; ` +
        `height: ${boundsPx().h / scale()}px; ` +
        `transform: scale(${scale()}); transform-origin: top left;`}
      onClick={titleRegionClick}
      onMouseDown={titleRegionMouseDown}
      onMouseUp={titleRegionMouseUp}>
      <Switch>
        <Match when={(store.overlay.textEditInfo() == null || store.overlay.textEditInfo()!.itemPath != vePath())}>
          <a id={VeFns.veToPath(props.visualElement) + ":title"}
            href={""}
            class={`text-black`}
            style={`display: inline-block; max-width: 100%; overflow: hidden; text-overflow: ellipsis; vertical-align: top; ` +
              `cursor: pointer; ` +
              `-webkit-user-drag: none; -khtml-user-drag: none; -moz-user-drag: none; -o-user-drag: none; user-drag: none;`}
            onClick={aHrefClick}
            onMouseDown={aHrefMouseDown}
            onMouseUp={aHrefMouseUp}>
            {pageItem().title}
          </a>
        </Match>
        <Match when={store.overlay.textEditInfo() != null}>
          <span id={VeFns.veToPath(props.visualElement) + ":title"}
            class={store.overlay.textEditInfo()?.itemPath == vePath() ? "select-text cursor-text" : ""}
            style={"display: inline-block; white-space: pre; outline: 0px solid transparent;"}
            contentEditable={canEdit() && store.overlay.textEditInfo()?.itemPath == vePath() && store.overlay.textEditInfo()?.colNum == null ? true : undefined}
            spellcheck={canEdit() && store.overlay.textEditInfo()?.itemPath == vePath() && store.overlay.textEditInfo()?.colNum == null}
            onKeyDown={keyDownHandler}
            onInput={inputListener}>
            {appendNewlineIfEmpty(pageItem().title)}<span></span>
          </span>
        </Match>
      </Switch>
    </div>;

  const renderLinkMarkingMaybe = () =>
    <Show when={linkHasTriangle(props.visualElement.linkItemMaybe) && showTriangleDetail()}>
      <div class="absolute text-center text-neutral-600"
        style={`left: ${boundsPx().x}px; top: ${boundsPx().y}px; ` +
          `width: ${oneBlockWidthPx() / scale()}px; height: ${boundsPx().h / scale()}px; ` +
          `transform: scale(${scale()}); transform-origin: top left;`}>
        <InfuLinkTriangle visualElement={props.visualElement} />
      </div>
    </Show>;

  return (
    <>
      {renderHighlightsMaybe()}
      {renderThumbnail()}
      {renderText()}
      {renderExpandIcon()}
      {renderLinkMarkingMaybe()}
      <Show when={(store.history.getFocusPathMaybe() === vePath() || pageIsFocusedOpenPopupSource(store, () => props.visualElement)) && shouldShowFocusRingForVisualElement(store, () => props.visualElement)}>
        <div class="absolute pointer-events-none"
          style={`left: ${boundsPx().x}px; top: ${boundsPx().y}px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
            `box-shadow: ${FOCUS_RING_BOX_SHADOW}; z-index: ${Z_INDEX_LOCAL_OVERLAY};`} />
      </Show>
    </>
  );
}

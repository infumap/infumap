/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Show, type JSX } from "solid-js";
import { LINE_HEIGHT_PX, LINK_TRIANGLE_SIZE_PX } from "../../constants";
import { linkHasTriangle } from "../../layout/link-triangle";
import { VeFns, VisualElementFlags, type VisualElement } from "../../layout/visual-element";
import { useStore } from "../../store/StoreProvider";
import { BorderType, Colors, LIGHT_BORDER_COLOR, borderColorForColorIdx, linearGradient } from "../../style";
import { InfuLinkTriangle } from "../library/InfuLinkTriangle";
import { autoMovedIntoViewBackgroundImage } from "./helper";

// Popups are window sized, so have a larger corner radius than items. The popup is drawn as separate title, content and
// border layers, which are each rounded to match.
export const POPUP_CORNER_RADIUS_PX = 6;
const POPUP_BORDER_WIDTH_PX = 2;
const POPUP_TOP_CORNERS_STYLE = `border-top-left-radius: ${POPUP_CORNER_RADIUS_PX}px; border-top-right-radius: ${POPUP_CORNER_RADIUS_PX}px; `;
export const POPUP_BOTTOM_CORNERS_STYLE = `border-bottom-left-radius: ${POPUP_CORNER_RADIUS_PX}px; border-bottom-right-radius: ${POPUP_CORNER_RADIUS_PX}px; `;

interface PopupFrameProps {
  visualElement: VisualElement;
  colorIndex: number;
}

function layerStyle(ve: VisualElement, toolbarHeightPx: number, heightPx = ve.boundsPx.h, outsetPx = 0) {
  const fixed = !!(ve.flags & VisualElementFlags.Fixed);
  const { x, y, w } = ve.boundsPx;
  return `position: ${fixed ? "fixed" : "absolute"}; left: ${x - outsetPx}px; ` +
    `top: ${y - outsetPx + (fixed ? toolbarHeightPx : 0)}px; ` +
    `width: ${w + 2 * outsetPx}px; height: ${heightPx + 2 * outsetPx}px; ` +
    VeFns.zIndexStyle(ve);
}

export function PopupShadow(props: { visualElement: VisualElement }) {
  const store = useStore();
  return (
    <div class="rounded-md blur-md"
      style={layerStyle(props.visualElement, store.topToolbarHeightPx(), props.visualElement.boundsPx.h, 10) +
        "background-color: #606060e8;"} />
  );
}

export function PopupBorder(props: PopupFrameProps) {
  const store = useStore();
  const color = () => props.visualElement.flags & VisualElementFlags.HasToolbarFocus
    ? borderColorForColorIdx(props.colorIndex, BorderType.Popup)
    : LIGHT_BORDER_COLOR;
  return (
    <div class="pointer-events-none"
      style={layerStyle(props.visualElement, store.topToolbarHeightPx()) +
        `border: ${POPUP_BORDER_WIDTH_PX}px solid ${color()}; border-radius: ${POPUP_CORNER_RADIUS_PX}px;`} />
  );
}

export function PopupTitleBar(props: PopupFrameProps & { children: JSX.Element, segmented?: boolean }) {
  const store = useStore();
  const headerHeightPx = () => props.visualElement.boundsPx.h - props.visualElement.viewportBoundsPx!.h;
  const titleScale = () => headerHeightPx() / LINE_HEIGHT_PX;
  const renderLinkTriangleMaybe = () =>
    <Show when={linkHasTriangle(props.visualElement.actualLinkItemMaybe)}>
      {/* Inset inside the popup border, which is drawn over the title. */}
      <div class="absolute pointer-events-none"
        style={`left: ${POPUP_BORDER_WIDTH_PX}px; top: ${POPUP_BORDER_WIDTH_PX}px; ` +
          `width: ${LINK_TRIANGLE_SIZE_PX + 12}px; height: ${LINK_TRIANGLE_SIZE_PX + 1}px; ` +
          `overflow: hidden; border-top-left-radius: ${POPUP_CORNER_RADIUS_PX - POPUP_BORDER_WIDTH_PX}px;`}>
        <InfuLinkTriangle visualElement={props.visualElement} />
      </div>
    </Show>;
  const popupWasAutoAdjusted = () => store.perVe.getAutoMovedIntoView(VeFns.veToPath(props.visualElement));
  const titleBackgroundImage = () => popupWasAutoAdjusted()
    ? `${autoMovedIntoViewBackgroundImage()}, ${linearGradient(props.colorIndex, 0.9)}`
    : linearGradient(props.colorIndex, 0.9);
  const titleWarningChromeStyle = () => popupWasAutoAdjusted()
    ? `box-shadow: inset 0 -2px 0 rgba(245, 158, 11, 0.95), inset 0 0 0 1px rgba(255, 251, 235, 0.75); `
    : "";

  return (
    <div data-infumap-popup-title-path={VeFns.veToPath(props.visualElement)}
      class="bg-white" classList={{ "flex flex-row": props.segmented }}
      style={layerStyle(props.visualElement, store.topToolbarHeightPx(), headerHeightPx()) +
        POPUP_TOP_CORNERS_STYLE + `background-image: ${titleBackgroundImage()}; ` + titleWarningChromeStyle()}>
      <Show when={!props.segmented} fallback={props.children}>
        <div class="absolute font-bold"
          style={`left: 0px; top: ${LINE_HEIGHT_PX * 0.05}px; ` +
            `width: ${props.visualElement.boundsPx.w / titleScale() * 0.92}px; height: ${LINE_HEIGHT_PX * 0.9}px; ` +
            `line-height: ${LINE_HEIGHT_PX}px; transform: scale(${titleScale() * 0.9}); transform-origin: top left; ` +
            `overflow-wrap: break-word; padding-left: 6px; margin-left: 4px; letter-spacing: -0.035em; ` +
            `color: ${Colors[props.colorIndex]};`}>
          {props.children}
        </div>
      </Show>
      {renderLinkTriangleMaybe()}
    </div>
  );
}

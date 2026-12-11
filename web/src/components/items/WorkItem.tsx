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
import { asWorkItem, WorkFns, workItemMarkerClass, workItemStatusLabel, workItemText } from "../../items/work-item";
import { COMPOSITE_MOVE_OUT_AREA_ADDITIONAL_RIGHT_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_SIZE_PX, CONTAINER_IN_COMPOSITE_PADDING_PX, FONT_SIZE_PX, GRID_SIZE, LINE_HEIGHT_PX, NOTE_PADDING_PX, Z_INDEX_LOCAL_HIGHLIGHT } from "../../constants";
import { FOCUS_RING_BOX_SHADOW, outlineColorForItem } from "../../style";
import { VisualElementProps } from "../VisualElement";
import { BoundingBox } from "../../util/geometry";
import { ItemFns } from "../../items/base/item-polymorphism";
import { VeFns, VisualElementFlags } from "../../layout/visual-element";
import { asXSizableItem, isXSizableItem } from "../../items/base/x-sizeable-item";
import { asPageItem, isPage } from "../../items/page-item";
import { linkHasTriangle } from "../../layout/link-triangle";
import { itemState } from "../../store/ItemState";
import { InfuLinkTriangle } from "../library/InfuLinkTriangle";
import { useStore } from "../../store/StoreProvider";
import { InfuResizeTriangle } from "../library/InfuResizeTriangle";
import { desktopPopupIconTextIndentPx } from "../../layout/text";
import { CompositeMoveOutHandle } from "./CompositeMoveOutHandle";
import { panic } from "../../util/lang";
import { asLinkItem, isLink } from "../../items/link-item";
import { appendNewlineIfEmpty } from "../../util/string";
import { autoMovedIntoViewWarningStyle, desktopStackRootStyle, documentPageMoveOutBoxPxMaybe, effectiveFlowItemWidthGrMaybe, highlightStyle, shouldShowFocusRingForVisualElement, shouldShowMoveOutHandle } from "./helper";


// REMINDER: it is not valid to access VesCache in the item components (will result in heisenbugs)

/** A work item on a page: a marker for its state, then its result wrapped, or what it would do, dimmed. */
export const WorkItem_Desktop: Component<VisualElementProps> = (props: VisualElementProps) => {
  const store = useStore();

  const isPopup = () => !!(props.visualElement.flags & VisualElementFlags.Popup);
  const workItem = () => asWorkItem(props.visualElement.displayItem);
  const shown = () => workItemText(workItem());
  const vePath = () => VeFns.veToPath(props.visualElement);
  const boundsPx = () => props.visualElement.boundsPx;
  const positionClass = () => (props.visualElement.flags & VisualElementFlags.Fixed) ? 'fixed' : 'absolute';
  const isInCompositeOrDocument = () => (props.visualElement.flags & VisualElementFlags.InsideCompositeOrDoc) != 0;

  const sizeBl = () => {
    if (isInCompositeOrDocument()) {
      const cloned = WorkFns.asWorkMeasurable(ItemFns.cloneMeasurableFields(props.visualElement.displayItem));
      const parentVeid = VeFns.veidFromPath(props.visualElement.parentPath!);
      const parentDisplayItem = itemState.get(parentVeid.itemId)!;
      let parentTreeItem = VeFns.treeItemFromVeid(parentVeid);
      if (parentTreeItem == null) {
        // A virtual link (not in itemState), as in a list page's selected page.
        parentTreeItem = itemState.get(parentVeid.itemId)!;
      }
      if (isPage(parentDisplayItem)) {
        cloned.spatialWidthGr = asPageItem(parentDisplayItem).docWidthBl * GRID_SIZE;
      } else {
        const effectiveWidthGr = effectiveFlowItemWidthGrMaybe(props.visualElement);
        cloned.spatialWidthGr = effectiveWidthGr != null
          ? effectiveWidthGr
          : isXSizableItem(parentTreeItem)
            ? asXSizableItem(parentTreeItem).spatialWidthGr
            : isLink(parentTreeItem)
              ? asLinkItem(parentTreeItem).spatialWidthGr
              : panic(`WorkItem sizeBl: parentTreeItem has unexpected type: ${parentTreeItem.itemType}`);
      }
      return ItemFns.calcSpatialDimensionsBl(cloned);
    }
    if (props.visualElement.linkItemMaybe != null) {
      return ItemFns.calcSpatialDimensionsBl(props.visualElement.linkItemMaybe!);
    }
    return WorkFns.calcSpatialDimensionsBl(workItem());
  };
  const naturalWidthPx = () => sizeBl().w * LINE_HEIGHT_PX - NOTE_PADDING_PX * 2;
  const naturalHeightPx = () => sizeBl().h * LINE_HEIGHT_PX;
  const widthScale = () => (boundsPx().w - NOTE_PADDING_PX * 2) / naturalWidthPx();
  const heightScale = () => (boundsPx().h - NOTE_PADDING_PX * 2 + (LINE_HEIGHT_PX - FONT_SIZE_PX)) / naturalHeightPx();
  const textBlockScale = () => widthScale();
  const lineHeightScale = () => heightScale() / widthScale();
  const showTriangleDetail = () => (boundsPx().h / naturalHeightPx()) > 0.5;
  const blockSize = () => ({ w: boundsPx().w / sizeBl().w, h: boundsPx().h / sizeBl().h });
  const markerScale = () => (blockSize().h / LINE_HEIGHT_PX) * 0.94;

  const moveOutOfCompositeBox = (): BoundingBox => {
    const documentBox = documentPageMoveOutBoxPxMaybe(props.visualElement);
    if (documentBox != null) { return documentBox; }
    return ({
      x: boundsPx().w
        - COMPOSITE_MOVE_OUT_AREA_SIZE_PX
        - COMPOSITE_MOVE_OUT_AREA_MARGIN_PX
        - COMPOSITE_MOVE_OUT_AREA_ADDITIONAL_RIGHT_MARGIN_PX
        - CONTAINER_IN_COMPOSITE_PADDING_PX,
      y: COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
      w: COMPOSITE_MOVE_OUT_AREA_SIZE_PX,
      h: boundsPx().h - (COMPOSITE_MOVE_OUT_AREA_MARGIN_PX * 2),
    });
  };
  const attachCompositeBoundsPx = (): BoundingBox => ({ x: 0, y: boundsPx().h - 1, w: boundsPx().w - 2, h: 1 });

  const isFocused = () => store.history.getFocusPathMaybe() === vePath();

  const outerClass = () => isInCompositeOrDocument()
    ? `rounded-item`
    : `border border-item-border rounded-item bg-white ${props.suppressLocalShadow ? "" : "hover:shadow-md"}`;

  const shadowOuterClass = () => isPopup()
    ? `absolute border border-item-border rounded-item shadow-xl blur-md bg-neutral-700 pointer-events-none`
    : `absolute border border-item-border rounded-item shadow-xl bg-white`;

  const renderDetailed = () =>
    <>
      <Show when={(props.visualElement.flags & VisualElementFlags.FindHighlighted) || (props.visualElement.flags & VisualElementFlags.SelectionHighlighted)}>
        <div class="absolute pointer-events-none rounded-item"
          style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
            `${highlightStyle(props.visualElement.flags)}z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`} />
      </Show>
      <div class="absolute text-center pointer-events-none"
        title={workItemStatusLabel(workItem())}
        style={`left: 0px; top: ${-Math.max(blockSize().h * 0.03, 0.5)}px; ` +
          `width: ${blockSize().w / markerScale()}px; height: ${blockSize().h / markerScale()}px; ` +
          `transform: scale(${markerScale()}); transform-origin: top left; z-index: ${Z_INDEX_LOCAL_HIGHLIGHT};`}>
        <i class={workItemMarkerClass(workItem())} />
      </div>
      <div class={`text-left ${shown().dimmed ? "text-neutral-400" : ""}`}
        style={`position: absolute; ` +
          `left: ${NOTE_PADDING_PX * textBlockScale()}px; ` +
          `top: ${(NOTE_PADDING_PX - LINE_HEIGHT_PX / 4) * textBlockScale()}px; ` +
          `width: ${naturalWidthPx()}px; ` +
          `line-height: ${LINE_HEIGHT_PX * lineHeightScale()}px; ` +
          `transform: scale(${textBlockScale()}); transform-origin: top left; ` +
          `overflow-wrap: break-word; white-space: pre-wrap; ` +
          `text-indent: ${desktopPopupIconTextIndentPx(sizeBl().w)}px;`}>
        {appendNewlineIfEmpty(shown().text)}
      </div>
      <Show when={shouldShowMoveOutHandle(store, props.visualElement)}>
        <CompositeMoveOutHandle boundsPx={moveOutOfCompositeBox()} active={store.perVe.getMouseIsOverCompositeMoveOut(vePath())} vePath={vePath()} />
      </Show>
      <Show when={linkHasTriangle(props.visualElement.linkItemMaybe) &&
        !(isPopup() && (props.visualElement.actualLinkItemMaybe == null)) &&
        showTriangleDetail()}>
        <InfuLinkTriangle visualElement={props.visualElement} />
      </Show>
      <Show when={!isInCompositeOrDocument() && showTriangleDetail()}>
        <InfuResizeTriangle />
      </Show>
      <Show when={store.perVe.getMovingItemIsOverAttachComposite(vePath())}>
        <div class={`absolute border border-black`}
          style={`left: ${attachCompositeBoundsPx().x}px; top: ${attachCompositeBoundsPx().y}px; width: ${attachCompositeBoundsPx().w}px; height: ${attachCompositeBoundsPx().h}px;`} />
      </Show>
    </>;

  return (
    <div class={positionClass()}
      style={`left: ${boundsPx().x}px; top: ${boundsPx().y + ((props.visualElement.flags & VisualElementFlags.Fixed) ? store.topToolbarHeightPx() : 0)}px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
        `${desktopStackRootStyle(props.visualElement)}`}>
      <Show when={!props.suppressLocalShadow && !isInCompositeOrDocument() && !(props.visualElement.flags & VisualElementFlags.DockItem)}>
        <div class={shadowOuterClass()}
          style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; z-index: 0;`} />
      </Show>
      <div class={`absolute ${outerClass()}`}
        style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; z-index: 1; ` +
          `${!(props.visualElement.flags & VisualElementFlags.Detailed) ? `background-color: ${outlineColorForItem(props.visualElement.displayItem)}; ` : ''}`}>
        <Show when={props.visualElement.flags & VisualElementFlags.Detailed}>
          {renderDetailed()}
        </Show>
      </div>
      <Show when={isFocused() && shouldShowFocusRingForVisualElement(store, () => props.visualElement)}>
        <div class="absolute pointer-events-none rounded-item"
          style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${boundsPx().h}px; ` +
            `box-shadow: ${FOCUS_RING_BOX_SHADOW}; z-index: 2;`} />
      </Show>
      <Show when={store.perVe.getAutoMovedIntoView(vePath())}>
        <div class="absolute pointer-events-none rounded-item"
          style={autoMovedIntoViewWarningStyle(boundsPx().w, boundsPx().h)} />
      </Show>
    </div>
  );
}

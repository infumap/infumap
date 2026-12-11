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

import { ITEM_BORDER_WIDTH_PX, NATURAL_BLOCK_SIZE_PX, RESIZE_BOX_SIZE_PX, WIDTH_RESIZE_STRIP_PX } from "../../constants";
import { PageFlags } from "../../items/base/flags-item";
import { Item, ItemType } from "../../items/base/item";
import { ItemFns } from "../../items/base/item-polymorphism";
import { isComposite } from "../../items/composite-item";
import { LinkItem, asLinkItem, isLink, StandInItem } from "../../items/link-item";
import { ArrangeAlgorithm, PageFns, PageItem, asPageItem, isPage, pageUsesEmbeddedInteractiveMode } from "../../items/page-item";
import { itemState } from "../../store/ItemState";
import { StoreContextModel } from "../../store/StoreProvider";
import { BoundingBox, cloneBoundingBox, zeroBoundingBoxTopLeft } from "../../util/geometry";
import { HitboxFlags, HitboxFns } from "../hitbox";
import { ItemGeometry } from "../item-geometry";
import { VesCache } from "../ves-cache";
import { VeFns, VisualElementFlags, VisualElementPath, VisualElementRelationships, VisualElementSpec, MoveSourceOutline } from "../visual-element";
import { ArrangeItemFlags, arrangeFlagIsRoot, arrangeItem, arrangeItemPath, arrangePreviewChildPath, arrangedItemIsInOverlaySelection, getCommonVisualElementFlags } from "./item";
import { arrangeCellPopupPath, calcSpatialPopupGeometry } from "./popup";
import { getVePropertiesForItem, moveSourceGapIds, standInMaybe } from "./util";
import { MouseActionState } from "../../input/state";


// A spatial page is stretched to fill its viewport unless its aspect differs from the viewport's by more than these
// ratios, beyond which it keeps its aspect and scrolls.
// TODO (MEDIUM): make these cutoff aspect ratios configurable in user settings.
export const SPATIAL_SCROLL_X_ASPECT_RATIO = 1.3;
export const SPATIAL_SCROLL_Y_ASPECT_RATIO = 0.7;


export function arrange_spatial_page(
  store: StoreContextModel,
  parentPath: VisualElementPath,
  displayItem_pageWithChildren: PageItem,
  linkItemMaybe_pageWithChildren: StandInItem | null,
  actualLinkItemMaybe_pageWithChildren: StandInItem | null,
  geometry: ItemGeometry,
  flags: ArrangeItemFlags): { spec: VisualElementSpec, relationships: VisualElementRelationships } {

  const pageWithChildrenVeid = VeFns.veidFromItems(displayItem_pageWithChildren, linkItemMaybe_pageWithChildren ? linkItemMaybe_pageWithChildren : actualLinkItemMaybe_pageWithChildren);
  const pageWithChildrenVePath = VeFns.addVeidToPath(pageWithChildrenVeid, parentPath);

  const parentIsPopup = !!(flags & ArrangeItemFlags.IsPopupRoot);

  const isFull = geometry.boundsPx.h == store.desktopMainAreaBoundsPx().h;
  if (isFull) {
    VesCache.titles.pushTopTitledPage(pageWithChildrenVePath);
  }

  const childAreaBoundsPx = (() => {
    const aspect = geometry.viewportBoundsPx!.w / geometry.viewportBoundsPx!.h;
    const pageAspect = displayItem_pageWithChildren.naturalAspect;
    let result = zeroBoundingBoxTopLeft(cloneBoundingBox(geometry.viewportBoundsPx)!);
    if (pageAspect / aspect > SPATIAL_SCROLL_X_ASPECT_RATIO) {
      // page to scroll horizontally.
      result.w = Math.round(result.h * pageAspect);
    } else if (pageAspect / aspect < SPATIAL_SCROLL_Y_ASPECT_RATIO) {
      // page needs to scroll vertically.
      result.h = Math.round(result.w / pageAspect);
    }
    return result;
  })();

  const isEmbeddedInteractive =
    !!(displayItem_pageWithChildren.flags & PageFlags.EmbeddedInteractive) &&
    (VeFns.pathDepth(parentPath) >= 2) &&
    !(flags & ArrangeItemFlags.IsTopRoot) &&
    !(flags & ArrangeItemFlags.IsPopupRoot) &&
    !(flags & ArrangeItemFlags.IsListPageMainRoot);

  const highlightedPath = store.find.highlightedPath.get();
  const isHighlighted = highlightedPath !== null && highlightedPath === pageWithChildrenVePath;
  const isSelectionHighlighted = arrangedItemIsInOverlaySelection(
    store, VeFns.veidFromItems(displayItem_pageWithChildren, actualLinkItemMaybe_pageWithChildren), linkItemMaybe_pageWithChildren);

  const pageSpec: VisualElementSpec = {
    displayItem: displayItem_pageWithChildren,
    linkItemMaybe: linkItemMaybe_pageWithChildren,
    actualLinkItemMaybe: actualLinkItemMaybe_pageWithChildren,
    flags: VisualElementFlags.Detailed | VisualElementFlags.ShowChildren |
      getCommonVisualElementFlags(flags) |
      (flags & ArrangeItemFlags.IsPopupRoot && store.history.getFocusItem().id == pageWithChildrenVeid.itemId ? VisualElementFlags.HasToolbarFocus : VisualElementFlags.None) |
      (isEmbeddedInteractive ? VisualElementFlags.EmbeddedInteractiveRoot : VisualElementFlags.None) |
      (isHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None) |
      (isSelectionHighlighted ? VisualElementFlags.SelectionHighlighted : VisualElementFlags.None),
    _arrangeFlags_useForPartialRearrangeOnly: flags,
    boundsPx: geometry.boundsPx,
    viewportBoundsPx: geometry.viewportBoundsPx!,
    hitboxes: geometry.hitboxes,
    childAreaBoundsPx,
    parentPath,
  };

  const pageRelationships: VisualElementRelationships = {};
  const pageChildAreaBoundsPx = pageSpec.childAreaBoundsPx!;

  const scrollableChildAreaBoundsPx: BoundingBox = {
    x: 0,
    y: 0,
    w: pageChildAreaBoundsPx.w,
    h: pageChildAreaBoundsPx.h,
  };

  const keepGeometryInsideScrollableArea = (itemGeometry: ItemGeometry): { geometry: ItemGeometry, wasAutoMoved: boolean } => {
    const nextBoundsPx = cloneBoundingBox(itemGeometry.boundsPx)!;
    const minX = scrollableChildAreaBoundsPx.x;
    const minY = scrollableChildAreaBoundsPx.y;
    // Spatial geometry adds a border pixel beyond the item's block dimensions. Exclude it so items touching the
    // right or bottom edge stay in place without a warning. The epsilon only absorbs floating point roundoff.
    const widthPx = nextBoundsPx.w - ITEM_BORDER_WIDTH_PX;
    const heightPx = nextBoundsPx.h - ITEM_BORDER_WIDTH_PX;
    const epsilonPx = 1e-6;
    const isOutside = nextBoundsPx.x < minX - epsilonPx || nextBoundsPx.y < minY - epsilonPx ||
      nextBoundsPx.x + widthPx > minX + scrollableChildAreaBoundsPx.w + epsilonPx ||
      nextBoundsPx.y + heightPx > minY + scrollableChildAreaBoundsPx.h + epsilonPx;
    if (!isOutside) {
      return { geometry: itemGeometry, wasAutoMoved: false };
    }
    const maxX = minX + Math.max(0, scrollableChildAreaBoundsPx.w - widthPx);
    const maxY = minY + Math.max(0, scrollableChildAreaBoundsPx.h - heightPx);
    const clampedX = Math.min(Math.max(nextBoundsPx.x, minX), maxX);
    const clampedY = Math.min(Math.max(nextBoundsPx.y, minY), maxY);
    const dx = clampedX - nextBoundsPx.x;
    const dy = clampedY - nextBoundsPx.y;
    if (dx === 0 && dy === 0) {
      // An oversized item can already be at the origin and still extend outside the page.
      return { geometry: itemGeometry, wasAutoMoved: true };
    }

    nextBoundsPx.x += dx;
    nextBoundsPx.y += dy;

    return {
      geometry: {
        ...itemGeometry,
        boundsPx: nextBoundsPx,
        viewportBoundsPx: itemGeometry.viewportBoundsPx == null
          ? null
          : {
            ...itemGeometry.viewportBoundsPx,
            x: itemGeometry.viewportBoundsPx.x + dx,
            y: itemGeometry.viewportBoundsPx.y + dy,
          },
      },
      wasAutoMoved: true,
    };
  };

  const parentPageInnerDimensionsBl = PageFns.calcInnerSpatialDimensionsBl(displayItem_pageWithChildren);
  const childScale = pageChildAreaBoundsPx.w / parentPageInnerDimensionsBl.w / NATURAL_BLOCK_SIZE_PX.w;
  const renderChildrenAsFull = !(flags & ArrangeItemFlags.IsPreview) &&
    (arrangeFlagIsRoot(flags) || !!(displayItem_pageWithChildren.flags & PageFlags.EmbeddedInteractive));

  const childrenPaths: Array<VisualElementPath> = [];
  for (let i = 0; i < displayItem_pageWithChildren.computed_children.length; ++i) {
    const childId = displayItem_pageWithChildren.computed_children[i];
    const childItem = itemState.get(childId)!;
    const actualLinkItemMaybe = standInMaybe(childItem);
    const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, childItem);
    const emitHitboxes = true;
    const childItemIsPopup = false; // never the case.
    const childItemIsEmbeddedInteractive = isPage(childItem) && pageUsesEmbeddedInteractiveMode(asPageItem(childItem));
    const hasChildChanges = false; // it may do, but only matters for popups.
    const hasDefaultChanges = false;
    const compositeIsCollapsed = isComposite(displayItem) &&
      store.perItem.getCompositeIsCollapsed(VeFns.veidFromItems(displayItem, linkItemMaybe));
    const itemGeometry = ItemFns.calcGeometry_Spatial(
      childItem,
      zeroBoundingBoxTopLeft(pageSpec.childAreaBoundsPx!),
      parentPageInnerDimensionsBl,
      parentIsPopup,
      emitHitboxes,
      childItemIsPopup,
      hasChildChanges,
      hasDefaultChanges,
      false,
      store.smallScreenMode(),
      compositeIsCollapsed);
    addWidthResizeHitboxMaybe(itemGeometry);
    const { geometry: visibleItemGeometry, wasAutoMoved } = keepGeometryInsideScrollableArea(itemGeometry);
    let childPath: VisualElementPath;
    if (renderChildrenAsFull) {
      childPath = arrangeItemPath(
        store, pageWithChildrenVePath, ArrangeAlgorithm.SpatialStretch, childItem, actualLinkItemMaybe, visibleItemGeometry,
        ArrangeItemFlags.RenderChildrenAsFull |
        (childItemIsEmbeddedInteractive ? ArrangeItemFlags.IsEmbeddedInteractiveRoot : ArrangeItemFlags.None) |
        (childItemIsPopup ? ArrangeItemFlags.IsPopupRoot : ArrangeItemFlags.None) |
        (parentIsPopup ? ArrangeItemFlags.ParentIsPopup : ArrangeItemFlags.None));
    } else {
      childPath = arrangePreviewChildPath(
        store, pageWithChildrenVePath, displayItem, linkItemMaybe, actualLinkItemMaybe, visibleItemGeometry, childScale,
        flags & ArrangeItemFlags.IsMoving ? ArrangeItemFlags.IsMoving : ArrangeItemFlags.None);
    }
    store.perVe.setAutoMovedIntoView(childPath, wasAutoMoved);
    childrenPaths.push(childPath);
  }
  pageRelationships.childrenPaths = childrenPaths;

  // Where the moving items were: their places are left empty anyway, so this only outlines them.
  const moveSourceOutlines: Array<MoveSourceOutline> = [];
  const gapIds = moveSourceGapIds(displayItem_pageWithChildren.id);
  for (const entry of MouseActionState.getMoveRollback() ?? []) {
    const item = itemState.get(entry.id);
    if (!gapIds.has(entry.id) || item == null) { continue; }
    const startItem = { ...item, spatialPositionGr: entry.spatialPositionGr } as Item;
    const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, item);
    const compositeIsCollapsed = isComposite(displayItem) &&
      store.perItem.getCompositeIsCollapsed(VeFns.veidFromItems(displayItem, linkItemMaybe));
    const startGeometry = ItemFns.calcGeometry_Spatial(
      startItem, zeroBoundingBoxTopLeft(pageChildAreaBoundsPx), parentPageInnerDimensionsBl,
      parentIsPopup, false, false, false, false, false, store.smallScreenMode(), compositeIsCollapsed);
    moveSourceOutlines.push({ boundsPx: keepGeometryInsideScrollableArea(startGeometry).geometry.boundsPx, listPageRowBand: null, slotIndex: null });
  }
  pageSpec.moveSourceOutlines = moveSourceOutlines;

  if (flags & ArrangeItemFlags.IsTopRoot) {
    const currentPopupSpec = store.history.currentPopupSpec();
    if (currentPopupSpec != null) {
      const popupItemType = itemState.get(currentPopupSpec.actualVeid.itemId)!.itemType;
      const isFromAttachment = currentPopupSpec.isFromAttachment ?? false;
      const isSourceTopLeftAnchored = currentPopupSpec.sourceTopLeftGr != null &&
        popupItemType != ItemType.Page &&
        popupItemType != ItemType.Image;
      if (popupItemType == ItemType.Page || popupItemType == ItemType.Image || isFromAttachment || isSourceTopLeftAnchored) {
        // Position of page/image popup in spatial pages is user defined.
        // Use the shared geometry calculation from popup.ts
        const { geometry, linkItem, actualLinkItemMaybe, wasAutoAdjusted } = calcSpatialPopupGeometry(
          store,
          displayItem_pageWithChildren,
          currentPopupSpec.actualVeid,
          pageSpec.childAreaBoundsPx!
        );

        const popupVes = arrangeItem(
          store, pageWithChildrenVePath, ArrangeAlgorithm.SpatialStretch, linkItem, actualLinkItemMaybe, geometry,
          ArrangeItemFlags.RenderChildrenAsFull | ArrangeItemFlags.IsPopupRoot);
        pageRelationships.popupPath = VeFns.veToPath(popupVes.get());
        store.perVe.setAutoMovedIntoView(pageRelationships.popupPath, wasAutoAdjusted);

      } else {
        pageRelationships.popupPath = arrangeCellPopupPath(store);
      }
    }
  }

  return { spec: pageSpec, relationships: pageRelationships };
}


/**
 * Adds a strip inside the right edge of a resizable item that resizes its width. An item taller than its page has its
 * bottom right resize corner clipped, and a page child's width is all the corner changes in most cases anyway.
 */
function addWidthResizeHitboxMaybe(geometry: ItemGeometry) {
  const hitboxes = geometry.hitboxes;
  const resizeIdx = hitboxes.findIndex(hb => hb.type == HitboxFlags.Resize);
  if (resizeIdx == -1) { return; }
  const { w, h } = geometry.boundsPx;
  // Stops above the corner so the corner keeps resizing both dimensions. Inserted before the corner, as the table
  // and composite hit handlers expect it to be the last hitbox.
  hitboxes.splice(resizeIdx, 0, HitboxFns.create(HitboxFlags.WidthResize, {
    x: w - WIDTH_RESIZE_STRIP_PX,
    y: 0,
    w: WIDTH_RESIZE_STRIP_PX,
    h: Math.max(0, h - RESIZE_BOX_SIZE_PX),
  }));
}

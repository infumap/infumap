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

import { LINE_HEIGHT_PX } from "../../constants";
import { CursorEventState, MouseActionState } from "../../input/state";
import { PageFlags } from "../../items/base/flags-item";
import { isQueryItem } from "../../items/query-item";
import { ItemType } from "../../items/base/item";
import { ItemFns } from "../../items/base/item-polymorphism";
import { asLinkItem, isLink, LinkItem, StandInItem } from "../../items/link-item";
import { ArrangeAlgorithm, asPageItem, isPage, PageItem, pageUsesEmbeddedInteractiveMode } from "../../items/page-item";
import { itemState } from "../../store/ItemState";
import { StoreContextModel } from "../../store/StoreProvider";
import { BoundingBox, cloneBoundingBox, zeroBoundingBoxTopLeft } from "../../util/geometry";
import { assert } from "../../util/lang";
import { SEARCH_WORKSPACE_UID, SOLO_ITEM_HOLDER_PAGE_UID } from "../../util/uid";
import { ItemGeometry } from "../item-geometry";
import { VesCache } from "../ves-cache";
import { VeFns, VisualElementFlags, VisualElementPath, VisualElementRelationships, VisualElementSpec } from "../visual-element";
import { arrangeFlagIsRoot, arrangeItemPath, ArrangeItemFlags, getCommonVisualElementFlags, pageContentScale } from "./item";
import { arrangeCellPopupPath, arrangeSourceAnchoredPopupPath, shouldArrangeSourceAnchoredPopup } from "./popup";
import { getMovingTreeItemInParentMaybe, standInMaybe } from "./util";

const SOLO_ITEM_SMALL_DISPLAY_SHORT_SIDE_PX = 420;
const SOLO_ITEM_NORMAL_DISPLAY_SHORT_SIDE_PX = 640;
const SOLO_ITEM_MIN_DISPLAY_GAP_PX = 2;
const SOLO_ITEM_NORMAL_DISPLAY_GAP_PX = 20;

function calcSoloItemDisplayGapPx(boundsPx: BoundingBox): number {
  const shortSidePx = Math.min(boundsPx.w, boundsPx.h);
  if (shortSidePx <= 0) { return 0; }
  if (shortSidePx <= SOLO_ITEM_SMALL_DISPLAY_SHORT_SIDE_PX) {
    return SOLO_ITEM_MIN_DISPLAY_GAP_PX;
  }
  if (shortSidePx >= SOLO_ITEM_NORMAL_DISPLAY_SHORT_SIDE_PX) {
    return SOLO_ITEM_NORMAL_DISPLAY_GAP_PX;
  }

  const proportion =
    (shortSidePx - SOLO_ITEM_SMALL_DISPLAY_SHORT_SIDE_PX) /
    (SOLO_ITEM_NORMAL_DISPLAY_SHORT_SIDE_PX - SOLO_ITEM_SMALL_DISPLAY_SHORT_SIDE_PX);
  const gapPx = SOLO_ITEM_MIN_DISPLAY_GAP_PX + proportion * (SOLO_ITEM_NORMAL_DISPLAY_GAP_PX - SOLO_ITEM_MIN_DISPLAY_GAP_PX);
  return Math.round(gapPx);
}

function insetBoundsPx(boundsPx: BoundingBox, insetPx: number): BoundingBox {
  const xInsetPx = Math.min(insetPx, Math.max(0, (boundsPx.w - 1) / 2.0));
  const yInsetPx = Math.min(insetPx, Math.max(0, (boundsPx.h - 1) / 2.0));
  return {
    x: boundsPx.x + xInsetPx,
    y: boundsPx.y + yInsetPx,
    w: boundsPx.w - 2.0 * xInsetPx,
    h: boundsPx.h - 2.0 * yInsetPx,
  };
}

export function arrange_single_cell_page(
  store: StoreContextModel,
  parentPath: VisualElementPath,
  displayItem_pageWithChildren: PageItem,
  linkItemMaybe_pageWithChildren: StandInItem | null,
  actualLinkItemMaybe_pageWithChildren: StandInItem | null,
  geometry: ItemGeometry,
  flags: ArrangeItemFlags): { spec: VisualElementSpec, relationships: VisualElementRelationships } {

  const pageWithChildrenVeid = VeFns.veidFromItems(displayItem_pageWithChildren, linkItemMaybe_pageWithChildren ? linkItemMaybe_pageWithChildren : actualLinkItemMaybe_pageWithChildren);
  const pageWithChildrenVePath = VeFns.addVeidToPath(pageWithChildrenVeid, parentPath);

  const parentIsPopup = flags & ArrangeItemFlags.IsPopupRoot;

  const isFull = geometry.boundsPx.h == store.desktopMainAreaBoundsPx().h;
  if (isFull) {
    VesCache.titles.pushTopTitledPage(pageWithChildrenVePath);
  }

  let movingItem = null;
  const movingItemInThisPage = getMovingTreeItemInParentMaybe(displayItem_pageWithChildren.id);
  movingItem = movingItemInThisPage;

  const pageItem = asPageItem(displayItem_pageWithChildren);

  const childAreaBoundsPx = (() => {
    const result = zeroBoundingBoxTopLeft(cloneBoundingBox(geometry.viewportBoundsPx)!);
    return result;
  })();

  const isEmbeddedInteractive =
    !!(displayItem_pageWithChildren.flags & PageFlags.EmbeddedInteractive) &&
    (VeFns.pathDepth(parentPath) >= 2) &&
    !(flags & ArrangeItemFlags.IsTopRoot) &&
    !(flags & ArrangeItemFlags.IsPopupRoot) &&
    !(flags & ArrangeItemFlags.IsListPageMainRoot);

  const pageSpec: VisualElementSpec = {
    displayItem: displayItem_pageWithChildren,
    linkItemMaybe: linkItemMaybe_pageWithChildren,
    actualLinkItemMaybe: actualLinkItemMaybe_pageWithChildren,
    flags: VisualElementFlags.Detailed | VisualElementFlags.ShowChildren |
      getCommonVisualElementFlags(flags) |
      (flags & ArrangeItemFlags.IsPopupRoot && store.history.getFocusItem().id == pageWithChildrenVeid.itemId ? VisualElementFlags.HasToolbarFocus : VisualElementFlags.None) |
      (isEmbeddedInteractive ? VisualElementFlags.EmbeddedInteractiveRoot : VisualElementFlags.None),
    _arrangeFlags_useForPartialRearrangeOnly: flags,
    boundsPx: geometry.boundsPx,
    viewportBoundsPx: geometry.viewportBoundsPx!,
    hitboxes: geometry.hitboxes,
    childAreaBoundsPx,
    parentPath,
    cellSizePx: { w: childAreaBoundsPx.w, h: childAreaBoundsPx.h },
    numRows: 1,
  };

  const pageRelationships: VisualElementRelationships = {};

  const cellBoundsPx = (() => {
    const result = {
      x: 0,
      y: 0,
      w: childAreaBoundsPx.w,
      h: childAreaBoundsPx.h
    };
    if ((flags & ArrangeItemFlags.IsTopRoot) && displayItem_pageWithChildren.id == SOLO_ITEM_HOLDER_PAGE_UID) {
      if (pageItem.computed_children[0] == SEARCH_WORKSPACE_UID) { return result; }
      return insetBoundsPx(result, calcSoloItemDisplayGapPx(result));
    }
    return result;
  })();

  const childrenPaths: Array<VisualElementPath> = [];
  for (let i = 0; i < pageItem.computed_children.length; ++i) {
    const childItem = itemState.get(pageItem.computed_children[i])!;
    const actualLinkItemMaybe = standInMaybe(childItem);
    if (movingItemInThisPage && childItem.id == movingItemInThisPage!.id) {
      continue;
    }

    const childItemIsEmbeddedInteractive = isPage(childItem) && pageUsesEmbeddedInteractiveMode(asPageItem(childItem));
    const renderChildrenAsFull = !(flags & ArrangeItemFlags.IsPreview) && arrangeFlagIsRoot(flags);

    const soloChat = displayItem_pageWithChildren.id == SOLO_ITEM_HOLDER_PAGE_UID && isQueryItem(childItem);
    const cellGeometry = ItemFns.calcGeometry_InCell(childItem, cellBoundsPx, false, !!(flags & ArrangeItemFlags.IsPopupRoot), false, false, false, false, soloChat, false, store.smallScreenMode());
    if (soloChat) { cellGeometry.hitboxes = []; }

    childrenPaths.push(arrangeItemPath(
      store, pageWithChildrenVePath, ArrangeAlgorithm.Grid, childItem, actualLinkItemMaybe, cellGeometry,
      (renderChildrenAsFull ? ArrangeItemFlags.RenderChildrenAsFull : ArrangeItemFlags.None) |
      (childItemIsEmbeddedInteractive ? ArrangeItemFlags.IsEmbeddedInteractiveRoot : ArrangeItemFlags.None) |
      (parentIsPopup ? ArrangeItemFlags.ParentIsPopup : ArrangeItemFlags.None)));
  }

  if (movingItemInThisPage) {
    const actualMovingItemLinkItemMaybe = standInMaybe(movingItemInThisPage);

    let scrollPropY;
    let scrollPropX;
    if (flags & ArrangeItemFlags.IsPopupRoot) {
      const popupSpec = store.history.currentPopupSpec();
      assert(itemState.get(popupSpec!.actualVeid.itemId)!.itemType == ItemType.Page, "popup spec does not have type page.");
      scrollPropY = store.perItem.getPageScrollYProp(popupSpec!.actualVeid);
      scrollPropX = store.perItem.getPageScrollXProp(popupSpec!.actualVeid);
    } else {
      scrollPropY = store.perItem.getPageScrollYProp(VeFns.veidFromItems(displayItem_pageWithChildren, linkItemMaybe_pageWithChildren));
      scrollPropX = store.perItem.getPageScrollXProp(VeFns.veidFromItems(displayItem_pageWithChildren, linkItemMaybe_pageWithChildren));
    }

    const umbrellaVisualElement = store.umbrellaVisualElement.get();
    const umbrellaBoundsPx = umbrellaVisualElement.childAreaBoundsPx!;
    const desktopSizePx = store.desktopBoundsPx();
    const pageYScrollProp = store.perItem.getPageScrollYProp(store.history.currentPageVeid()!);
    const pageYScrollPx = pageYScrollProp * (umbrellaBoundsPx.h - desktopSizePx.h);

    const yOffsetPx = scrollPropY * (childAreaBoundsPx.h - geometry.boundsPx.h);
    const xOffsetPx = scrollPropX * (childAreaBoundsPx.w - geometry.boundsPx.w);
    const dimensionsBl = ItemFns.calcSpatialDimensionsBl(movingItemInThisPage);
    const scale = pageContentScale(store, displayItem_pageWithChildren, parentPath, geometry, isEmbeddedInteractive, flags);
    const mouseDesktopPosPx = CursorEventState.getLatestDesktopPx(store);
    const popupTitleHeightMaybePx = geometry.boundsPx.h - geometry.viewportBoundsPx!.h;
    // TODO (MEDIUM): adjX is a hack, the calculations should be such that an adjustment here is not necessary.
    const adjX = flags & ArrangeItemFlags.IsTopRoot ? 0 : store.getCurrentDockWidthPx();
    const cellBoundsPx = {
      x: mouseDesktopPosPx.x - geometry.boundsPx.x - adjX + xOffsetPx,
      y: mouseDesktopPosPx.y - geometry.boundsPx.y - popupTitleHeightMaybePx + yOffsetPx + pageYScrollPx,
      w: dimensionsBl.w * LINE_HEIGHT_PX * scale,
      h: dimensionsBl.h * LINE_HEIGHT_PX * scale,
    };

    const clickOffsetProp = MouseActionState.getClickOffsetProp()!;
    cellBoundsPx.x -= clickOffsetProp.x * cellBoundsPx.w;
    cellBoundsPx.y -= clickOffsetProp.y * cellBoundsPx.h;
    const cellGeometry = ItemFns.calcGeometry_InCell(movingItemInThisPage, cellBoundsPx, false, !!(flags & ArrangeItemFlags.ParentIsPopup), false, false, false, false, false, false, store.smallScreenMode());
    childrenPaths.push(arrangeItemPath(
      store, pageWithChildrenVePath, ArrangeAlgorithm.Grid, movingItemInThisPage, actualMovingItemLinkItemMaybe, cellGeometry,
      ArrangeItemFlags.RenderChildrenAsFull | (parentIsPopup ? ArrangeItemFlags.ParentIsPopup : ArrangeItemFlags.None)));
  }

  pageRelationships.childrenPaths = childrenPaths;

  if (flags & ArrangeItemFlags.IsTopRoot) {
    const currentPopupSpec = store.history.currentPopupSpec();
    if (currentPopupSpec != null) {
      pageRelationships.popupPath = shouldArrangeSourceAnchoredPopup(store)
        ? arrangeSourceAnchoredPopupPath(store, displayItem_pageWithChildren, pageWithChildrenVePath, ArrangeAlgorithm.SingleCell, childAreaBoundsPx)
        : arrangeCellPopupPath(store);
    }
  }

  return { spec: pageSpec, relationships: pageRelationships };
}

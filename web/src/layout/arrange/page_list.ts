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

import { GRID_SIZE, LINE_HEIGHT_PX, LINK_TRIANGLE_SIZE_PX, LIST_PAGE_TOP_PADDING_PX, MIN_DETAILED_CHILD_SCALE, MIN_NON_ROOT_LIST_PAGE_SCALE, NATURAL_BLOCK_SIZE_PX, RESIZE_BOX_SIZE_PX } from "../../constants";
import { CursorEventState, MouseAction, MouseActionState } from "../../input/state";
import { groupMoveStackWindow, orderedGroupMoveItems } from "../../input/move_group";
import { PageFlags, itemCanExpandInLineItem } from "../../items/base/flags-item";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { Item } from "../../items/base/item";
import { isAttachmentsItem } from "../../items/base/attachments-item";
import { ItemFns } from "../../items/base/item-polymorphism";
import { isContainer } from "../../items/base/container-item";
import { asXSizableItem, isXSizableItem } from "../../items/base/x-sizeable-item";
import { asYSizableItem, isYSizableItem } from "../../items/base/y-sizeable-item";
import { isComposite } from "../../items/composite-item";
import { LinkFns, LinkItem, asLinkItem, isLink, StandInItem } from "../../items/link-item";
import { isWork } from "../../items/work-item";
import { ArrangeAlgorithm, PageFns, PageItem, isPage, type ListPageVisibleRow } from "../../items/page-item";
import { isQueryItem } from "../../items/query-item";
import { asTextItem, isText } from "../../items/text-item";
import { canOpenTextItem, virtualTextDocumentPage } from "../../items/text-document";
import { itemState } from "../../store/ItemState";
import { StoreContextModel } from "../../store/StoreProvider";
import { BoundingBox, Vector, cloneBoundingBox, zeroBoundingBoxTopLeft } from "../../util/geometry";
import { newOrdering } from "../../util/ordering";
import { VisualElementSignal } from "../../util/signals";
import { newUid } from "../../util/uid";
import { Hitbox, HitboxFlags, HitboxFns } from "../hitbox";
import { ItemGeometry } from "../item-geometry";
import { initiateLoadChildItemsMaybe } from "../load";
import { RelationshipToParent } from "../relationship-to-parent";
import { VesCache } from "../ves-cache";
import { isEmptyVeid, VeFns, Veid, VisualElementFlags, VisualElementPath, VisualElementRelationships, VisualElementSpec, type ListPageRowBand, type MoveSourceOutline } from "../visual-element";
import { ArrangeItemFlags, arrangeFlagIsRoot, arrangeItem, arrangeItemNoChildren, arrangeItemPath, arrangedItemIsInOverlaySelection, getCommonVisualElementFlags, pageIsPreview } from "./item";
import { arrangeCellPopupPath, arrangeSourceAnchoredPopupPath, shouldArrangeSourceAnchoredPopup } from "./popup";
import { getMovingTreeItemInParentMaybe, getVePropertiesForItem, previewChildIsDetailed, scaleGeometry, withMoveSourceGaps, standInMaybe } from "./util";
import { isImage } from "../../items/image-item";
import { isRating, RatingFns } from "../../items/rating-item";
import { DividerFns, isDivider } from "../../items/divider-item";
import { calcBoundsInCellFromSizeBl } from "../../items/base/item-common-fns";
import { isLinkInTrash } from "../../items/trash-link";


const MIN_RENDERED_NESTED_LIST_WIDTH_PX = 30;

interface ListPageArrangedRow {
  rowIdx: number;
  band: ListPageRowBand;
  displayRowIdx: number;
  childPath: VisualElementPath;
  displayItem: Item;
  linkItemMaybe: StandInItem | null;
  childVeid: Veid;
  indentBl: number;
  rowWidthBl: number;
  blockSizePx: { w: number, h: number };
  isHighlighted: boolean;
  expandable: boolean;
}

/**
 * A row is in the band its page's child is pinned to: the row's own item, or for the rows of an expanded container,
 * the page's child they are under. Only that child is consulted. The pin of a linked to item places it in its own
 * parent, not in the pages that link to it, and the pins of the children of an expanded container are in that
 * container, not this page.
 */
function listPageRowBandForVisibleRow(row: ListPageVisibleRow): ListPageRowBand {
  const pageChildId = row.depth == 0 ? row.treeItemId : row.ancestorIds[0];
  return itemState.get(pageChildId)?.pinnedTo ?? "middle";
}

function listPageBandContentHeightPx(rowCount: number, rowHeightPx: number): number {
  return rowCount > 0
    ? LIST_PAGE_TOP_PADDING_PX * (rowHeightPx / LINE_HEIGHT_PX) + rowCount * rowHeightPx
    : 0;
}


export function arrange_list_page(
  store: StoreContextModel,
  parentPath: VisualElementPath,
  displayItem_pageWithChildren: PageItem,
  linkItemMaybe_pageWithChildren: StandInItem | null,
  actualLinkItemMaybe_pageWithChildren: StandInItem | null,
  geometry: ItemGeometry,
  flags: ArrangeItemFlags): { spec: VisualElementSpec, relationships: VisualElementRelationships } {

  if (flags & ArrangeItemFlags.IsDockRoot) {
    return arrange_dock_list_page(store, parentPath, displayItem_pageWithChildren, linkItemMaybe_pageWithChildren, actualLinkItemMaybe_pageWithChildren, geometry, flags);
  }

  const pageWithChildrenVeid = VeFns.veidFromItems(displayItem_pageWithChildren, linkItemMaybe_pageWithChildren ? linkItemMaybe_pageWithChildren : actualLinkItemMaybe_pageWithChildren);
  const pageWithChildrenVePath = VeFns.addVeidToPath(pageWithChildrenVeid, parentPath);
  const listPageActualVeid = VeFns.veidFromItems(displayItem_pageWithChildren, actualLinkItemMaybe_pageWithChildren);
  const currentPopupSpec = store.history.currentPopupSpec();
  const isBackgroundRenderOfPopupPage =
    currentPopupSpec != null &&
    !(flags & ArrangeItemFlags.IsPopupRoot) &&
    VeFns.compareVeids(currentPopupSpec.actualVeid, listPageActualVeid) == 0;

  const focusVeid = VeFns.veidFromPath(store.history.getFocusPath());
  const focusPath = store.history.getFocusPath();
  const pages = store.topTitledPages.get();
  const activeMovingVeid = activeMovingActualVeidMaybe();
  const activeMovingChildId = activeMovingVeid
    ? activeMovingVeid.linkIdMaybe ?? activeMovingVeid.itemId
    : null;
  const visibleRows = PageFns.getListPageVisibleRows(store, displayItem_pageWithChildren, pageWithChildrenVePath);
  const movingItemInThisPage = (() => {
    const activeMovingChildItem = activeMovingChildId
      ? itemState.get(activeMovingChildId)
      : null;
    if (activeMovingChildItem && visibleRows.some(row =>
      row.treeItemId == activeMovingChildItem.id || row.displayItem.id == activeMovingChildItem.id)) {
      return activeMovingChildItem;
    }
    if (activeMovingChildItem && activeMovingChildItem.parentId == displayItem_pageWithChildren.id) {
      return activeMovingChildItem;
    }
    return getMovingTreeItemInParentMaybe(displayItem_pageWithChildren.id);
  })();
  const movingItemsInThisPage = movingItemInThisPage ? orderedGroupMoveItems(movingItemInThisPage) : [];
  const movingIds = new Set(movingItemsInThisPage.map(item => item.id));
  const activeMovingOriginalOrdering = activeMovingChildId
    ? MouseActionState.getMoveRollback()?.find(entry => entry.id == activeMovingChildId)?.ordering ?? null
    : null;
  let selectedVeid = PageFns.resolveListPageSelectedItem(
    store,
    displayItem_pageWithChildren,
    store.perItem.getSelectedListPageItem(listPageActualVeid),
    movingItemInThisPage?.id ?? null,
    movingItemInThisPage && activeMovingOriginalOrdering
      ? new Uint8Array(activeMovingOriginalOrdering)
      : null,
    visibleRows,
  );
  if (activeMovingVeid && VeFns.compareVeids(selectedVeid, activeMovingVeid) == 0) {
    selectedVeid = PageFns.resolveListPageSelectedItem(
      store,
      displayItem_pageWithChildren,
      selectedVeid,
      activeMovingChildId,
      activeMovingOriginalOrdering ? new Uint8Array(activeMovingOriginalOrdering) : null,
      visibleRows,
    );
  }
  let isFocusPage = false;
  let pageIdx = -1;
  for (let i = 0; i < pages.length; ++i) {
    const veid = VeFns.veidFromPath(pages[i]);
    if (veid.itemId == pageWithChildrenVeid.itemId && veid.linkIdMaybe == pageWithChildrenVeid.linkIdMaybe) {
      pageIdx = i;
      if (veid.itemId == focusVeid.itemId && veid.linkIdMaybe == focusVeid.linkIdMaybe) {
        isFocusPage = true;
      }
    }
  }

  let focusedChildItemMaybe = null;
  if (store.history.currentPopupSpec() == null &&
    !isEmptyVeid(selectedVeid)) {
    const selectedItem = itemState.get(selectedVeid.itemId);
    if (selectedItem && isPage(selectedItem) && VeFns.itemIdFromPath(focusPath) === selectedVeid.itemId) {
      focusedChildItemMaybe = selectedItem;
    }
  }

  if (!focusedChildItemMaybe && store.history.currentPopupSpec() == null && pageIdx >= 0) {
    for (let i = 0; i < pages.length; ++i) {
      const veid = VeFns.veidFromPath(pages[i]);
      if (veid.itemId == focusVeid.itemId && veid.linkIdMaybe == focusVeid.linkIdMaybe) {
        if (i == pageIdx + 1) {
          focusedChildItemMaybe = itemState.get(focusVeid.itemId);
        }
      }
    }
  }

  const hitboxes = geometry.hitboxes;

  const isPopupRoot = !!(flags & ArrangeItemFlags.IsPopupRoot);
  const parentIsPopup = !!(flags & ArrangeItemFlags.ParentIsPopup);
  const insidePopup = isPopupRoot || parentIsPopup;
  const isNestedListPage = !!(flags & ArrangeItemFlags.IsListPageMainRoot);

  const isEmbeddedInteractive =
    !!(displayItem_pageWithChildren.flags & PageFlags.EmbeddedInteractive) &&
    (VeFns.pathDepth(parentPath) >= 2) &&
    !(flags & ArrangeItemFlags.IsTopRoot) &&
    !(flags & ArrangeItemFlags.IsPopupRoot) &&
    !(flags & ArrangeItemFlags.IsListPageMainRoot);

  // As for a top titled page, an embedded list page with keyboard focus shows that by its selected row.
  if (isEmbeddedInteractive && focusPath == pageWithChildrenVePath) {
    isFocusPage = true;
  }

  const isPreview = pageIsPreview(displayItem_pageWithChildren, parentPath, flags);

  const isFull = geometry.boundsPx.h == store.desktopMainAreaBoundsPx().h;
  const proportionalListScale = geometry.viewportBoundsPx!.w / store.desktopMainAreaBoundsPx().w;
  const listScale = (isFull || insidePopup)
    ? 1.0
    : isPreview
      ? proportionalListScale
      : Math.max(MIN_NON_ROOT_LIST_PAGE_SCALE, proportionalListScale);
  // Line items all draw their text at the same size, so (unlike spatial and document pages) the cutoff applies to all rows.
  const renderRowsAsOutline = isPreview && listScale < MIN_DETAILED_CHILD_SCALE;

  if (isFull) {
    VesCache.titles.pushTopTitledPage(pageWithChildrenVePath);
  }

  const listWidthBl = displayItem_pageWithChildren.listWidthGr / GRID_SIZE;

  // Mark page as selection-highlighted when included in overlay selection
  const isSelectionHighlighted = arrangedItemIsInOverlaySelection(
    store, VeFns.veidFromItems(displayItem_pageWithChildren, actualLinkItemMaybe_pageWithChildren), linkItemMaybe_pageWithChildren);

  // Snap the scaled list width so translucent/nested separators land on whole pixels.
  const configuredListWidthPx = Math.round(LINE_HEIGHT_PX * listWidthBl * listScale);
  const listWidthPx = Math.min(configuredListWidthPx, geometry.viewportBoundsPx!.w);
  const renderedListWidthBl = listWidthPx / (LINE_HEIGHT_PX * listScale);

  let resizeBoundsPx = {
    x: listWidthPx - RESIZE_BOX_SIZE_PX,
    y: 0,
    w: RESIZE_BOX_SIZE_PX,
    h: geometry.viewportBoundsPx!.h
  }
  // Add horizontal resize for root pages, popup pages, and nested list pages
  if (isFull || insidePopup || isNestedListPage) {
    hitboxes.push(HitboxFns.create(HitboxFlags.HorizontalResize, resizeBoundsPx));
  }

  let movingItem = null;
  movingItem = movingItemInThisPage;
  const shouldArrangeListContents = geometry.viewportBoundsPx!.w >= MIN_RENDERED_NESTED_LIST_WIDTH_PX;

  const listViewportBoundsPx = cloneBoundingBox(geometry.viewportBoundsPx!)!;
  listViewportBoundsPx.w = listWidthPx;
  const listChildAreaBoundsPx = cloneBoundingBox(listViewportBoundsPx)!;
  const blockSizePx = {
    w: LINE_HEIGHT_PX * listScale,
    h: 0  // TODO (LOW): better to calculate this, but it's not needed for anything.
  };

  let listChildPaths: Array<VisualElementPath> = [];
  let arrangedRows: Array<ListPageArrangedRow> = [];
  const moveSourceOutlines: Array<MoveSourceOutline> = [];
  let topPinnedHeightPx = 0;
  let bottomPinnedHeightPx = 0;
  let topPinnedContentHeightPx = 0;
  let bottomPinnedContentHeightPx = 0;

  if (shouldArrangeListContents) {
    const rowCounts: Record<ListPageRowBand, number> = {
      top: 0,
      middle: 0,
      bottom: 0,
    };
    const hiddenBranchIds = new Set<string>();

    const rowIsMoving = (row: ListPageVisibleRow) => movingItemInThisPage != null &&
      (movingIds.has(row.treeItemId) ||
        row.displayItem.id == movingItemInThisPage.id ||
        row.ancestorIds.some(id => movingIds.has(id)));
    const slots = withMoveSourceGaps(
      displayItem_pageWithChildren.id,
      visibleRows.map((row, idx) => ({ row, idx })).filter(({ row }) => !rowIsMoving(row)),
      ({ row }) => row.treeItemId);

    for (const slot of slots) {
      if (slot.item == null) {
        // The row of an item being moved, kept empty as it was when the move started.
        const startRow = MouseActionState.getMoveSourceSlots()?.listRows?.find(row => row.treeItemId == slot.gapId);
        const gapItem = itemState.get(slot.gapId);
        if (startRow == null || gapItem == null) { continue; }
        const band = listPageRowBandForVisibleRow(startRow);
        const blockSizePx = { w: LINE_HEIGHT_PX * listScale, h: LINE_HEIGHT_PX * listScale };
        const indentBl = Math.min(startRow.depth, Math.max(0, renderedListWidthBl - 1));
        const geometry = ItemFns.calcGeometry_ListItem(
          getVePropertiesForItem(store, gapItem).displayItem, blockSizePx, rowCounts[band], indentBl,
          Math.max(1, renderedListWidthBl - indentBl), insidePopup, false, false, false);
        rowCounts[band] += 1;
        moveSourceOutlines.push({ boundsPx: geometry.boundsPx, listPageRowBand: band, slotIndex: null });
        continue;
      }
      const { row, idx } = slot.item;
      if (row.ancestorIds.some(id => hiddenBranchIds.has(id))) {
        continue;
      }

      const childItem = itemState.get(row.treeItemId);
      if (!childItem) {
        console.warn("Skipping missing child item while arranging list page.", {
          pageId: displayItem_pageWithChildren.id,
          childId: row.treeItemId,
        });
        continue;
      }
      const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, childItem);
      const childVeid = VeFns.veidFromItems(displayItem, linkItemMaybe);
      const childPath = VeFns.addVeidToPath(childVeid, pageWithChildrenVePath);

      const trashLink = linkItemMaybe && isLinkInTrash(linkItemMaybe, store.user.getUserMaybe()?.trashPageId);
      const expandable = !trashLink && isContainer(displayItem) && itemCanExpandInLineItem(displayItem);
      if (!trashLink && (isComposite(displayItem) || (expandable && store.perVe.getIsExpanded(childPath)))) {
        initiateLoadChildItemsMaybe(store, childVeid);
      }

      // Optional date filter via link override (client-only)
      if (row.depth == 0 && linkItemMaybe_pageWithChildren?.filterDate) {
        const d = new Date(childItem.dateTime * 1000);
        const f = linkItemMaybe_pageWithChildren.filterDate;
        if (d.getFullYear() !== f.year || (d.getMonth() + 1) !== f.month || d.getDate() !== f.day) {
          hiddenBranchIds.add(row.treeItemId);
          hiddenBranchIds.add(displayItem.id);
          continue;
        }
      }

      const band = listPageRowBandForVisibleRow(row);
      const displayRowIdx = rowCounts[band];
      rowCounts[band] += 1;
      const blockSizePx = { w: LINE_HEIGHT_PX * listScale, h: LINE_HEIGHT_PX * listScale };
      const indentBl = Math.min(row.depth, Math.max(0, renderedListWidthBl - 1));
      const rowWidthBl = Math.max(1, renderedListWidthBl - indentBl);
      const highlightedPath = store.find.highlightedPath.get();
      const isHighlighted = highlightedPath !== null && highlightedPath === childPath;

      arrangedRows.push({
        rowIdx: idx,
        band,
        displayRowIdx,
        childPath,
        displayItem,
        linkItemMaybe,
        childVeid,
        indentBl,
        rowWidthBl,
        blockSizePx,
        isHighlighted,
        expandable,
      });
    }

    const rowHeightPx = LINE_HEIGHT_PX * listScale;
    topPinnedContentHeightPx = listPageBandContentHeightPx(rowCounts.top, rowHeightPx);
    bottomPinnedContentHeightPx = listPageBandContentHeightPx(rowCounts.bottom, rowHeightPx);
    // Each band takes at most a third of the page and scrolls beyond that, so the list always keeps a third.
    const maxPinnedHeightPx = Math.floor(geometry.viewportBoundsPx!.h / 3);
    // While an item is moved, an empty band is a strip one row high to drop it on, to pin it. This is from the start of
    // the move, not once it is over the page, so the rows don't jump under the pointer as it arrives. Strips drawn
    // over the list instead would hide the position above its first row. Only in pages that are worked in: a strip
    // in every miniature list page on a desktop would make them all jump at the start of any move.
    const dropStripHeightPx =
      store.anItemIsMoving.get() && PageFns.listPageAcceptsPins(store, displayItem_pageWithChildren) &&
        (isEmbeddedInteractive ||
          (flags & (ArrangeItemFlags.IsTopRoot | ArrangeItemFlags.IsPopupRoot | ArrangeItemFlags.IsListPageMainRoot)))
        ? Math.min(rowHeightPx, maxPinnedHeightPx)
        : 0;
    topPinnedHeightPx = rowCounts.top > 0 ? Math.min(topPinnedContentHeightPx, maxPinnedHeightPx) : dropStripHeightPx;
    bottomPinnedHeightPx =
      rowCounts.bottom > 0 ? Math.min(bottomPinnedContentHeightPx, maxPinnedHeightPx) : dropStripHeightPx;
    listViewportBoundsPx.y = topPinnedHeightPx;
    listViewportBoundsPx.h = Math.max(0, geometry.viewportBoundsPx!.h - topPinnedHeightPx - bottomPinnedHeightPx);
    listChildAreaBoundsPx.y = 0;
    listChildAreaBoundsPx.h = Math.max(
      listPageBandContentHeightPx(rowCounts.middle, rowHeightPx),
      listViewportBoundsPx.h,
    );
  } else {
    listViewportBoundsPx.y = 0;
    listViewportBoundsPx.h = geometry.viewportBoundsPx!.h;
    listChildAreaBoundsPx.y = 0;
    listChildAreaBoundsPx.h = geometry.viewportBoundsPx!.h;
  }

  const pageSpec: VisualElementSpec = {
    displayItem: displayItem_pageWithChildren,
    linkItemMaybe: linkItemMaybe_pageWithChildren,
    actualLinkItemMaybe: actualLinkItemMaybe_pageWithChildren,
    flags: VisualElementFlags.Detailed | VisualElementFlags.ShowChildren |
      getCommonVisualElementFlags(flags) |
      (isEmbeddedInteractive ? VisualElementFlags.EmbeddedInteractiveRoot : VisualElementFlags.None) |
      (flags & ArrangeItemFlags.IsPopupRoot && store.history.getFocusItem().id == pageWithChildrenVeid.itemId ? VisualElementFlags.HasToolbarFocus : VisualElementFlags.None) |
      (isSelectionHighlighted ? VisualElementFlags.SelectionHighlighted : VisualElementFlags.None),
    _arrangeFlags_useForPartialRearrangeOnly: flags,
    boundsPx: geometry.boundsPx,
    viewportBoundsPx: geometry.viewportBoundsPx!,
    childAreaBoundsPx: zeroBoundingBoxTopLeft(geometry.viewportBoundsPx!),
    listViewportBoundsPx,
    listChildAreaBoundsPx,
    listPagePinnedTopHeightPx: topPinnedHeightPx,
    listPagePinnedBottomHeightPx: bottomPinnedHeightPx,
    listPagePinnedTopContentHeightPx: topPinnedContentHeightPx,
    listPagePinnedBottomContentHeightPx: bottomPinnedContentHeightPx,
    blockSizePx,
    hitboxes,
    moveSourceOutlines,
    parentPath,
  };

  const pageRelationships: VisualElementRelationships = {
    focusedChildItemMaybe,
  };

  if (shouldArrangeListContents) {
    const overlaySelectedVeids = store.overlay.selectedVeids.get();
    for (const row of arrangedRows) {
      const listItemGeometry = ItemFns.calcGeometry_ListItem(
        row.displayItem,
        row.blockSizePx,
        row.displayRowIdx,
        row.indentBl,
        row.rowWidthBl,
        insidePopup,
        true,
        row.expandable,
        false,
      );
      if (row.linkItemMaybe != null) {
        listItemGeometry.hitboxes.push(HitboxFns.create(HitboxFlags.TriangleLinkSettings, {
          x: 0, y: 0, w: LINK_TRIANGLE_SIZE_PX + 2, h: LINK_TRIANGLE_SIZE_PX + 2,
        }));
      }

      const listItemVeSpec: VisualElementSpec = {
        displayItem: row.displayItem,
        linkItemMaybe: row.linkItemMaybe,
        actualLinkItemMaybe: row.linkItemMaybe,
        flags: VisualElementFlags.LineItem |
          (VeFns.compareVeids(selectedVeid, row.childVeid) == 0
            ? (isFocusPage ? VisualElementFlags.FocusPageSelected | VisualElementFlags.Selected : VisualElementFlags.Selected)
            : VisualElementFlags.None) |
          (row.isHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None) |
          (overlaySelectedVeids.some(veid => VeFns.compareVeids(veid, row.childVeid) == 0)
            ? VisualElementFlags.SelectionHighlighted
            : VisualElementFlags.None) |
          (renderRowsAsOutline ? VisualElementFlags.LineItemOutline : VisualElementFlags.None),
        _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
        boundsPx: listItemGeometry.boundsPx,
        hitboxes: listItemGeometry.hitboxes,
        parentPath: pageWithChildrenVePath,
        col: row.indentBl,
        row: row.rowIdx,
        blockSizePx: row.blockSizePx,
        listPageRowBand: row.band,
      };
      const listItemRelationships: VisualElementRelationships = {};
      VesCache.arrange.createOrRecycleVisualElementSignal(listItemVeSpec, listItemRelationships, row.childPath);
      listChildPaths.push(row.childPath);
    }
  }

  // The moving item may be a visible row while being arranged elsewhere (e.g. moved into the selected page, which is
  // expanded in the list). That container draws it, so it must not also be drawn here.
  const activeElementPath = MouseActionState.getActiveElementPath();
  const movingItemIsArrangedHere = activeElementPath == null || VeFns.parentPath(activeElementPath) == pageWithChildrenVePath;
  if (movingItemInThisPage && movingItemIsArrangedHere && shouldArrangeListContents && !isBackgroundRenderOfPopupPage) {
    const mouseDesktopPosPx = CursorEventState.getLatestDesktopPx(store);
    const currentPageVe = VesCache.current.readNode(pageWithChildrenVePath);
    // The moving items are drawn over the page viewport (by MovingItemsOverlay, or outside the list bands), not in the
    // scrolled middle band, so neither the list scroll nor the pinned top band offset their position.
    const mousePosPx = (() => {
      if (currentPageVe != null) {
        const viewportBoundsPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, currentPageVe);
        return { x: mouseDesktopPosPx.x - viewportBoundsPx.x, y: mouseDesktopPosPx.y - viewportBoundsPx.y };
      }

      if (flags & ArrangeItemFlags.IsPopupRoot) {
        const adjX = flags & ArrangeItemFlags.IsTopRoot ? 0 : store.getCurrentDockWidthPx();
        return {
          x: mouseDesktopPosPx.x - geometry.viewportBoundsPx!.x - adjX,
          y: mouseDesktopPosPx.y - geometry.viewportBoundsPx!.y,
        };
      }

      const popupTitleHeightMaybePx = geometry.boundsPx.h - geometry.viewportBoundsPx!.h;
      // TODO (MEDIUM): adjX is a hack, the calculations should be such that an adjustment here is not necessary.
      const adjX = flags & ArrangeItemFlags.IsTopRoot ? 0 : store.getCurrentDockWidthPx();
      return {
        x: mouseDesktopPosPx.x - geometry.boundsPx.x - adjX,
        y: mouseDesktopPosPx.y - geometry.boundsPx.y - popupTitleHeightMaybePx,
      };
    })();

    listChildPaths.push(...arrangeMovingStack(
      store, pageWithChildrenVePath, movingItemsInThisPage, movingItemInThisPage, mousePosPx, listScale, insidePopup,
      ArrangeItemFlags.RenderChildrenAsFull |
      ArrangeItemFlags.IsMoving |
      (insidePopup ? ArrangeItemFlags.ParentIsPopup : ArrangeItemFlags.None)));
  }

  pageRelationships.childrenPaths = listChildPaths;

  if (!isEmptyVeid(selectedVeid)) {
    const boundsPx = {
      x: listWidthPx,
      y: 0,
      w: Math.max(0, geometry.viewportBoundsPx!.w - listWidthPx),
      h: geometry.viewportBoundsPx!.h
    };
    const selectedItem = itemState.get(selectedVeid.itemId)!;
    // Text items are shown as their (virtual, read-only) document page.
    const panelVeid = isText(selectedItem) && canOpenTextItem(asTextItem(selectedItem))
      ? { itemId: virtualTextDocumentPage(store, asTextItem(selectedItem)).id, linkIdMaybe: null }
      : selectedVeid;
    const selectedIsPage = isPage(itemState.get(panelVeid.itemId)!);
    const canShiftLeft = arrangeFlagIsRoot(flags) && isPage(selectedItem);
    if (boundsPx.w >= MIN_RENDERED_NESTED_LIST_WIDTH_PX) {
      pageRelationships.selectedPath = arrangeSelectedListItemPath(store, panelVeid, boundsPx, pageWithChildrenVePath, canShiftLeft, selectedIsPage, insidePopup, isPreview ? listScale : null, blockSizePx.w);
    }
  }

  if (flags & ArrangeItemFlags.IsTopRoot) {
    const currentPopupSpec = store.history.currentPopupSpec();
    if (currentPopupSpec != null) {
      pageRelationships.popupPath = shouldArrangeSourceAnchoredPopup(store)
        ? arrangeSourceAnchoredPopupPath(store, displayItem_pageWithChildren, pageWithChildrenVePath, ArrangeAlgorithm.List, pageSpec.childAreaBoundsPx!, geometry.viewportBoundsPx!)
        : arrangeCellPopupPath(store);
    }
  }

  return { spec: pageSpec, relationships: pageRelationships };
}


export const LIST_PAGE_MAIN_ITEM_LINK_ITEM = newUid();

/** The gap between the moving items stacked under the cursor, at scale 1, as between the items in the dock. */
export const MOVING_STACK_GAP_PX = LIST_PAGE_TOP_PADDING_PX;

/**
 * Arrange the items moving in list page pagePath (orderedItems, from orderedGroupMoveItems) stacked in the order a drop
 * inserts them, with activeItem under the cursor at mousePosPx (relative to the page viewport) where it was grabbed.
 * Each is drawn at its spatial size, scaled by scale. At most GROUP_MOVE_STACK_MAX_ITEMS are drawn, and
 * MovingItemsOverlay badges the stack with the count of the rest.
 */
function arrangeMovingStack(
  store: StoreContextModel,
  pagePath: VisualElementPath,
  orderedItems: Array<Item>,
  activeItem: Item,
  mousePosPx: Vector,
  scale: number,
  insidePopup: boolean,
  flags: ArrangeItemFlags,
): Array<VisualElementPath> {
  const stack = groupMoveStackWindow(orderedItems, activeItem.id);
  const sizesPx = stack.items.map(item => {
    const dimensionsBl = ItemFns.calcSpatialDimensionsBl(item);
    return { w: dimensionsBl.w * LINE_HEIGHT_PX * scale, h: dimensionsBl.h * LINE_HEIGHT_PX * scale };
  });
  const clickOffsetProp = MouseActionState.getClickOffsetProp() ?? { x: 0, y: 0 };
  const activeSizePx = sizesPx[stack.activeIndex];
  const gapPx = MOVING_STACK_GAP_PX * scale;
  const xPx = mousePosPx.x - clickOffsetProp.x * activeSizePx.w;
  let yPx = mousePosPx.y - clickOffsetProp.y * activeSizePx.h -
    sizesPx.slice(0, stack.activeIndex).reduce((heightPx, sizePx) => heightPx + sizePx.h + gapPx, 0);

  const paths: Array<VisualElementPath> = [];
  for (let i = 0; i < stack.items.length; ++i) {
    const item = stack.items[i];
    const cellBoundsPx = { x: xPx, y: yPx, w: sizesPx[i].w, h: sizesPx[i].h };
    yPx += sizesPx[i].h + gapPx;
    const cellGeometry = ItemFns.calcGeometry_InCell(item, cellBoundsPx, false, insidePopup, false, false, false, false, false, false, store.smallScreenMode());
    paths.push(arrangeItemPath(
      store, pagePath, ArrangeAlgorithm.Grid, item, standInMaybe(item), cellGeometry, flags));
  }
  return paths;
}


/**
 * The moving element's actual veid, read from the active path. Arrange must not resolve the active
 * visual element: while a moved item's new visual element is not arranged yet, resolution falls back
 * to its previous one (e.g. the table cell it was dragged from) and rewrites the active path to it.
 */
function activeMovingActualVeidMaybe(): Veid | null {
  if (!MouseActionState.isAction(MouseAction.Moving)) { return null; }
  const activeElementPath = MouseActionState.getActiveElementPath();
  if (activeElementPath == null) { return null; }
  const veid = VeFns.veidFromPath(activeElementPath);
  return {
    itemId: veid.itemId,
    linkIdMaybe: veid.linkIdMaybe == LIST_PAGE_MAIN_ITEM_LINK_ITEM ? null : veid.linkIdMaybe,
  };
}

/**
 * Arranges the selected item of a list page, in the area to the right of the list. If previewScale is set, the list
 * page is a non-interactive preview drawn at that scale, and the selected item is drawn as a miniature of how it is
 * shown at full size. listBlockSizePx is the block size of the list, which is used for the attachments of a selected
 * page (rendered as a list page root).
 */
export function arrangeSelectedListItem(
  store: StoreContextModel,
  veid: Veid,
  boundsPx: BoundingBox,
  currentPath: VisualElementPath,
  canShiftLeft: boolean,
  renderAsListPageRoot: boolean,
  insidePopup: boolean,
  previewScale: number | null,
  listBlockSizePx: number): VisualElementSignal | null {

  const item = itemState.get(veid.itemId);
  if (!item) {
    return null;
  }
  const actualLinkItemMaybe = veid.linkIdMaybe == null ? null : itemState.get(veid.linkIdMaybe);
  // Selected through a link, or a work item drawn as its answer (veid.itemId), which the main item link then shows.
  if (veid.linkIdMaybe != null && (!actualLinkItemMaybe || !(isLink(actualLinkItemMaybe) || isWork(actualLinkItemMaybe)))) {
    return null;
  }
  const treeItem = VeFns.treeItemFromVeid(veid);
  if (!treeItem) {
    return null;
  }

  // A preview is laid out at full size (relative to the area origin), then scaled.
  const layoutBoundsPx = previewScale == null
    ? boundsPx
    : { x: 0, y: 0, w: boundsPx.w / previewScale, h: boundsPx.h / previewScale };
  const paddedBoundsPx = {
    x: layoutBoundsPx.x + LINE_HEIGHT_PX,
    y: layoutBoundsPx.y + LINE_HEIGHT_PX,
    w: layoutBoundsPx.w - 2 * LINE_HEIGHT_PX,
    h: layoutBoundsPx.h - 2 * LINE_HEIGHT_PX,
  };

  if (boundsPx.w < MIN_RENDERED_NESTED_LIST_WIDTH_PX ||
    paddedBoundsPx.w < LINE_HEIGHT_PX / 2 ||
    paddedBoundsPx.h < LINE_HEIGHT_PX / 2) {
    return null;
  }

  let li = LinkFns.create(item.ownerId, treeItem.parentId, RelationshipToParent.Child, veid.itemId, newOrdering());
  li.id = LIST_PAGE_MAIN_ITEM_LINK_ITEM;
  li.creationDate = 0;
  li.lastModifiedDate = 0;
  li.dateTime = 0;
  if (actualLinkItemMaybe != null) {
    // A link, or a work item drawn as its answer, may be sized differently to the item it shows, and its size takes
    // precedence.
    const actualLink = actualLinkItemMaybe as StandInItem;
    li.spatialWidthGr = actualLink.spatialWidthGr;
    li.spatialHeightGr = actualLink.spatialHeightGr;
    li.aspectOverride = actualLink.aspectOverride ?? null;
  } else {
    if (isXSizableItem(item)) { li.spatialWidthGr = asXSizableItem(item).spatialWidthGr; }
    if (isYSizableItem(item)) { li.spatialHeightGr = asYSizableItem(item).spatialHeightGr; }
  }
  li.spatialPositionGr = { x: 0.0, y: 0.0 };


  let cellGeometry: ItemGeometry;

  if (isPage(item) || isQueryItem(item)) {
    let hitboxes: Array<Hitbox> = [];
    if (isPage(item) && canShiftLeft) {
      hitboxes = [
        HitboxFns.create(HitboxFlags.ShiftLeft, { x: 0, y: 0, h: boundsPx.h, w: RESIZE_BOX_SIZE_PX }),
      ];
    }
    const rendersAsTranslucentPage = isPage(item) && !renderAsListPageRoot;
    if (rendersAsTranslucentPage) {
      const popupClickBoundsPx = insidePopup
        ? zeroBoundingBoxTopLeft(boundsPx)
        : {
          x: boundsPx.w / 3.0,
          y: boundsPx.h / 3.0,
          w: boundsPx.w / 3.0,
          h: boundsPx.h / 3.0,
        };
      hitboxes.push(HitboxFns.create(HitboxFlags.ShowPointer, popupClickBoundsPx));
      hitboxes.push(HitboxFns.create(HitboxFlags.OpenPopup, popupClickBoundsPx));
    }
    cellGeometry = {
      boundsPx: boundsPx,
      hitboxes,
      viewportBoundsPx: boundsPx,
      // For a preview, the page's contents are no larger than in the (scaled) list page.
      blockSizePx: previewScale == null
        ? NATURAL_BLOCK_SIZE_PX
        : { w: NATURAL_BLOCK_SIZE_PX.w * previewScale, h: NATURAL_BLOCK_SIZE_PX.h * previewScale },
      attachmentBlockSizePx: renderAsListPageRoot ? listBlockSizePx : undefined,
    };
  } else {
    // A rating has nothing more to show when large, so is drawn at its natural size rather than filling the area.
    const cellBoundsPx = isRating(item)
      ? calcBoundsInCellFromSizeBl(RatingFns.calcSpatialDimensionsBl(RatingFns.asRatingMeasurable(item)), paddedBoundsPx)
      : paddedBoundsPx;
    cellGeometry = isDivider(item)
      ? DividerFns.calcGeometry_AcrossArea(paddedBoundsPx)
      : ItemFns.calcGeometry_InCell(li, cellBoundsPx, canShiftLeft, false, false, false, false, false, false, false, store.smallScreenMode());
    if (previewScale != null) {
      cellGeometry = scaleGeometry(cellGeometry, boundsPx, previewScale);
    }
    if (previewScale == null && isAttachmentsItem(item) && !isContainer(item) && itemCanEdit(item)) {
      // In the selected-item panel, the whole item body accepts attachments. Keep the
      // bottom strip for attaching to a new composite, where the item has one.
      const compositeStrip = cellGeometry.hitboxes.find(hitbox => hitbox.type & HitboxFlags.AttachComposite);
      const attachHeightPx = compositeStrip?.boundsPx.y ?? cellGeometry.boundsPx.h;
      if (attachHeightPx > 0) {
        cellGeometry.hitboxes.unshift(HitboxFns.create(HitboxFlags.Attach, {
          x: 0, y: 0, w: cellGeometry.boundsPx.w, h: attachHeightPx,
        }));
      }
    }
  }

  const flags =
    (renderAsListPageRoot ? ArrangeItemFlags.IsListPageMainRoot : ArrangeItemFlags.None) |
    (insidePopup ? ArrangeItemFlags.ParentIsPopup : ArrangeItemFlags.None) |
    (previewScale != null && isPage(item) ? ArrangeItemFlags.IsPreview : ArrangeItemFlags.None);

  // As for the children of spatial and document pages, a preview of an item too small for its text to be legible is
  // drawn as an outline. Images remain recognizable when small, so are not subject to this.
  if (previewScale != null && !isPage(item) && !isImage(item) && !previewChildIsDetailed(item, previewScale)) {
    const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, li);
    return arrangeItemNoChildren(
      store, currentPath, displayItem, linkItemMaybe, actualLinkItemMaybe as LinkItem | null, cellGeometry,
      flags | ArrangeItemFlags.RenderAsOutline);
  }

  const result = arrangeItem(
    store, currentPath, ArrangeAlgorithm.List, li, actualLinkItemMaybe as LinkItem | null, cellGeometry,
    flags | ArrangeItemFlags.RenderChildrenAsFull);
  return result;
}

export function arrangeSelectedListItemPath(
  store: StoreContextModel,
  veid: Veid,
  boundsPx: BoundingBox,
  currentPath: VisualElementPath,
  canShiftLeft: boolean,
  renderAsListPageRoot: boolean,
  insidePopup: boolean,
  previewScale: number | null,
  listBlockSizePx: number): VisualElementPath | null {

  const selectedVes = arrangeSelectedListItem(store, veid, boundsPx, currentPath, canShiftLeft, renderAsListPageRoot, insidePopup, previewScale, listBlockSizePx);
  return selectedVes ? VeFns.veToPath(selectedVes.get()) : null;
}


export function arrange_dock_list_page(
  store: StoreContextModel,
  parentPath: VisualElementPath,
  displayItem_pageWithChildren: PageItem,
  linkItemMaybe_pageWithChildren: StandInItem | null,
  actualLinkItemMaybe_pageWithChildren: StandInItem | null,
  geometry: ItemGeometry,
  flags: ArrangeItemFlags): { spec: VisualElementSpec, relationships: VisualElementRelationships } {

  const pageWithChildrenVeid = VeFns.veidFromItems(displayItem_pageWithChildren, linkItemMaybe_pageWithChildren);
  const pageWithChildrenVePath = VeFns.addVeidToPath(pageWithChildrenVeid, parentPath);

  const hitboxes = geometry.hitboxes;
  const isSelectionHighlighted = arrangedItemIsInOverlaySelection(
    store, VeFns.veidFromItems(displayItem_pageWithChildren, actualLinkItemMaybe_pageWithChildren), linkItemMaybe_pageWithChildren);

  const pageSpec: VisualElementSpec = {
    displayItem: displayItem_pageWithChildren,
    linkItemMaybe: linkItemMaybe_pageWithChildren,
    actualLinkItemMaybe: actualLinkItemMaybe_pageWithChildren,
    flags: VisualElementFlags.Detailed | VisualElementFlags.ShowChildren |
      getCommonVisualElementFlags(flags) |
      VisualElementFlags.EmbeddedInteractiveRoot |
      (isSelectionHighlighted ? VisualElementFlags.SelectionHighlighted : VisualElementFlags.None),
    _arrangeFlags_useForPartialRearrangeOnly: flags,
    boundsPx: geometry.boundsPx,
    viewportBoundsPx: geometry.viewportBoundsPx!,
    childAreaBoundsPx: zeroBoundingBoxTopLeft(geometry.viewportBoundsPx!),
    listViewportBoundsPx: geometry.viewportBoundsPx!,
    listChildAreaBoundsPx: zeroBoundingBoxTopLeft(geometry.viewportBoundsPx!),
    hitboxes,
    parentPath,
  };

  const pageRelationships: VisualElementRelationships = {};
  const activeMovingVeid = activeMovingActualVeidMaybe();
  const activeMovingChildId = activeMovingVeid
    ? activeMovingVeid.linkIdMaybe ?? activeMovingVeid.itemId
    : null;
  const movingItemInThisPage = (() => {
    const activeMovingChildItem = activeMovingChildId
      ? itemState.get(activeMovingChildId)
      : null;
    if (activeMovingChildItem && activeMovingChildItem.parentId == displayItem_pageWithChildren.id) {
      return activeMovingChildItem;
    }
    return getMovingTreeItemInParentMaybe(displayItem_pageWithChildren.id);
  })();
  const movingItemsInThisPage = movingItemInThisPage ? orderedGroupMoveItems(movingItemInThisPage) : [];
  const movingIds = new Set(movingItemsInThisPage.map(item => item.id));

  let listChildPaths: Array<VisualElementPath> = [];
  let skippedCount = 0;
  for (let idx = 0; idx < displayItem_pageWithChildren.computed_children.length; ++idx) {
    const childId = displayItem_pageWithChildren.computed_children[idx];
    const childItem = itemState.get(childId);
    if (!childItem) {
      console.warn("Skipping missing child item while arranging dock list page.", {
        pageId: displayItem_pageWithChildren.id,
        childId,
      });
      skippedCount += 1;
      continue;
    }
    const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, childItem);

    if (movingIds.has(childItem.id)) {
      skippedCount += 1;
      continue;
    }

    if (isComposite(displayItem)) {
      initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem, linkItemMaybe));
    }

    const blockSizePx = NATURAL_BLOCK_SIZE_PX;
    const widthBl = geometry.boundsPx.w / blockSizePx.w;
    const listItemGeometry = ItemFns.calcGeometry_ListItem(childItem, blockSizePx, idx - skippedCount, 0, widthBl, false, false, false, false);

    const childVeid = VeFns.veidFromItems(displayItem, linkItemMaybe);
    const childPath = VeFns.addVeidToPath(childVeid, pageWithChildrenVePath);

    const highlightedPath = store.find.highlightedPath.get();
    const isHighlighted = highlightedPath !== null && highlightedPath === childPath;
    const isSelectionHighlighted = arrangedItemIsInOverlaySelection(store, childVeid, linkItemMaybe);

    const listItemVeSpec: VisualElementSpec = {
      displayItem,
      linkItemMaybe,
      actualLinkItemMaybe: linkItemMaybe,
      flags: VisualElementFlags.LineItem |
        (isHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None) |
        (isSelectionHighlighted ? VisualElementFlags.SelectionHighlighted : VisualElementFlags.None),
      _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
      boundsPx: listItemGeometry.boundsPx,
      hitboxes: listItemGeometry.hitboxes,
      parentPath: pageWithChildrenVePath,
      col: 0,
      row: idx - skippedCount,
      blockSizePx,
    };
    const listItemRelationships: VisualElementRelationships = {};
    VesCache.arrange.createOrRecycleVisualElementSignal(listItemVeSpec, listItemRelationships, childPath);
    listChildPaths.push(childPath);
  }

  if (movingItemInThisPage) {
    const mouseDesktopPosPx = CursorEventState.getLatestDesktopPx(store);
    const titleHeightPx = geometry.boundsPx.h - geometry.viewportBoundsPx!.h;
    const mousePosPx = {
      x: mouseDesktopPosPx.x - geometry.boundsPx.x,
      y: mouseDesktopPosPx.y - geometry.boundsPx.y - titleHeightPx,
    };
    listChildPaths.push(...arrangeMovingStack(
      store, pageWithChildrenVePath, movingItemsInThisPage, movingItemInThisPage, mousePosPx, 1.0, false,
      ArrangeItemFlags.RenderChildrenAsFull |
      ArrangeItemFlags.IsMoving));
  }

  pageRelationships.childrenPaths = listChildPaths;

  return { spec: pageSpec, relationships: pageRelationships };
}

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

import { LINK_TRIANGLE_SIZE_PX, NATURAL_BLOCK_SIZE_PX, GRID_SIZE, PAGE_DOCUMENT_BOTTOM_PADDING_PX, PAGE_DOCUMENT_LEFT_MARGIN_BL, PAGE_DOCUMENT_RIGHT_MARGIN_BL, PAGE_DOCUMENT_TOP_MARGIN_PX } from "../../constants";
import { orderedGroupMoveItems } from "../../input/move_group";
import { PageFlags } from "../../items/base/flags-item";
import { Item, Measurable } from "../../items/base/item";
import { ItemFns } from "../../items/base/item-polymorphism";
import { CompositeFns, asCompositeItem, isComposite } from "../../items/composite-item";
import { DividerFns, isDivider } from "../../items/divider-item";
import { isImage } from "../../items/image-item";
import { LinkItem, asLinkItem, isLink, StandInItem } from "../../items/link-item";
import { NoteFns, asNoteItem, isNote } from "../../items/note-item";
import { ArrangeAlgorithm, PageFns, PageItem, asPageItem, documentRowSideClickIsInert, isPage, pageUsesEmbeddedInteractiveMode } from "../../items/page-item";
import { asTableItem, isTable } from "../../items/table-item";
import { itemState } from "../../store/ItemState";
import { StoreContextModel } from "../../store/StoreProvider";
import { Dimensions, cloneBoundingBox, zeroBoundingBoxTopLeft } from "../../util/geometry";
import { compositeMoveOutHitboxBoundsPx, documentContentRightPx, DocumentMoveOutLane, documentMoveOutHandleBoxPx, documentPageCompositeMoveOutHitboxPx } from "../composite-move-out";
import { DOCUMENT_GAP_16PX_BL, DOCUMENT_PAGE_TITLE_GAP_BL, documentGapBetweenBl } from "../document-spacing";
import { HitboxFlags, HitboxFns } from "../hitbox";
import { ItemGeometry } from "../item-geometry";
import { assignFlowListItemNumbers } from "../list-numbering";
import { initiateLoadChildItemsMaybe } from "../load";
import { VesCache } from "../ves-cache";
import { VeFns, VisualElementFlags, VisualElementPath, VisualElementRelationships, VisualElementSpec, MoveSourceOutline } from "../visual-element";
import { ArrangeItemFlags, arrangeFlagIsRoot, arrangeItemNoChildrenPath, arrangeItemPath, arrangedItemIsInOverlaySelection, getCommonVisualElementFlags } from "./item";
import { arrangeMovingPile } from "./moving";
import { arrangeCellPopupPath, arrangeSourceAnchoredPopupPath, shouldArrangeSourceAnchoredPopup } from "./popup";
import { arrangeTable } from "./table";
import { arrangeComposite } from "./composite";
import { setNaturalAttachmentBlockSizePx } from "./attachments";
import { addContiguousStackedGapHitboxes, addContiguousStackedRowMarginHitboxes, getMovingTreeItemInParentMaybe, getVePropertiesForItem, moveSourceGapIds, previewChildIsDetailed, withMoveSourceGaps, standInMaybe } from "./util";
import { queryChatCompositeActivityLayoutPx } from "../../items/query-chat-activity-ui";
import { isLinkInTrash } from "../../items/trash-link";


export function arrange_document_page(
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

  const movingItemInThisPage = getMovingTreeItemInParentMaybe(displayItem_pageWithChildren.id);
  const movingItemsInThisPage = movingItemInThisPage ? orderedGroupMoveItems(movingItemInThisPage) : [];
  const movingIds = new Set(movingItemsInThisPage.map(item => item.id));

  // When printing, the current page is laid out at natural size independent of the window, and scaled to the sheet
  // in css. Popups aren't printed.
  const isPrintRoot = store.printMode.get() && !!(flags & ArrangeItemFlags.IsTopRoot);

  // As for spatial pages, the children of non-interactive (e.g. translucent) pages are previews.
  const renderChildrenAsPreview =
    !!(flags & ArrangeItemFlags.IsPreview) ||
    (!arrangeFlagIsRoot(flags) &&
      !(flags & ArrangeItemFlags.IsQueryWorkspaceRoot) &&
      !(displayItem_pageWithChildren.flags & PageFlags.EmbeddedInteractive));

  const totalMarginBl = PAGE_DOCUMENT_LEFT_MARGIN_BL + PAGE_DOCUMENT_RIGHT_MARGIN_BL;
  // The wider left margin accommodates editing affordances, which previews don't have, so they are centered.
  const leftMarginBl = renderChildrenAsPreview ? totalMarginBl / 2 : PAGE_DOCUMENT_LEFT_MARGIN_BL;
  const totalWidthBl = displayItem_pageWithChildren.docWidthBl + totalMarginBl;
  const requiredWidthPx = totalWidthBl * NATURAL_BLOCK_SIZE_PX.w;
  // A preview root is a miniature, so is drawn no larger than the block size of the page it is shown in.
  const maxScale = flags & ArrangeItemFlags.IsPreview ? geometry.blockSizePx.w / NATURAL_BLOCK_SIZE_PX.w : 1.0;
  let scale = geometry.boundsPx.w / requiredWidthPx;
  if (scale > maxScale) { scale = maxScale; }
  if (isPrintRoot) { scale = 1.0; }
  const blockSizePx = { w: NATURAL_BLOCK_SIZE_PX.w * scale, h: NATURAL_BLOCK_SIZE_PX.h * scale };
  const documentWidthPx = totalWidthBl * blockSizePx.w;

  const childrenPaths: Array<VisualElementPath> = [];
  const childArrangeData: Array<{
    childItem: Item,
    displayItem: Item,
    actualLinkItemMaybe: StandInItem | null,
    geometry: ItemGeometry,
    displayWidthBl: number,
    childItemIsEmbeddedInteractive: boolean,
  }> = [];
  const documentChildren: Array<{
    childItem: Item,
    displayItem: Item,
    linkItemMaybe: StandInItem | null,
    actualLinkItemMaybe: StandInItem | null,
    displayWidthBl: number,
    childItemIsEmbeddedInteractive: boolean,
    // Where an item being moved was, kept empty: see withMoveSourceGaps.
    isMoveSourceGap: boolean,
  }> = [];

  let topPx = PAGE_DOCUMENT_TOP_MARGIN_PX * scale;
  const slots = withMoveSourceGaps(
    displayItem_pageWithChildren.id,
    displayItem_pageWithChildren.computed_children.filter(id => !movingIds.has(id)),
    id => id);
  for (const slot of slots) {
    const childItem = itemState.get(slot.item ?? slot.gapId!);
    if (childItem == null) { continue; }
    const actualLinkItemMaybe = standInMaybe(childItem);

    const { displayItem: displayItem_childItem, linkItemMaybe: linkItemMaybe_childItem } = getVePropertiesForItem(store, childItem);

    const documentContentWidthBl = totalWidthBl - totalMarginBl;
    const displayWidthBl = documentChildDisplayWidthBl(displayItem_childItem, linkItemMaybe_childItem, documentContentWidthBl);
    documentChildren.push({
      childItem,
      displayItem: displayItem_childItem,
      linkItemMaybe: linkItemMaybe_childItem,
      actualLinkItemMaybe,
      displayWidthBl,
      childItemIsEmbeddedInteractive: isPage(childItem) && pageUsesEmbeddedInteractiveMode(asPageItem(childItem)),
      isMoveSourceGap: slot.item == null,
    });
  }

  if (PageFns.showDocumentTitleInDocument(displayItem_pageWithChildren)) {
    topPx += PageFns.calcDocumentTitleHeightBl(displayItem_pageWithChildren) * blockSizePx.h;
    if (documentChildren.length > 0) {
      topPx += DOCUMENT_PAGE_TITLE_GAP_BL * blockSizePx.h;
    }
  }

  let displayIdx = 0;
  const moveSourceOutlines: Array<MoveSourceOutline> = [];
  const advancePastChild = (idx: number, heightPx: number) => {
    topPx += heightPx;
    if (idx < documentChildren.length - 1) {
      topPx += documentGapBetweenBl(documentChildren[idx].displayItem, documentChildren[idx + 1].displayItem) * blockSizePx.h;
    }
  };
  for (let idx = 0; idx < documentChildren.length; ++idx) {
    const child = documentChildren[idx];
    const geometry = calcDocumentChildGeometry(
      store,
      displayItem_pageWithChildren,
      child.displayItem,
      child.linkItemMaybe,
      child.displayWidthBl,
      blockSizePx,
      leftMarginBl,
      topPx,
      store.smallScreenMode() && !isPrintRoot);
    if (child.isMoveSourceGap) {
      moveSourceOutlines.push({ boundsPx: geometry.boundsPx, listPageRowBand: null, slotIndex: null });
      advancePastChild(idx, geometry.boundsPx.h);
      continue;
    }
    if (isPage(child.displayItem) || isImage(child.displayItem)) {
      geometry.hitboxes.push(HitboxFns.create(HitboxFlags.Move, zeroBoundingBoxTopLeft(geometry.boundsPx)));
    }
    if (isDivider(child.displayItem)) {
      geometry.hitboxes = geometry.hitboxes.filter(hitbox => !(hitbox.type & HitboxFlags.Resize));
      geometry.hitboxes.push(HitboxFns.create(HitboxFlags.Move, zeroBoundingBoxTopLeft(geometry.boundsPx)));
    }
    alignDocumentMoveOutHitbox(geometry, child.displayItem, blockSizePx, displayItem_pageWithChildren.docWidthBl, leftMarginBl);
    setNaturalAttachmentBlockSizePx(store, child.childItem, geometry, blockSizePx.w, false);
    const documentChildGeometry: ItemGeometry = {
      ...geometry,
      row: displayIdx,
      col: 0,
    };
    displayIdx += 1;

    childArrangeData.push({
      childItem: child.childItem,
      displayItem: child.displayItem,
      actualLinkItemMaybe: child.actualLinkItemMaybe,
      geometry: documentChildGeometry,
      displayWidthBl: child.displayWidthBl,
      childItemIsEmbeddedInteractive: child.childItemIsEmbeddedInteractive,
    });

    advancePastChild(idx, geometry.boundsPx.h);
  }

  assignFlowListItemNumbers(childArrangeData.map(child => ({
    displayItem: child.displayItem,
    geometry: child.geometry,
  })));
  const childGeometries = childArrangeData.map(child => child.geometry);
  // Side hitboxes of inert rows still register hover (to show the move handle), but clicks on them do nothing.
  const inertSideClickRow = (idx: number) => documentRowSideClickIsInert(childArrangeData[idx].displayItem);
  addContiguousStackedRowMarginHitboxes(childGeometries, documentWidthPx, false, inertSideClickRow);
  addContiguousStackedGapHitboxes(childGeometries, documentWidthPx, false, inertSideClickRow);

  const renderChildrenAsFull =
    !!(flags & ArrangeItemFlags.RenderChildrenAsFull) ||
    !!(flags & ArrangeItemFlags.IsPopupRoot) ||
    arrangeFlagIsRoot(flags);
  for (const child of childArrangeData) {
    if (renderChildrenAsPreview) {
      childrenPaths.push(arrangeDocumentPreviewChildPath(
        store,
        pageWithChildrenVePath,
        child.childItem,
        child.actualLinkItemMaybe,
        child.geometry,
        child.displayWidthBl,
        scale,
        ArrangeItemFlags.InsideCompositeOrDoc |
        (flags & ArrangeItemFlags.IsMoving ? ArrangeItemFlags.IsMoving : ArrangeItemFlags.None)));
      continue;
    }
    childrenPaths.push(arrangeDocumentChildItemPath(
      store,
      pageWithChildrenVePath,
      child.childItem,
      child.actualLinkItemMaybe,
      child.geometry,
      child.displayWidthBl,
      documentContentRightPx(blockSizePx, displayItem_pageWithChildren.docWidthBl, leftMarginBl),
      (renderChildrenAsFull ? ArrangeItemFlags.RenderChildrenAsFull : ArrangeItemFlags.None) |
      ArrangeItemFlags.InsideCompositeOrDoc |
      (child.childItemIsEmbeddedInteractive ? ArrangeItemFlags.IsEmbeddedInteractiveRoot : ArrangeItemFlags.None) |
      (parentIsPopup ? ArrangeItemFlags.ParentIsPopup : ArrangeItemFlags.None)));
  }

  // Those moving from this page already have their gaps.
  const gapIds = moveSourceGapIds(displayItem_pageWithChildren.id);
  const movingItemsReservedHeightPx = movingItemsInThisPage
    .filter(item => !gapIds.has(item.id))
    .reduce((heightPx, item) =>
      heightPx + calcMovingItemReservedHeightPx(store, item, displayItem_pageWithChildren.docWidthBl, blockSizePx), 0);
  const childAreaBoundsPx = zeroBoundingBoxTopLeft(cloneBoundingBox(geometry.boundsPx)!);
  childAreaBoundsPx.w = documentWidthPx;
  childAreaBoundsPx.h = topPx + movingItemsReservedHeightPx + PAGE_DOCUMENT_BOTTOM_PADDING_PX;

  if (movingItemInThisPage) {
    const documentContentLeftPx = Math.max((geometry.viewportBoundsPx!.w - childAreaBoundsPx.w) / 2, 0);
    childrenPaths.push(...arrangeMovingPile(
      store, pageWithChildrenVePath, displayItem_pageWithChildren, linkItemMaybe_pageWithChildren,
      geometry, childAreaBoundsPx, movingItemsInThisPage, movingItemInThisPage, flags, scale, documentContentLeftPx));
  }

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
    moveSourceOutlines,
    parentPath,
  };

  const pageRelationships: VisualElementRelationships = {
    childrenPaths,
  };

  if ((flags & ArrangeItemFlags.IsTopRoot) && !isPrintRoot) {
    const currentPopupSpec = store.history.currentPopupSpec();
    if (currentPopupSpec != null) {
      pageRelationships.popupPath = shouldArrangeSourceAnchoredPopup(store)
        ? arrangeSourceAnchoredPopupPath(store, displayItem_pageWithChildren, pageWithChildrenVePath, ArrangeAlgorithm.Document, childAreaBoundsPx, geometry.viewportBoundsPx)
        : arrangeCellPopupPath(store);
    }
  }

  return { spec: pageSpec, relationships: pageRelationships };
}

function documentChildDisplayWidthBl(
  displayItem: Item,
  linkItemMaybe: StandInItem | null,
  documentContentWidthBl: number,
): number {
  if (!isTable(displayItem)) {
    return documentContentWidthBl;
  }

  const persistedWidthBl = (linkItemMaybe?.spatialWidthGr ?? asTableItem(displayItem).spatialWidthGr) / GRID_SIZE;
  return Math.max(1, Math.min(persistedWidthBl, documentContentWidthBl));
}

function documentChildMeasurableForGeometry(
  displayItem: Item,
  linkItemMaybe: StandInItem | null,
  displayWidthBl: number,
): Measurable {
  if (isDivider(displayItem)) {
    if (linkItemMaybe != null) {
      const clonedLink: StandInItem = {
        ...linkItemMaybe,
        spatialHeightGr: GRID_SIZE,
      };
      return clonedLink;
    }
    const clonedDivider = DividerFns.asDividerMeasurable(ItemFns.cloneMeasurableFields(displayItem));
    clonedDivider.spatialHeightGr = GRID_SIZE;
    return clonedDivider;
  }

  if (!isTable(displayItem)) {
    if (isComposite(displayItem)) {
      const clonedComposite = CompositeFns.asCompositeMeasurable(ItemFns.cloneMeasurableFields(displayItem));
      clonedComposite.spatialWidthGr = displayWidthBl * GRID_SIZE;
      return clonedComposite;
    }
    return linkItemMaybe ? linkItemMaybe : displayItem;
  }

  const spatialWidthGr = displayWidthBl * GRID_SIZE;
  if (linkItemMaybe != null) {
    const clonedLink: StandInItem = {
      ...linkItemMaybe,
      spatialWidthGr,
    };
    return clonedLink;
  }

  const clonedTable = asTableItem(ItemFns.cloneMeasurableFields(asTableItem(displayItem)));
  clonedTable.spatialWidthGr = spatialWidthGr;
  return clonedTable;
}

function calcDocumentChildGeometry(
  store: StoreContextModel,
  page: PageItem,
  displayItem: Item,
  linkItemMaybe: StandInItem | null,
  displayWidthBl: number,
  blockSizePx: Dimensions,
  leftMarginBl: number,
  topPx: number,
  smallScreenMode: boolean,
): ItemGeometry {
  if (isNote(displayItem)) {
    const geometry = NoteFns.calcGeometry_InDocument(asNoteItem(displayItem), blockSizePx, displayWidthBl, leftMarginBl, topPx);
    if (linkItemMaybe != null) {
      geometry.hitboxes.push(HitboxFns.create(HitboxFlags.TriangleLinkSettings, {
        x: 0,
        y: 0,
        w: LINK_TRIANGLE_SIZE_PX + 2,
        h: LINK_TRIANGLE_SIZE_PX + 2,
      }));
    }
    return geometry;
  }

  if (isComposite(displayItem)) {
    const compositeIsCollapsed = store.perItem.getCompositeIsCollapsed(VeFns.veidFromItems(displayItem, linkItemMaybe));
    const extraHeightPx = queryChatCompositeActivityLayoutPx(store, page, displayItem.id, compositeIsCollapsed);
    return CompositeFns.calcGeometry_InDocument(asCompositeItem(displayItem), blockSizePx, displayWidthBl, leftMarginBl, topPx, compositeIsCollapsed, extraHeightPx);
  }

  return ItemFns.calcGeometry_InComposite(
    documentChildMeasurableForGeometry(displayItem, linkItemMaybe, displayWidthBl),
    blockSizePx,
    displayWidthBl,
    leftMarginBl,
    topPx,
    smallScreenMode);
}

function calcDocumentChildSizeBl(store: StoreContextModel, displayItem: Item, linkItemMaybe: StandInItem | null, displayWidthBl: number, blockSizePx: Dimensions): Dimensions {
  if (isNote(displayItem)) {
    const cloned = NoteFns.asNoteMeasurable(ItemFns.cloneMeasurableFields(displayItem));
    cloned.spatialWidthGr = displayWidthBl * GRID_SIZE;
    return NoteFns.calcDocumentSpatialDimensionsBl(cloned);
  }
  if (isComposite(displayItem)) {
    const compositeIsCollapsed = store.perItem.getCompositeIsCollapsed(VeFns.veidFromItems(displayItem, linkItemMaybe));
    const geometry = CompositeFns.calcGeometry_InDocument(asCompositeItem(displayItem), blockSizePx, displayWidthBl, 0, 0, compositeIsCollapsed);
    return { w: geometry.boundsPx.w / blockSizePx.w, h: geometry.boundsPx.h / blockSizePx.h };
  }
  return ItemFns.calcSpatialDimensionsBl(documentChildMeasurableForGeometry(displayItem, linkItemMaybe, displayWidthBl));
}

function calcMovingItemReservedHeightPx(
  store: StoreContextModel,
  movingItem: Item,
  documentContentWidthBl: number,
  blockSizePx: Dimensions,
): number {
  const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, movingItem);
  const displayWidthBl = documentChildDisplayWidthBl(displayItem, linkItemMaybe, documentContentWidthBl);
  const dimensionsBl = calcDocumentChildSizeBl(store, displayItem, linkItemMaybe, displayWidthBl, blockSizePx);
  return (dimensionsBl.h + DOCUMENT_GAP_16PX_BL) * blockSizePx.h;
}

function alignDocumentMoveOutHitbox(
  geometry: ItemGeometry,
  displayItem: Item,
  blockSizePx: { w: number, h: number },
  documentContentWidthBl: number,
  leftMarginBl: number,
): void {
  const moveHitbox = geometry.hitboxes.find(hitbox => hitbox.meta?.compositeMoveOut);
  if (moveHitbox == null) {
    return;
  }

  const contentRightPx = documentContentRightPx(blockSizePx, documentContentWidthBl, leftMarginBl);
  const handleBoundsPx = documentMoveOutHandleBoxPx(
    geometry.boundsPx,
    contentRightPx,
    isComposite(displayItem) ? DocumentMoveOutLane.Outer : DocumentMoveOutLane.Inner);
  moveHitbox.boundsPx = isComposite(displayItem)
    ? documentPageCompositeMoveOutHitboxPx(geometry.boundsPx, contentRightPx)
    : compositeMoveOutHitboxBoundsPx(handleBoundsPx);
  moveHitbox.meta = {
    ...(moveHitbox.meta ?? {}),
    compositeMoveOut: true,
    allowOutsideBounds: true,
    moveOutHandleBoundsPx: handleBoundsPx,
  };
}

function arrangeDocumentChildItemPath(
  store: StoreContextModel,
  parentPath: VisualElementPath,
  childItem: Item,
  actualLinkItemMaybe: StandInItem | null,
  geometry: ItemGeometry,
  displayWidthBl: number,
  contentRightPx: number,
  flags: ArrangeItemFlags): VisualElementPath {

  const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, childItem);
  if (isLinkInTrash(linkItemMaybe, store.user.getUserMaybe()?.trashPageId)) {
    return arrangeItemPath(store, parentPath, ArrangeAlgorithm.Document, childItem, actualLinkItemMaybe, geometry, flags);
  }
  const shouldRenderTableChildren =
    childItem.parentId == store.history.currentPageVeid()?.itemId ||
    !!(flags & ArrangeItemFlags.RenderChildrenAsFull);
  if (isTable(displayItem) && shouldRenderTableChildren) {
    initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem, linkItemMaybe));
    return VeFns.veToPath(arrangeTable(
      store,
      parentPath,
      asTableItem(displayItem),
      linkItemMaybe,
      actualLinkItemMaybe,
      geometry,
      flags,
      displayWidthBl).get());
  }

  if (isComposite(displayItem)) {
    initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem, linkItemMaybe));
    return VeFns.veToPath(arrangeComposite(
      store,
      parentPath,
      asCompositeItem(displayItem),
      linkItemMaybe,
      actualLinkItemMaybe,
      geometry,
      flags,
      displayWidthBl,
      true,
      contentRightPx - geometry.boundsPx.x).get());
  }

  return arrangeItemPath(
    store,
    parentPath,
    ArrangeAlgorithm.Document,
    childItem,
    actualLinkItemMaybe,
    geometry,
    flags);
}

/**
 * Arranges a child of a non-interactive document page. Mirrors spatial pages: drawn in detail (child pages without
 * their contents, composites and tables with their children) when its text is large enough to read, otherwise as an
 * outline. Images are not subject to the cutoff.
 */
function arrangeDocumentPreviewChildPath(
  store: StoreContextModel,
  parentPath: VisualElementPath,
  childItem: Item,
  actualLinkItemMaybe: StandInItem | null,
  geometry: ItemGeometry,
  displayWidthBl: number,
  scale: number,
  flags: ArrangeItemFlags): VisualElementPath {

  const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, childItem);
  const linkIsInTrash = isLinkInTrash(linkItemMaybe, store.user.getUserMaybe()?.trashPageId);
  // A composite's height depends on its children, so load them even if it is drawn as an outline.
  if (isComposite(displayItem) && !linkIsInTrash) {
    initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem, linkItemMaybe));
  }
  if (!previewChildIsDetailed(displayItem, scale)) {
    return arrangeItemNoChildrenPath(
      store, parentPath, displayItem, linkItemMaybe, actualLinkItemMaybe, geometry,
      flags | (isImage(displayItem) ? ArrangeItemFlags.None : ArrangeItemFlags.RenderAsOutline));
  }
  if (!linkIsInTrash) {
    if (isComposite(displayItem)) {
      return VeFns.veToPath(arrangeComposite(
        store, parentPath, asCompositeItem(displayItem), linkItemMaybe, actualLinkItemMaybe, geometry, flags,
        displayWidthBl, true).get());
    }
    if (isTable(displayItem)) {
      initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem, linkItemMaybe));
      return VeFns.veToPath(arrangeTable(
        store, parentPath, asTableItem(displayItem), linkItemMaybe, actualLinkItemMaybe, geometry, flags,
        displayWidthBl).get());
    }
  }
  return arrangeItemNoChildrenPath(store, parentPath, displayItem, linkItemMaybe, actualLinkItemMaybe, geometry, flags);
}

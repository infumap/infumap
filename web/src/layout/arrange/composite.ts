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

import { CHILD_ITEMS_VISIBLE_WIDTH_BL, COMPOSITE_ITEM_GAP_BL, GRID_SIZE, LINK_TRIANGLE_SIZE_PX } from "../../constants";
import { asAttachmentsItem, isAttachmentsItem, setGeometryAttachmentBlockSizePx } from "../../items/base/attachments-item";
import { Item } from "../../items/base/item";
import { ItemFns } from "../../items/base/item-polymorphism";
import { asCompositeItem, CompositeFns, CompositeItem, isComposite } from "../../items/composite-item";
import { LinkItem, StandInItem } from "../../items/link-item";
import { isNote, NoteFns } from "../../items/note-item";
import { asPageItem, documentRowSideClickIsInert, isPage } from "../../items/page-item";
import { asTableItem, isTable } from "../../items/table-item";
import { itemState } from "../../store/ItemState";
import {
  QUERY_CHAT_ACTIVITY_ABOVE_GAP_PX,
  queryChatCompletedActivityPlacementForComposite,
  queryChatCompositeActivityLayoutPx,
  queryChatTurnMarkdownButtonBoundsPx,
} from "../../items/query-chat-activity-ui";
import { StoreContextModel } from "../../store/StoreProvider";
import { Dimensions, zeroBoundingBoxTopLeft } from "../../util/geometry";
import { VisualElementSignal } from "../../util/signals";
import { ItemGeometry } from "../item-geometry";
import { DocumentMoveOutLane, documentMoveOutHandleBoxPx, documentPageCompositeChildMoveOutHitboxPx } from "../composite-move-out";
import { documentGapBetweenBl } from "../document-spacing";
import { HitboxFlags, HitboxFns } from "../hitbox";
import { assignFlowListItemNumbers } from "../list-numbering";
import { initiateLoadChildItemsMaybe } from "../load";
import { VesCache } from "../ves-cache";
import { MoveSourceOutline, VeFns, VisualElementFlags, VisualElementPath, VisualElementRelationships, VisualElementSpec } from "../visual-element";
import { arrangeItemAttachments } from "./attachments";
import { ArrangeItemFlags, arrangeItemNoChildrenPath, getCommonVisualElementFlags } from "./item";
import { arrangePageWithChildren } from "./page";
import { arrangeTable } from "./table";
import { addContiguousStackedGapHitboxes, getVePropertiesForItem, withMoveSourceGaps } from "./util";
import { isLinkInTrash } from "../../items/trash-link";


export const arrangeComposite = (
  store: StoreContextModel,
  parentPath: VisualElementPath,
  displayItem_Composite: CompositeItem,
  linkItemMaybe_Composite: StandInItem | null,
  actualLinkItemMaybe_Composite: StandInItem | null,
  compositeGeometry: ItemGeometry,
  flags: ArrangeItemFlags,
  widthBlOverride?: number,
  useDocumentTypography: boolean = false,
  documentContentRightPx: number | null = null): VisualElementSignal => {

  const compositeVePath = VeFns.addVeidToPath(VeFns.veidFromItems(displayItem_Composite, linkItemMaybe_Composite), parentPath);
  const compositeVeid = VeFns.veidFromItems(displayItem_Composite, linkItemMaybe_Composite);
  const compositeIsCollapsed = store.perItem.getCompositeIsCollapsed(compositeVeid);

  let viewportBoundsPx = {
    x: compositeGeometry.boundsPx.x, y: compositeGeometry.boundsPx.y,
    w: compositeGeometry.boundsPx.w, h: compositeGeometry.boundsPx.h
  };
  let childAreaBoundsPx = zeroBoundingBoxTopLeft(viewportBoundsPx);

  // The "as markdown" button in a chat turn's activity header is drawn in the DOM, but it is pressed and dragged as an
  // item is, so has a hitbox here. It is first so its meta is the one found where the button overlaps other hitboxes.
  let hitboxes = compositeGeometry.hitboxes;
  if (!compositeIsCollapsed &&
      queryChatCompletedActivityPlacementForComposite(store, displayItem_Composite.id, displayItem_Composite.parentId)?.activity.assistantText != null) {
    const titleHeightPx = CompositeFns.showTitle(displayItem_Composite) ? compositeGeometry.blockSizePx.h : 0.0;
    const buttonBoundsPx = queryChatTurnMarkdownButtonBoundsPx(compositeGeometry.boundsPx.w);
    hitboxes = [
      HitboxFns.create(HitboxFlags.Click, {
        ...buttonBoundsPx,
        y: titleHeightPx + QUERY_CHAT_ACTIVITY_ABOVE_GAP_PX + buttonBoundsPx.y,
      }, { queryChatTurnMarkdown: true }),
      ...hitboxes,
    ];
  }

  const compositeSpec: VisualElementSpec = {
    displayItem: displayItem_Composite,
    linkItemMaybe: linkItemMaybe_Composite,
    actualLinkItemMaybe: actualLinkItemMaybe_Composite,
    flags: VisualElementFlags.Detailed |
      getCommonVisualElementFlags(flags),
    _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
    boundsPx: compositeGeometry.boundsPx,
    childAreaBoundsPx,
    viewportBoundsPx,
    hitboxes,
    blockSizePx: flags & ArrangeItemFlags.InsideCompositeOrDoc ? compositeGeometry.blockSizePx : undefined,
    row: compositeGeometry.row,
    col: compositeGeometry.col,
    parentPath,
  };

  // Highlight composite when it is part of the overlay selection
  {
    const sel = store.overlay.selectedVeids.get();
    if (sel && sel.length > 0) {
      const veid = VeFns.veidFromItems(displayItem_Composite, actualLinkItemMaybe_Composite);
      const isSelected = sel.some(v => v.itemId === veid.itemId && v.linkIdMaybe === veid.linkIdMaybe);
      if (isSelected) {
        compositeSpec.flags = (compositeSpec.flags || VisualElementFlags.None) | VisualElementFlags.SelectionHighlighted;
      }
    }
  }

  const measuredComposite = CompositeFns.asCompositeMeasurable(ItemFns.cloneMeasurableFields(displayItem_Composite));
  if (linkItemMaybe_Composite != null) {
    measuredComposite.spatialWidthGr = linkItemMaybe_Composite.spatialWidthGr;
  }
  if (widthBlOverride != null) {
    measuredComposite.spatialWidthGr = widthBlOverride * GRID_SIZE;
  }
  if (useDocumentTypography) {
    // Keep the document's type scale; composite padding reduces wrapping width.
    measuredComposite.spatialWidthGr = compositeGeometry.boundsPx.w / compositeGeometry.blockSizePx.w * GRID_SIZE;
  }
  const compositeSizeBl = useDocumentTypography
    ? CompositeFns.calcDocumentSpatialDimensionsBl(measuredComposite, compositeIsCollapsed)
    : CompositeFns.calcSpatialDimensionsBl(measuredComposite, compositeIsCollapsed);
  const blockSizePx = {
    w: useDocumentTypography
      ? compositeGeometry.blockSizePx.w
      : widthBlOverride != null
        ? compositeGeometry.boundsPx.w / widthBlOverride
        : compositeGeometry.boundsPx.w / compositeSizeBl.w,
    h: compositeGeometry.blockSizePx.h,
  };

  let compositeChildPaths: Array<VisualElementPath> = [];
  const compositeChildArrangeData: Array<{
    displayItem_childItem: Item,
    linkItemMaybe_childItem: StandInItem | null,
    geometry: ItemGeometry,
  }> = [];
  let topPx = CompositeFns.showTitle(displayItem_Composite)
    ? blockSizePx.h + COMPOSITE_ITEM_GAP_BL * blockSizePx.h
    : 0.0;
  const parentItem = itemState.get(displayItem_Composite.parentId);
  if (parentItem != null && isPage(parentItem)) {
    const activityLayoutPx = queryChatCompositeActivityLayoutPx(
      store,
      asPageItem(parentItem),
      displayItem_Composite.id,
      compositeIsCollapsed,
    );
    if (activityLayoutPx > 0) {
      topPx = (CompositeFns.showTitle(displayItem_Composite) ? blockSizePx.h : 0.0) + activityLayoutPx;
    }
  }
  // An item dragged out of the composite is put in its page at once, but its place is kept, empty, until the drop (see
  // withMoveSourceGaps). CompositeFns.calcSpatialDimensionsBl measures the composite with it.
  const moveSourceOutlines: Array<MoveSourceOutline> = [];
  const slots = compositeIsCollapsed ? [] : withMoveSourceGaps(displayItem_Composite.id, displayItem_Composite.computed_children, id => id);
  let previousDisplayItem: Item | null = null;
  for (const slot of slots) {
    const childItem = itemState.get(slot.item ?? slot.gapId!);
    if (childItem == null) { continue; }

    const { displayItem: displayItem_childItem, linkItemMaybe: linkItemMaybe_childItem } = getVePropertiesForItem(store, childItem);

    if (previousDisplayItem != null) {
      const gapBl = useDocumentTypography
        ? documentGapBetweenBl(previousDisplayItem, displayItem_childItem)
        : COMPOSITE_ITEM_GAP_BL;
      topPx += gapBl * blockSizePx.h;
    }
    previousDisplayItem = displayItem_childItem;

    const geometry = useDocumentTypography && isNote(displayItem_childItem)
      ? NoteFns.calcGeometry_InDocument(
        NoteFns.asNoteMeasurable(displayItem_childItem), blockSizePx, compositeSizeBl.w, 0, topPx)
      : ItemFns.calcGeometry_InComposite(
        linkItemMaybe_childItem ? linkItemMaybe_childItem : displayItem_childItem,
        blockSizePx,
        compositeSizeBl.w,
        0,
        topPx,
        store.smallScreenMode());
    if (useDocumentTypography && isNote(displayItem_childItem) && linkItemMaybe_childItem != null) {
      geometry.hitboxes.push(HitboxFns.create(HitboxFlags.TriangleLinkSettings, {
        x: 0, y: 0, w: LINK_TRIANGLE_SIZE_PX + 2, h: LINK_TRIANGLE_SIZE_PX + 2,
      }));
    }
    if (slot.item == null) {
      moveSourceOutlines.push({ boundsPx: geometry.boundsPx, listPageRowBand: null, slotIndex: null });
      topPx += geometry.boundsPx.h;
      continue;
    }
    // Attachments are rendered at the composite's block size, not the child's spatial size.
    if (isAttachmentsItem(displayItem_childItem)) {
      setGeometryAttachmentBlockSizePx(geometry, asAttachmentsItem(displayItem_childItem).computed_attachments.length, blockSizePx.w, false);
    }
    const compositeChildGeometry: ItemGeometry = {
      ...geometry,
      row: compositeChildArrangeData.length,
      col: 0,
    };

    topPx += geometry.boundsPx.h;
    compositeChildArrangeData.push({
      displayItem_childItem,
      linkItemMaybe_childItem,
      geometry: compositeChildGeometry,
    });
  }

  assignFlowListItemNumbers(compositeChildArrangeData.map(child => ({
    displayItem: child.displayItem_childItem,
    geometry: child.geometry,
  })));
  // As in a document page, clicks in the gap beside a page, image, rating or table do nothing: these were full clicks
  // on the item, so clicking empty space above or below a rating changed its value, and above an image opened it.
  addContiguousStackedGapHitboxes(
    compositeChildArrangeData.map(child => child.geometry), compositeGeometry.boundsPx.w, false,
    idx => documentRowSideClickIsInert(compositeChildArrangeData[idx].displayItem_childItem));
  if (documentContentRightPx != null) {
    alignDocumentCompositeChildMoveOutHitboxes(
      compositeChildArrangeData.map(child => child.geometry), compositeGeometry.boundsPx.w, documentContentRightPx);
  }

  for (const child of compositeChildArrangeData) {
    const compositeChildPath = arrangeCompositeChildItemPath(
      store, compositeVePath,
      child.displayItem_childItem, child.linkItemMaybe_childItem,
      child.geometry, blockSizePx, compositeSizeBl.w, useDocumentTypography);
    compositeChildPaths.push(compositeChildPath);
  }

  const compositeRelationships: VisualElementRelationships = {
    childrenPaths: compositeChildPaths,
  };
  compositeSpec.moveSourceOutlines = moveSourceOutlines;

  const compositeVisualElementSignal = VesCache.arrange.writeVisualElementSignal(compositeSpec, compositeRelationships, compositeVePath);

  return compositeVisualElementSignal;
}

/**
 * In a document page, the move handles of a composite's children are in the inner lane of the right margin, where
 * the handles of the other rows are (the composite's own handle is in the outer lane). Each child's move hitbox spans
 * from the composite's right edge to the lane boundary, and half way into the gaps between children, so hover does
 * not flicker to the composite while moving from a child to its handle, or between children.
 */
function alignDocumentCompositeChildMoveOutHitboxes(
  childGeometries: Array<ItemGeometry>,
  compositeWidthPx: number,
  contentRightPx: number,
): void {
  for (let i = 0; i < childGeometries.length; ++i) {
    const geometry = childGeometries[i];
    const moveHitbox = geometry.hitboxes.find(hitbox => hitbox.meta?.compositeMoveOut);
    if (moveHitbox == null) { continue; }
    const prevBoundsPx = i > 0 ? childGeometries[i - 1].boundsPx : null;
    const nextBoundsPx = i + 1 < childGeometries.length ? childGeometries[i + 1].boundsPx : null;
    const boundsPx = geometry.boundsPx;
    const bandTopPx = prevBoundsPx == null
      ? boundsPx.y
      : (prevBoundsPx.y + prevBoundsPx.h + boundsPx.y) / 2;
    const bandBottomPx = nextBoundsPx == null
      ? boundsPx.y + boundsPx.h
      : (boundsPx.y + boundsPx.h + nextBoundsPx.y) / 2;
    moveHitbox.boundsPx = documentPageCompositeChildMoveOutHitboxPx(
      boundsPx, compositeWidthPx, contentRightPx, bandTopPx, bandBottomPx);
    moveHitbox.meta = {
      ...(moveHitbox.meta ?? {}),
      compositeMoveOut: true,
      allowOutsideBounds: true,
      moveOutHandleBoundsPx: documentMoveOutHandleBoxPx(boundsPx, contentRightPx, DocumentMoveOutLane.Inner),
    };
  }
}

function arrangeCompositeChildItemPath(
  store: StoreContextModel,
  parentPath: VisualElementPath,
  displayItem_childItem: Item,
  linkItemMaybe_childItem: StandInItem | null,
  geometry: ItemGeometry,
  blockSizePx: Dimensions,
  compositeWidthBl: number,
  useDocumentTypography: boolean): VisualElementPath {

  if (isLinkInTrash(linkItemMaybe_childItem, store.user.getUserMaybe()?.trashPageId)) {
    return arrangeItemNoChildrenPath(
      store, parentPath, displayItem_childItem, linkItemMaybe_childItem, linkItemMaybe_childItem,
      geometry, ArrangeItemFlags.InsideCompositeOrDoc);
  }

  if (isTable(displayItem_childItem)) {
    initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem_childItem, linkItemMaybe_childItem));
    return VeFns.veToPath(arrangeTable(
      store, parentPath,
      asTableItem(displayItem_childItem), linkItemMaybe_childItem,
      linkItemMaybe_childItem, geometry, ArrangeItemFlags.InsideCompositeOrDoc,
      compositeWidthBl).get());
  }

  // Only an answer is a composite in a composite (see CompositeFns.calcGeometry_InComposite).
  if (isComposite(displayItem_childItem)) {
    initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem_childItem, linkItemMaybe_childItem));
    return VeFns.veToPath(arrangeComposite(
      store, parentPath,
      asCompositeItem(displayItem_childItem), linkItemMaybe_childItem,
      linkItemMaybe_childItem, geometry, ArrangeItemFlags.InsideCompositeOrDoc,
      compositeWidthBl).get());
  }

  if (isPage(displayItem_childItem)) {
    let widthBl = compositeWidthBl;
    if (asPageItem(displayItem_childItem).spatialWidthGr / GRID_SIZE < widthBl) {
      widthBl = asPageItem(displayItem_childItem).spatialWidthGr / GRID_SIZE;
    }
    const renderPageWithChildren = widthBl >= CHILD_ITEMS_VISIBLE_WIDTH_BL;
    if (renderPageWithChildren) {
      initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem_childItem, linkItemMaybe_childItem));
      return VeFns.veToPath(arrangePageWithChildren(
        store, parentPath,
        asPageItem(displayItem_childItem), linkItemMaybe_childItem,
        linkItemMaybe_childItem, geometry, ArrangeItemFlags.InsideCompositeOrDoc).get());
    }
  }

  const compositeChildVePath = VeFns.addVeidToPath(VeFns.veidFromItems(displayItem_childItem, linkItemMaybe_childItem), parentPath);

  const highlightedPath = store.find.highlightedPath.get();
  const isHighlighted = highlightedPath !== null && highlightedPath === compositeChildVePath;
  const isSelectionHighlighted = (() => {
    const sel = store.overlay.selectedVeids.get();
    if (!sel || sel.length === 0) { return false; }
    const veid = VeFns.veidFromItems(displayItem_childItem, linkItemMaybe_childItem);
    return sel.some(v => v.itemId === veid.itemId && v.linkIdMaybe === veid.linkIdMaybe);
  })();

  const compositeChildVeSpec: VisualElementSpec = {
    displayItem: displayItem_childItem,
    linkItemMaybe: linkItemMaybe_childItem,
    actualLinkItemMaybe: linkItemMaybe_childItem,
    flags: VisualElementFlags.InsideCompositeOrDoc | VisualElementFlags.Detailed |
      (useDocumentTypography && isNote(displayItem_childItem) ? VisualElementFlags.DocumentTypography : VisualElementFlags.None) |
      (isHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None) |
      (isSelectionHighlighted ? VisualElementFlags.SelectionHighlighted : VisualElementFlags.None),
    _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
    boundsPx: {
      x: geometry.boundsPx.x,
      y: geometry.boundsPx.y,
      w: geometry.boundsPx.w,
      h: geometry.boundsPx.h,
    },
    hitboxes: geometry.hitboxes,
    parentPath,
    col: geometry.col ?? 0,
    row: geometry.row ?? 0,
    blockSizePx,
    listItemNumber: geometry.listItemNumber ?? null,
    attachmentBlockSizePx: geometry.attachmentBlockSizePx ?? null,
    attachmentAnchorRightPx: geometry.attachmentAnchorRightPx ?? null,
  };

  const compositeChildRelationships: VisualElementRelationships = {};
  if (isAttachmentsItem(displayItem_childItem)) {
    const parentItemSizeBl = ItemFns.calcSpatialDimensionsBl(linkItemMaybe_childItem == null ? displayItem_childItem : linkItemMaybe_childItem);
    // Attachment bounds are relative to the composite child, so the child (not the composite) must be their parent,
    // or anything walking up parent paths to find their desktop position (e.g. attachment popup anchoring) misses
    // the child's offset within the composite.
    const attachments = arrangeItemAttachments(store, asAttachmentsItem(displayItem_childItem).computed_attachments, parentItemSizeBl, geometry.boundsPx, compositeChildVePath, geometry.attachmentBlockSizePx, geometry.attachmentAnchorRightPx);
    compositeChildRelationships.attachmentsPaths = attachments.paths;
    compositeChildVeSpec.attachmentsOverflowMarkerPx = attachments.overflowMarkerPx;
  } else {
    compositeChildRelationships.attachmentsPaths = [];
  }

  VesCache.arrange.writeVisualElement(compositeChildVeSpec, compositeChildRelationships, compositeChildVePath);
  return compositeChildVePath;
}

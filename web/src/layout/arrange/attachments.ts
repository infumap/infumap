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

import { ItemFns } from "../../items/base/item-polymorphism";
import { StoreContextModel } from "../../store/StoreProvider";
import { itemState } from "../../store/ItemState";
import { ATTACH_AREA_SIZE_PX } from "../../constants";
import { BoundingBox, Dimensions } from "../../util/geometry";
import { VesCache } from "../ves-cache";
import { isFile } from "../../items/file-item";
import { isNote } from "../../items/note-item";
import { isPlaceholder } from "../../items/placeholder-item";
import { isText } from "../../items/text-item";
import { HitboxFlags, HitboxFns } from "../hitbox";
import { AttachmentsOverflowMarker, VeFns, Veid, VisualElementFlags, VisualElementPath, VisualElementRelationships, VisualElementSpec } from "../visual-element";
import { getVePropertiesForItem } from "./util";
import { ArrangeItemFlags } from "./item";
import { Uid } from "../../util/uid";
import { Item } from "../../items/base/item";
import { asAttachmentsItem, isAttachmentsItem, setGeometryAttachmentBlockSizePx } from "../../items/base/attachments-item";
import { ItemGeometry } from "../item-geometry";


/**
 * For arrangements where items are scaled to fit (e.g. grid, justified), render attachments of the
 * item at the specified block size, rather than the block size implied by the item's scaling.
 * If canAttach is true, also ensure the item has an attach (drop target) hitbox, since the in-cell
 * geometry of most item types does not include one.
 */
export function setNaturalAttachmentBlockSizePx(store: StoreContextModel, item: Item, geometry: ItemGeometry, blockSizePx: number, canAttach: boolean) {
  const { displayItem } = getVePropertiesForItem(store, item);
  const isAttachments = isAttachmentsItem(displayItem);
  const attachmentCount = isAttachments ? asAttachmentsItem(displayItem).computed_attachments.length : 0;
  setGeometryAttachmentBlockSizePx(geometry, attachmentCount, blockSizePx, canAttach && isAttachments);
}

/**
 * Give an item in a cell of a grid or justified page the strip along its bottom edge for attaching to a new composite,
 * if its type has one in a spatial page. The in-cell geometry of item types does not include one.
 */
export function addAttachCompositeHitboxMaybe(store: StoreContextModel, item: Item, geometry: ItemGeometry) {
  const { displayItem } = getVePropertiesForItem(store, item);
  if (!isNote(displayItem) && !isText(displayItem) && !isFile(displayItem)) { return; }
  geometry.hitboxes.push(HitboxFns.create(HitboxFlags.AttachComposite, {
    x: 0,
    y: geometry.boundsPx.h - ATTACH_AREA_SIZE_PX,
    w: geometry.boundsPx.w,
    h: ATTACH_AREA_SIZE_PX,
  }));
}


// Width reserved to the left of the visible attachments for the overflow marker, as a proportion of the block size.
const OVERFLOW_MARKER_SPACE_PROP = 0.35;
const OVERFLOW_MARKER_GAP_PROP = 0.08;

export interface ArrangedAttachments {
  paths: Array<VisualElementPath>,
  overflowMarkerPx: AttachmentsOverflowMarker | null,
}

/**
 * Attachments are laid out right to left from the anchor (by default the top right corner of the item). Those
 * that don't fit between the left of the item and the anchor are not rendered. If any of these are not
 * placeholders (gaps), space is reserved for a marker to the left of the visible attachments.
 */
function calcVisibleAttachments(attachmentIds: Array<Uid>, anchorRightPx: number, blockSizePx: number): { visibleCount: number, overflowMarkerPx: AttachmentsOverflowMarker | null } {
  const EPSILON = 0.001;
  const slotsThatFit = Math.max(0, Math.floor(anchorRightPx / blockSizePx + EPSILON));
  if (attachmentIds.length <= slotsThatFit) {
    return { visibleCount: attachmentIds.length, overflowMarkerPx: null };
  }
  const overflowIncludesItem = attachmentIds.slice(slotsThatFit).some(id => {
    const item = itemState.get(id);
    return item != null && !isPlaceholder(item);
  });
  if (!overflowIncludesItem) {
    return { visibleCount: slotsThatFit, overflowMarkerPx: null };
  }
  const visibleCount = Math.max(0, Math.floor(anchorRightPx / blockSizePx - OVERFLOW_MARKER_SPACE_PROP + EPSILON));
  return {
    visibleCount,
    overflowMarkerPx: {
      rightX: anchorRightPx - visibleCount * blockSizePx - OVERFLOW_MARKER_GAP_PROP * blockSizePx,
      centerY: 0,
      blockSizePx,
    },
  };
}

/**
 * The width, in blocks, that the attachments of an item take along its top (including any overflow marker) when laid
 * out from the top right corner of an item widthBl blocks wide.
 */
export function attachmentsStripWidthBl(attachmentIds: Array<Uid>, widthBl: number): number {
  if (attachmentIds.length == 0) { return 0; }
  const { visibleCount, overflowMarkerPx } = calcVisibleAttachments(attachmentIds, widthBl, 1);
  return visibleCount + (overflowMarkerPx != null ? OVERFLOW_MARKER_SPACE_PROP : 0);
}

export function arrangeItemAttachments(
  store: StoreContextModel,
  attachmentIds: Array<Uid>,
  parentItemSizeBl: Dimensions,
  parentItemBoundsPx: BoundingBox,
  parentItemVePath: VisualElementPath,
  blockSizePxMaybe?: number,
  anchorRightPxMaybe?: number): ArrangedAttachments {
  const planned = planItemAttachments(store, attachmentIds, parentItemSizeBl, parentItemBoundsPx, parentItemVePath, blockSizePxMaybe, anchorRightPxMaybe);
  for (const attachment of planned.attachments) {
    VesCache.arrange.writeVisualElement(attachment.spec, attachment.relationships, attachment.path);
  }
  return { paths: planned.attachments.map(a => a.path), overflowMarkerPx: planned.overflowMarkerPx };
}

export interface PlannedAttachment {
  spec: VisualElementSpec,
  relationships: VisualElementRelationships,
  path: VisualElementPath,
}

export interface PlannedAttachments {
  attachments: Array<PlannedAttachment>,
  overflowMarkerPx: AttachmentsOverflowMarker | null,
}

/**
 * As for arrangeItemAttachments, but returns the visual elements rather than writing them, for callers that
 * materialize them themselves (tables, which also do this on scroll outside a full arrange).
 */
export function planItemAttachments(
  store: StoreContextModel,
  attachmentIds: Array<Uid>,
  parentItemSizeBl: Dimensions,
  parentItemBoundsPx: BoundingBox,
  parentItemVePath: VisualElementPath,
  blockSizePxMaybe?: number,
  anchorRightPxMaybe?: number): PlannedAttachments {

  // Attachment geometry derives block size from parent bounds / parent size. Override the latter
  // to achieve a specific block size.
  if (blockSizePxMaybe != null) {
    parentItemSizeBl = {
      w: parentItemBoundsPx.w / blockSizePxMaybe,
      h: parentItemBoundsPx.h / blockSizePxMaybe,
    };
  }

  const anchorRightPx = anchorRightPxMaybe ?? parentItemBoundsPx.w;
  const { visibleCount, overflowMarkerPx } =
    calcVisibleAttachments(attachmentIds, anchorRightPx, parentItemBoundsPx.w / parentItemSizeBl.w);

  const attachments: Array<PlannedAttachment> = [];
  for (let i = 0; i < visibleCount; ++i) {
    const attachmentId = attachmentIds[i];
    const attachmentItem = itemState.get(attachmentId)!;
    const { displayItem: attachmentDisplayItem, linkItemMaybe: attachmentLinkItemMaybe } = getVePropertiesForItem(store, attachmentItem);
    const attachmentVeid: Veid = {
      itemId: attachmentDisplayItem.id,
      linkIdMaybe: attachmentLinkItemMaybe ? attachmentLinkItemMaybe.id : null
    };
    const attachmentVePath = VeFns.addVeidToPath(attachmentVeid, parentItemVePath);

    // Auto-moved-into-view state is keyed by ve path, and an attachment has the same path it would have
    // as a child of its parent (e.g. if it was moved into the parent page before being attached). Attachments
    // are never auto-moved, so clear any stale state.
    store.perVe.setAutoMovedIntoView(attachmentVePath, false);

    let isSelected = false;

    const attachmentGeometry = ItemFns.calcGeometry_Attachment(attachmentItem, parentItemBoundsPx, parentItemSizeBl, i, isSelected);
    // Attachment geometry is laid out from the right edge of the parent, so shift it to the anchor. Hitboxes are
    // relative to boundsPx, so don't need adjusting.
    const attachmentBoundsPx = { ...attachmentGeometry.boundsPx, x: attachmentGeometry.boundsPx.x + anchorRightPx - parentItemBoundsPx.w };

    const veSpec: VisualElementSpec = {
      displayItem: attachmentDisplayItem,
      linkItemMaybe: attachmentLinkItemMaybe,
      actualLinkItemMaybe: attachmentLinkItemMaybe,
      boundsPx: attachmentBoundsPx,
      hitboxes: attachmentGeometry.hitboxes,
      parentPath: parentItemVePath,
      flags: VisualElementFlags.Attachment |
        (isSelected ? VisualElementFlags.Detailed : VisualElementFlags.None) |
        (isSelected ? VisualElementFlags.ZAbove : VisualElementFlags.None),
      _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
    };
    attachments.push({ spec: veSpec, relationships: {}, path: attachmentVePath });
  }

  return { attachments, overflowMarkerPx };
}

// Line tiles sit inside the first line, whereas spatial attachments straddle the top edge.
// The caller supplies the coordinate space (item-local for calendars, table body for rows).
export function planLineAttachments(
  store: StoreContextModel, ids: Uid[], parentPath: VisualElementPath,
  rightPx: number, topPx: number, widthPx: number, blockPx: number,
): PlannedAttachments {
  if (!ids.length || widthPx <= 0 || blockPx <= 0) { return { attachments: [], overflowMarkerPx: null }; }
  const planned = planItemAttachments(store, ids, { w: 1, h: 1 },
    { x: 0, y: 0, w: widthPx, h: blockPx }, parentPath, blockPx);
  const dx = rightPx - widthPx;
  const dy = topPx + blockPx / 2;
  for (const attachment of planned.attachments) {
    const bounds = attachment.spec.boundsPx;
    attachment.spec.boundsPx = { ...bounds, x: bounds.x + dx, y: bounds.y + dy };
  }
  const marker = planned.overflowMarkerPx;
  if (marker) {
    planned.overflowMarkerPx = { ...marker, rightX: marker.rightX + dx, centerY: marker.centerY + dy };
  }
  return planned;
}

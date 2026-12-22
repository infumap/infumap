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

import { isPlaceholder } from "../../items/placeholder-item";
import { itemCanCopy, itemCanEdit, itemCanMove } from "../../items/base/capabilities-item";
import { LIST_PAGE_MAIN_ITEM_LINK_ITEM } from "../../layout/arrange/page_list";
import { HitboxFlags, HitboxMeta } from "../../layout/hitbox";
import { VisualElement, VeFns } from "../../layout/visual-element";
import { StoreContextModel } from "../../store/StoreProvider";
import { Vector, getBoundingBoxTopLeft, isInside, offsetBoundingBoxTopLeftBy, vectorSubtract } from "../../util/geometry";
import { BoundingBox } from "../../util/geometry";
import { VisualElementSignal } from "../../util/signals";
import { Uid } from "../../util/uid";
import { itemState } from "../../store/ItemState";
import { HitboxScanOptions } from "./types";
import { readOnlyDocumentHandleCopies } from "../document_move_out";
import { VesCache } from "../../layout/ves-cache";


export function isIgnored(id: Uid, ignoreItems: Set<Uid>): boolean {
  return ignoreItems.has(id);
}

function isInsideHitboxBounds(point: Vector, bounds: BoundingBox, meta: HitboxMeta | null): boolean {
  if (!meta?.includeEdges) { return isInside(point, bounds); }
  return point.x >= bounds.x && point.x <= bounds.x + bounds.w &&
    point.y >= bounds.y && point.y <= bounds.y + bounds.h;
}

export function scanHitboxes(
  ve: VisualElement,
  localPos: Vector,
  offsetTopLeft?: Vector,
  hitboxOptions: HitboxScanOptions = {},
): { flags: HitboxFlags, meta: HitboxMeta | null } {
  let flags = HitboxFlags.None;
  let meta: HitboxMeta | null = null;
  for (let i = ve.hitboxes.length - 1; i >= 0; --i) {
    const type = filteredHitboxType(ve, ve.hitboxes[i].type, ve.hitboxes[i].meta, hitboxOptions);
    if (type == HitboxFlags.None) { continue; }
    const hbBounds = typeof offsetTopLeft === 'undefined'
      ? ve.hitboxes[i].boundsPx
      : offsetBoundingBoxTopLeftBy(ve.hitboxes[i].boundsPx, offsetTopLeft);
    let inside = isInsideHitboxBounds(localPos, hbBounds, ve.hitboxes[i].meta);
    if (inside) {
      if (type & HitboxFlags.TriangleLinkSettings) {
        inside = isInsideTopLeftTriangle(localPos, hbBounds);
      } else if (type & HitboxFlags.Resize) {
        inside = isInsideBottomRightTriangle(localPos, hbBounds);
      }
    }
    if (inside) {
      flags |= type;
      if (ve.hitboxes[i].meta != null) { meta = ve.hitboxes[i].meta; }
    }
  }
  return { flags, meta };
}

export function isInsideBoundsOrAllowedHitbox(
  ve: VisualElement,
  localPos: Vector,
  offsetTopLeft?: Vector,
  allowOutsideBoundsHitboxes: boolean = true,
  hitboxOptions: HitboxScanOptions = {},
): boolean {
  if (isInside(localPos, ve.boundsPx)) {
    return true;
  }
  if (!allowOutsideBoundsHitboxes) {
    return false;
  }
  for (let i = ve.hitboxes.length - 1; i >= 0; --i) {
    if (!ve.hitboxes[i].meta?.allowOutsideBounds) { continue; }
    const type = filteredHitboxType(ve, ve.hitboxes[i].type, ve.hitboxes[i].meta, hitboxOptions);
    if (type == HitboxFlags.None) { continue; }
    const hbBounds = typeof offsetTopLeft === 'undefined'
      ? ve.hitboxes[i].boundsPx
      : offsetBoundingBoxTopLeftBy(ve.hitboxes[i].boundsPx, offsetTopLeft);
    let inside = isInsideHitboxBounds(localPos, hbBounds, ve.hitboxes[i].meta);
    if (inside) {
      if (type & HitboxFlags.TriangleLinkSettings) {
        inside = isInsideTopLeftTriangle(localPos, hbBounds);
      } else if (type & HitboxFlags.Resize) {
        inside = isInsideBottomRightTriangle(localPos, hbBounds);
      }
    }
    if (inside) { return true; }
  }
  return false;
}

export function findAttachmentHit(
  attachmentsVes: Array<VisualElementSignal>,
  localPos: Vector,
  ignoreItems: Set<Uid>,
  reverse: boolean,
  hitboxOptions: HitboxScanOptions = {},
): { attachmentVes: VisualElementSignal, flags: HitboxFlags, meta: HitboxMeta | null } | null {
  if (attachmentsVes.length === 0) { return null; }
  const start = reverse ? attachmentsVes.length - 1 : 0;
  const end = reverse ? -1 : attachmentsVes.length;
  const step = reverse ? -1 : 1;
  for (let i = start; i !== end; i += step) {
    const attachmentVes = attachmentsVes[i];
    const attachmentVe = attachmentVes.get();
    if (!isInside(localPos, attachmentVe.boundsPx)) { continue; }
    if (isIgnored(attachmentVe.displayItem.id, ignoreItems)) { continue; }
    // Skip placeholder items so mouse events pass through to parent (for attachment positioning)
    if (isPlaceholder(attachmentVe.displayItem)) { continue; }
    const { flags, meta } = scanHitboxes(
      attachmentVe,
      localPos,
      getBoundingBoxTopLeft(attachmentVe.boundsPx),
      hitboxOptions
    );
    return { attachmentVes, flags, meta };
  }
  return null;
}

/**
 * As for findAttachmentHit, for the attachment cells of a table row. The attachments of the item in each cell are
 * drawn over the cell, so are checked first. Bounds of both are relative to the table child area.
 */
export function findTableRowAttachmentHit(
  rowVe: VisualElement,
  posRelativeToTableChildAreaPx: Vector,
  ignoreItems: Set<Uid>,
  hitboxOptions: HitboxScanOptions = {},
): { attachmentVes: VisualElementSignal, flags: HitboxFlags, meta: HitboxMeta | null } | null {
  const cellsVes = VesCache.render.getAttachments(VeFns.veToPath(rowVe))();
  // During a drop, hit the strip on the owning row or field cell, even over a tile.
  if (hitboxOptions.includeDropTargets) {
    const fields = cellsVes.filter(cell => cell.get().col != null);
    return findAttachmentHit(fields, posRelativeToTableChildAreaPx, ignoreItems, false, hitboxOptions);
  }
  for (const cellVes of cellsVes) {
    if (cellVes.get().col == null) { continue; }
    const cellAttachmentsVes = VesCache.render.getAttachments(VeFns.veToPath(cellVes.get()))();
    const hit = findAttachmentHit(cellAttachmentsVes, posRelativeToTableChildAreaPx, ignoreItems, false, hitboxOptions);
    if (hit) { return hit; }
  }
  return findAttachmentHit(cellsVes, posRelativeToTableChildAreaPx, ignoreItems, false, hitboxOptions);
}

function filteredHitboxType(ve: VisualElement, type: HitboxFlags, meta: HitboxMeta | null, hitboxOptions: HitboxScanOptions): HitboxFlags {
  let result = type;

  // Filter before traversal and metadata resolution: drop regions must not
  // capture clicks or take precedence over the text/control underneath them.
  if (!hitboxOptions.includeDropTargets) {
    result &= ~(HitboxFlags.Attach | HitboxFlags.AttachComposite);
  }

  // The move-out handle is not rendered while text editing, so it must not be interactive either.
  if (hitboxOptions.excludeCompositeMoveOut && meta?.compositeMoveOut) {
    return HitboxFlags.None;
  }

  if ((result & HitboxFlags.Settings) && !itemCanEdit(ve.displayItem)) {
    return HitboxFlags.None;
  }

  if (result & HitboxFlags.CalendarRangeResize) {
    const rangeItem = meta?.calendarRangeItemId == null ? null : itemState.get(meta.calendarRangeItemId);
    if (rangeItem == null || !itemCanEdit(rangeItem)) {
      result = (result & ~HitboxFlags.CalendarRangeResize) as HitboxFlags;
    }
  }

  if ((result & HitboxFlags.Move) && ve.linkItemMaybe?.id == LIST_PAGE_MAIN_ITEM_LINK_ITEM) {
    result = (result & ~HitboxFlags.Move) as HitboxFlags;
    if (result == HitboxFlags.ShowPointer) { result = HitboxFlags.None; }
  }

  // Capabilities apply to the draggable tree item, not the rendered display target.
  if ((result & HitboxFlags.Move) && !itemCanMove(VeFns.treeItem(ve))) {
    if (hitboxOptions.allowCopyMove && itemCanCopy(VeFns.treeItem(ve))) {
      return result;
    }
    // A read-only document row's handle copies it, without Shift (see readOnlyDocumentHandleCopies). Only the handle:
    // pages and images in documents also have a Move hitbox over their whole bounds.
    if (meta?.compositeMoveOut && readOnlyDocumentHandleCopies(ve)) {
      return result;
    }
    result = (result & ~HitboxFlags.Move) as HitboxFlags;
    if (result == HitboxFlags.ShowPointer) {
      result = HitboxFlags.None;
    }
  }

  return result;
}

export function toChildBoundsLocalFromViewport(parentViewportLocalPos: Vector, childVe: VisualElement): Vector {
  return vectorSubtract(parentViewportLocalPos, { x: childVe.boundsPx.x, y: childVe.boundsPx.y });
}

export function toCompositeChildAreaPos(compositeVe: VisualElement, parentBoundsLocalPos: Vector): Vector {
  return vectorSubtract(parentBoundsLocalPos, { x: compositeVe.boundsPx!.x, y: compositeVe.boundsPx!.y });
}

export function toTableChildAreaPos(
  store: StoreContextModel,
  tableVe: VisualElement,
  tableChildVe: VisualElement,
  parentBoundsLocalPos: Vector,
): Vector {
  // Table scroll positions are in blocks, which rows can be taller than.
  const tableBlockHeightPx = (tableVe.tableRowBlockSizePx ?? tableVe.blockSizePx)?.h ?? tableChildVe.boundsPx.h;
  const viewport = tableVe.tableBodyViewportBoundsPx ?? tableVe.viewportBoundsPx!;
  return vectorSubtract(
    parentBoundsLocalPos,
    {
      x: viewport.x,
      y: viewport.y - store.perItem.getTableScrollYPos(VeFns.veidFromVe(tableVe)) * tableBlockHeightPx
    }
  );
}

export function toInnerAttachmentLocalInComposite(
  parentChildVe: VisualElement,
  innerVe: VisualElement,
  parentViewportLocalPos: Vector,
): Vector {
  return vectorSubtract(parentViewportLocalPos, { x: parentChildVe.boundsPx.x, y: parentChildVe.boundsPx.y + innerVe.boundsPx.y });
}

export function isInsideTopLeftTriangle(localPos: Vector, rect: BoundingBox): boolean {
  const dx = localPos.x - rect.x;
  const dy = localPos.y - rect.y;
  if (dx < 0 || dy < 0 || dx > rect.w || dy > rect.h) { return false; }
  const size = Math.min(rect.w, rect.h);
  return (dx + dy) <= size;
}

export function isInsideBottomRightTriangle(localPos: Vector, rect: BoundingBox): boolean {
  const dx = (rect.x + rect.w) - localPos.x;
  const dy = (rect.y + rect.h) - localPos.y;
  if (dx < 0 || dy < 0 || dx > rect.w || dy > rect.h) { return false; }
  const size = Math.min(rect.w, rect.h);
  return (dx + dy) <= size;
}

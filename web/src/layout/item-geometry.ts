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

import { RESIZE_BOX_SIZE_PX, WIDTH_RESIZE_STRIP_PX } from "../constants";
import { BoundingBox, Dimensions } from "../util/geometry";
import { Hitbox, HitboxFlags, HitboxFns } from "./hitbox";


/**
 * Specifies the geometry of an item.
 */
export interface ItemGeometry {

  /**
   * The complete bounds of the visual element, relative to the containing visual element's childAreaBoundsPx.
   */
  boundsPx: BoundingBox,

  /**
   * The (outer) bounds of the part of the visual element that contains child visual elements.
   */
  viewportBoundsPx: BoundingBox | null,

  /**
   * Size of a 1x1 bl block in pixels. Not set in all cases.
   */
  blockSizePx: Dimensions,

  /**
   * Optional row/column metadata for the arranged visual element itself.
   * This is used in layouts like document/composite where container children
   * need row/col context even when they arrange as nested pages/tables/composites.
   */
  row?: number,
  col?: number,

  /**
   * Context-derived ordered list number for note rendering.
   */
  listItemNumber?: number | null,

  /**
   * If set, attachments are rendered using this block size (px), rather than the block size implied
   * by boundsPx. Used in arrangements (e.g. grid, justified) where items are scaled to fit a cell, but
   * attachments should remain at their natural size.
   */
  attachmentBlockSizePx?: number,

  /**
   * If set, the x position (px, relative to the left of boundsPx) of the right edge of the right-most attachment
   * slot, rather than the right edge of boundsPx. Attachments (and the attach drop target) are laid out right to
   * left from here.
   */
  attachmentAnchorRightPx?: number,

  /**
   * Hitboxes.
   * Higher index => higher precedence.
   * Hitbox boundsPx are relative to this item's boundsPx.
   */
  hitboxes: Array<Hitbox>,
}

/** Adds a width resize strip beside the content when the bottom-right resize corner may be out of reach. */
export function addWidthResizeHitboxMaybe(geometry: ItemGeometry): void {
  const hitboxes = geometry.hitboxes;
  const resizeIdx = hitboxes.findIndex(hb => hb.type == HitboxFlags.Resize);
  if (resizeIdx == -1) { return; }
  const { w, h } = geometry.boundsPx;
  // Stop above the corner and preserve its position in the hitbox order for table and composite hit handling.
  hitboxes.splice(resizeIdx, 0, HitboxFns.create(HitboxFlags.WidthResize, {
    x: w - WIDTH_RESIZE_STRIP_PX,
    y: 0,
    w: WIDTH_RESIZE_STRIP_PX,
    h: Math.max(0, h - RESIZE_BOX_SIZE_PX),
  }));
}

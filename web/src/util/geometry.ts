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

import { TouchOrMouseEvent } from "../input/state";
import { StoreContextModel } from "../store/StoreProvider";


export interface BoundingBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

export function boundingBoxFromPosSize(pos: Vector, size: Dimensions): BoundingBox {
  return {
    x: pos.x,
    y: pos.y,
    w: size.w,
    h: size.h
  };
}

export function cloneBoundingBox(boundingBox: BoundingBox | null): BoundingBox | null {
  if (boundingBox == null) { return null; }
  return ({
    x: boundingBox.x,
    y: boundingBox.y,
    w: boundingBox.w,
    h: boundingBox.h
  });
}

export function quantizeBoundingBox(boundingBox: BoundingBox): BoundingBox {
  return ({
    x: Math.round(boundingBox.x),
    y: Math.round(boundingBox.y),
    w: Math.round(boundingBox.w),
    h: Math.round(boundingBox.h)
  });
}

export function boundingBoxFromDOMRect(rect: DOMRect | null) {
  if (rect == null) { return null; }
  return ({
    x: rect.x,
    y: rect.y,
    w: rect.width,
    h: rect.height
  });
}

export let EMPTY_BOUNDING_BOX = { x: 0, y: 0, w: 0, h: 0 };

export function getBoundingBoxSize(boundingBox: BoundingBox): Dimensions {
  return ({ w: boundingBox.w, h: boundingBox.h });
}

export function getBoundingBoxTopLeft(boundingBox: BoundingBox): Vector {
  return ({ x: boundingBox.x, y: boundingBox.y });
}

export function zeroBoundingBoxTopLeft(boundingBox: BoundingBox): BoundingBox {
  return ({ x: 0.0, y: 0.0, w: boundingBox.w, h: boundingBox.h });
}

export function boundingBoxCenter(boundingBox: BoundingBox): Vector {
  return ({ x: boundingBox.x + boundingBox.w / 2.0, y: boundingBox.y + boundingBox.h / 2.0 });
}

export function compareBoundingBox(a: BoundingBox | null, b: BoundingBox | null): number {
  if (a == null && b != null) { return 1; }
  if (a != null && b == null) { return 1; }
  if (a == null && b == null) { return 0; }
  if (a!.x != b!.x) { return 1; }
  if (a!.y != b!.y) { return 1; }
  if (a!.w != b!.w) { return 1; }
  if (a!.h != b!.h) { return 1; }
  return 0;
}

export function offsetBoundingBoxTopLeftBy(boundingBox: BoundingBox, offset: Vector): BoundingBox {
  return ({
    x: boundingBox.x + offset.x,
    y: boundingBox.y + offset.y,
    w: boundingBox.w,
    h: boundingBox.h
  });
}

/**
 * Half-open: the top and left edges are inside, the bottom and right edges are not, so boxes that share an edge (e.g.
 * consecutive table or list rows) tile the area. Excluding both edges left the shared edge in neither box, a one pixel
 * line between rows where hits fell through to whatever was behind them.
 */
export function isInside(point: Vector, boundingBox: BoundingBox): boolean {
  return point.x >= boundingBox.x &&
    point.x < boundingBox.x + boundingBox.w &&
    point.y >= boundingBox.y &&
    point.y < boundingBox.y + boundingBox.h;
}

export function rectsIntersect(a: BoundingBox, b: BoundingBox): boolean {
  return !(a.x + a.w <= b.x ||
    b.x + b.w <= a.x ||
    a.y + a.h <= b.y ||
    b.y + b.h <= a.y);
}

export interface Vector {
  x: number;
  y: number;
}

export function cloneVector(vector: Vector | null): Vector | null {
  if (vector == null) { return null; }
  return {
    x: vector.x,
    y: vector.y
  };
}

export function compareVector(a: Vector, b: Vector): number {
  if (a.x != b.x) { return 1; }
  if (a.y != b.y) { return 1; }
  return 0;
}

export interface Dimensions {
  w: number;
  h: number;
}

export function cloneDimensions(dimensions: Dimensions | null): Dimensions | null {
  if (dimensions == null) { return null; }
  return {
    w: dimensions.w,
    h: dimensions.h
  };
}

export function compareDimensions(a: Dimensions | null, b: Dimensions | null): number {
  if (a == null && b != null) { return 1; }
  if (a != null && b == null) { return 1; }
  if (a == null && b == null) { return 0; }
  if (a!.w != b!.w) { return 1; }
  if (a!.h != b!.h) { return 1; }
  return 0;
}

function clientPxFromMouseEvent(ev: Pick<TouchOrMouseEvent, "clientX" | "clientY">): Vector {
  return { x: ev.clientX, y: ev.clientY };
}

export function desktopPxFromMouseEvent(ev: Pick<TouchOrMouseEvent, "clientX" | "clientY">, store: StoreContextModel): Vector {
  return vectorSubtract(
    clientPxFromMouseEvent(ev),
    { x: 0, y: store.topToolbarHeightPx() }
  );
}

export function vectorSubtract(a: Vector, b: Vector): Vector {
  return { x: a.x - b.x, y: a.y - b.y };
}

export function vectorAdd(a: Vector, b: Vector): Vector {
  return { x: a.x + b.x, y: a.y + b.y };
}

export function vectorDistance(a: Vector, b: Vector): number {
  return Math.sqrt((a.x - b.x) * (a.x - b.x) + (a.y - b.y) * (a.y - b.y));
}

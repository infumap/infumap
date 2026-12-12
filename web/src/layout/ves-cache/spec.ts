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
import { compareBoundingBox, compareDimensions } from "../../util/geometry";
import { panic } from "../../util/lang";
import { Uid } from "../../util/uid";
import { HitboxFns } from "../hitbox";
import { isWork } from "../../items/work-item";
import { AttachmentsOverflowMarker, MoveSourceOutline, NONE_VISUAL_ELEMENT, VisualElement, VisualElementSpec } from "../visual-element";

export function prepareVisualElementSpec(spec: VisualElementSpec): VisualElementSpec {
  if (spec.displayItemFingerprint) {
    panic("displayItemFingerprint is already set.");
  }
  const treeItemGroupId = spec.linkItemMaybe?.groupId ?? spec.displayItem.groupId ?? "";
  const field = (spec.actualLinkItemMaybe ?? spec.linkItemMaybe ?? spec.displayItem).field;
  const fieldFingerprint = field == null ? "" : `|field:${JSON.stringify(field)}`;
  // A work item drawn as its answer shows its run state in the corner triangle, so a run that leaves the answer alone
  // (queued, running, failed, made stale) must still redraw it.
  const workStandIn = [spec.actualLinkItemMaybe, spec.linkItemMaybe].find(item => item != null && isWork(item));
  const workFingerprint = workStandIn != null ? `|work:${ItemFns.getFingerprint(workStandIn)}` : "";
  return {
    ...spec,
    displayItemFingerprint: `${ItemFns.getFingerprint(spec.displayItem)}|group:${treeItemGroupId}${fieldFingerprint}${workFingerprint}`,
  };
}

export function cloneVisualElementSnapshot(ve: VisualElement): VisualElement {
  return {
    ...ve,
    resizingFromBoundsPx: ve.resizingFromBoundsPx ? { ...ve.resizingFromBoundsPx } : null,
    boundsPx: { ...ve.boundsPx },
    viewportBoundsPx: ve.viewportBoundsPx ? { ...ve.viewportBoundsPx } : null,
    childAreaBoundsPx: ve.childAreaBoundsPx ? { ...ve.childAreaBoundsPx } : null,
    tableBodyViewportBoundsPx: ve.tableBodyViewportBoundsPx ? { ...ve.tableBodyViewportBoundsPx } : null,
    tableRowBlockSizePx: ve.tableRowBlockSizePx ? { ...ve.tableRowBlockSizePx } : null,
    listViewportBoundsPx: ve.listViewportBoundsPx ? { ...ve.listViewportBoundsPx } : null,
    listChildAreaBoundsPx: ve.listChildAreaBoundsPx ? { ...ve.listChildAreaBoundsPx } : null,
    tableDimensionsPx: ve.tableDimensionsPx ? { ...ve.tableDimensionsPx } : null,
    blockSizePx: ve.blockSizePx ? { ...ve.blockSizePx } : null,
    cellSizePx: ve.cellSizePx ? { ...ve.cellSizePx } : null,
    hitboxes: ve.hitboxes.slice(),
    calendarMonthLayouts: (ve.calendarMonthLayouts ?? []).map(monthLayout => ({
      ...monthLayout,
      days: monthLayout.days.map(dayLayout => ({ ...dayLayout })),
    })),
    calendarMiniDayLayouts: (ve.calendarMiniDayLayouts ?? []).map(dayLayout => ({ ...dayLayout })),
    moveSourceOutlines: (ve.moveSourceOutlines ?? []).map(outline => ({ ...outline, boundsPx: { ...outline.boundsPx } })),
    calendarRangeLayouts: (ve.calendarRangeLayouts ?? []).map(rangeLayout => ({
      ...rangeLayout,
      segments: rangeLayout.segments.map(segment => ({ ...segment, boundsPx: { ...segment.boundsPx } })),
      endpointResizeBoundsPx: rangeLayout.endpointResizeBoundsPx
        ? { ...rangeLayout.endpointResizeBoundsPx }
        : null,
    })),
  };
}

function specValueOrDefault<T>(value: T | undefined, fallback: T): T {
  return typeof value === "undefined" ? fallback : value;
}

function sameUidMaybe(a: { id: Uid } | null | undefined, b: { id: Uid } | null | undefined): boolean {
  return (a?.id ?? null) === (b?.id ?? null);
}

function calendarMonthLayoutsEqual(
  a: VisualElement["calendarMonthLayouts"] | undefined,
  b: VisualElement["calendarMonthLayouts"] | undefined,
): boolean {
  const aLayouts = a ?? [];
  const bLayouts = b ?? [];
  if (aLayouts.length !== bLayouts.length) { return false; }
  for (let i = 0; i < aLayouts.length; ++i) {
    if (aLayouts[i].key !== bLayouts[i].key) { return false; }
    if (aLayouts[i].year !== bLayouts[i].year) { return false; }
    if (aLayouts[i].month !== bLayouts[i].month) { return false; }
    if (aLayouts[i].totalRows !== bLayouts[i].totalRows) { return false; }
    if (aLayouts[i].rowHeightPx !== bLayouts[i].rowHeightPx) { return false; }
    if (aLayouts[i].days.length !== bLayouts[i].days.length) { return false; }
    for (let j = 0; j < aLayouts[i].days.length; ++j) {
      const aDay = aLayouts[i].days[j];
      const bDay = bLayouts[i].days[j];
      if (aDay.day !== bDay.day) { return false; }
      if (aDay.rowStart !== bDay.rowStart) { return false; }
      if (aDay.rowCount !== bDay.rowCount) { return false; }
      if (aDay.topPx !== bDay.topPx) { return false; }
      if (aDay.heightPx !== bDay.heightPx) { return false; }
    }
  }
  return true;
}

function calendarMiniDayLayoutsEqual(
  a: VisualElement["calendarMiniDayLayouts"] | undefined,
  b: VisualElement["calendarMiniDayLayouts"] | undefined,
): boolean {
  const aLayouts = a ?? [];
  const bLayouts = b ?? [];
  if (aLayouts.length !== bLayouts.length) { return false; }
  for (let i = 0; i < aLayouts.length; ++i) {
    if (aLayouts[i].key !== bLayouts[i].key) { return false; }
    if (aLayouts[i].year !== bLayouts[i].year) { return false; }
    if (aLayouts[i].month !== bLayouts[i].month) { return false; }
    if (aLayouts[i].day !== bLayouts[i].day) { return false; }
    if (aLayouts[i].dayOfWeek !== bLayouts[i].dayOfWeek) { return false; }
    if (aLayouts[i].rowStart !== bLayouts[i].rowStart) { return false; }
    if (aLayouts[i].rowCount !== bLayouts[i].rowCount) { return false; }
    if (aLayouts[i].topPx !== bLayouts[i].topPx) { return false; }
    if (aLayouts[i].heightPx !== bLayouts[i].heightPx) { return false; }
  }
  return true;
}

function calendarRangeLayoutsEqual(
  a: VisualElement["calendarRangeLayouts"] | undefined,
  b: VisualElement["calendarRangeLayouts"] | undefined,
): boolean {
  const aLayouts = a ?? [];
  const bLayouts = b ?? [];
  if (aLayouts.length !== bLayouts.length) { return false; }
  for (let i = 0; i < aLayouts.length; ++i) {
    const aLayout = aLayouts[i];
    const bLayout = bLayouts[i];
    if (aLayout.itemId !== bLayout.itemId) { return false; }
    if (aLayout.rangeOwnerItemId !== bLayout.rangeOwnerItemId) { return false; }
    if (aLayout.dateTime !== bLayout.dateTime) { return false; }
    if (aLayout.endDateTime !== bLayout.endDateTime) { return false; }
    if (compareBoundingBox(aLayout.endpointResizeBoundsPx, bLayout.endpointResizeBoundsPx) !== 0) { return false; }
    if (aLayout.segments.length !== bLayout.segments.length) { return false; }
    for (let j = 0; j < aLayout.segments.length; ++j) {
      const aSegment = aLayout.segments[j];
      const bSegment = bLayout.segments[j];
      if (aSegment.year !== bSegment.year) { return false; }
      if (aSegment.month !== bSegment.month) { return false; }
      if (aSegment.startDay !== bSegment.startDay) { return false; }
      if (aSegment.endDay !== bSegment.endDay) { return false; }
      if (aSegment.startsAtRangeStart !== bSegment.startsAtRangeStart) { return false; }
      if (aSegment.endsAtRangeEnd !== bSegment.endsAtRangeEnd) { return false; }
      if (compareBoundingBox(aSegment.boundsPx, bSegment.boundsPx) !== 0) { return false; }
    }
  }
  return true;
}

function moveSourceOutlinesEqual(a: Array<MoveSourceOutline> | undefined, b: Array<MoveSourceOutline> | undefined): boolean {
  const aOutlines = a ?? [];
  const bOutlines = b ?? [];
  if (aOutlines.length !== bOutlines.length) { return false; }
  for (let i = 0; i < aOutlines.length; ++i) {
    if (aOutlines[i].listPageRowBand !== bOutlines[i].listPageRowBand) { return false; }
    if (aOutlines[i].slotIndex !== bOutlines[i].slotIndex) { return false; }
    if (compareBoundingBox(aOutlines[i].boundsPx, bOutlines[i].boundsPx) !== 0) { return false; }
  }
  return true;
}

function attachmentsOverflowMarkersEqual(a: AttachmentsOverflowMarker | null, b: AttachmentsOverflowMarker | null): boolean {
  if (a == null || b == null) { return a == b; }
  return a.rightX === b.rightX && a.centerY === b.centerY && a.blockSizePx === b.blockSizePx;
}

export function visualElementMatchesPreparedSpec(preparedSpec: VisualElementSpec, existingVe: VisualElement): boolean {
  if (existingVe.displayItemFingerprint !== preparedSpec.displayItemFingerprint) { return false; }
  if (existingVe.displayItem.id !== preparedSpec.displayItem.id) { return false; }
  if (!sameUidMaybe(existingVe.linkItemMaybe, specValueOrDefault(preparedSpec.linkItemMaybe, NONE_VISUAL_ELEMENT.linkItemMaybe))) { return false; }
  if (!sameUidMaybe(existingVe.actualLinkItemMaybe, specValueOrDefault(preparedSpec.actualLinkItemMaybe, NONE_VISUAL_ELEMENT.actualLinkItemMaybe))) { return false; }
  if (existingVe.flags !== specValueOrDefault(preparedSpec.flags, NONE_VISUAL_ELEMENT.flags)) { return false; }
  if (existingVe._arrangeFlags_useForPartialRearrangeOnly !== specValueOrDefault(preparedSpec._arrangeFlags_useForPartialRearrangeOnly, NONE_VISUAL_ELEMENT._arrangeFlags_useForPartialRearrangeOnly)) { return false; }
  if (compareBoundingBox(existingVe.resizingFromBoundsPx, NONE_VISUAL_ELEMENT.resizingFromBoundsPx) !== 0) { return false; }
  if (compareBoundingBox(existingVe.boundsPx, preparedSpec.boundsPx) !== 0) { return false; }
  if (compareBoundingBox(existingVe.viewportBoundsPx, specValueOrDefault(preparedSpec.viewportBoundsPx, NONE_VISUAL_ELEMENT.viewportBoundsPx)) !== 0) { return false; }
  if (compareBoundingBox(existingVe.childAreaBoundsPx, specValueOrDefault(preparedSpec.childAreaBoundsPx, NONE_VISUAL_ELEMENT.childAreaBoundsPx)) !== 0) { return false; }
  if (compareBoundingBox(existingVe.tableBodyViewportBoundsPx, specValueOrDefault(preparedSpec.tableBodyViewportBoundsPx, NONE_VISUAL_ELEMENT.tableBodyViewportBoundsPx)) !== 0) { return false; }
  if (compareDimensions(existingVe.tableRowBlockSizePx, specValueOrDefault(preparedSpec.tableRowBlockSizePx, NONE_VISUAL_ELEMENT.tableRowBlockSizePx)) !== 0) { return false; }
  if (compareBoundingBox(existingVe.listViewportBoundsPx, specValueOrDefault(preparedSpec.listViewportBoundsPx, NONE_VISUAL_ELEMENT.listViewportBoundsPx)) !== 0) { return false; }
  if (compareBoundingBox(existingVe.listChildAreaBoundsPx, specValueOrDefault(preparedSpec.listChildAreaBoundsPx, NONE_VISUAL_ELEMENT.listChildAreaBoundsPx)) !== 0) { return false; }
  if ((existingVe.listPageRowBand ?? null) !== (specValueOrDefault(preparedSpec.listPageRowBand, NONE_VISUAL_ELEMENT.listPageRowBand) ?? null)) { return false; }
  if (existingVe.listPagePinnedTopHeightPx !== specValueOrDefault(preparedSpec.listPagePinnedTopHeightPx, NONE_VISUAL_ELEMENT.listPagePinnedTopHeightPx)) { return false; }
  if (existingVe.listPagePinnedBottomHeightPx !== specValueOrDefault(preparedSpec.listPagePinnedBottomHeightPx, NONE_VISUAL_ELEMENT.listPagePinnedBottomHeightPx)) { return false; }
  if (existingVe.listPagePinnedTopContentHeightPx !== specValueOrDefault(preparedSpec.listPagePinnedTopContentHeightPx, NONE_VISUAL_ELEMENT.listPagePinnedTopContentHeightPx)) { return false; }
  if (existingVe.listPagePinnedBottomContentHeightPx !== specValueOrDefault(preparedSpec.listPagePinnedBottomContentHeightPx, NONE_VISUAL_ELEMENT.listPagePinnedBottomContentHeightPx)) { return false; }
  if (compareDimensions(existingVe.tableDimensionsPx, specValueOrDefault(preparedSpec.tableDimensionsPx, NONE_VISUAL_ELEMENT.tableDimensionsPx)) !== 0) { return false; }
  if ((existingVe.indentBl ?? null) !== (specValueOrDefault(preparedSpec.indentBl, NONE_VISUAL_ELEMENT.indentBl) ?? null)) { return false; }
  if (existingVe.hiddenAttachmentCount !== (preparedSpec.hiddenAttachmentCount ?? 0)) { return false; }
  if ((existingVe.tableColumnAlign ?? null) !== (specValueOrDefault(preparedSpec.tableColumnAlign, NONE_VISUAL_ELEMENT.tableColumnAlign) ?? null)) { return false; }
  if ((existingVe.tableWidthBl ?? null) !== (specValueOrDefault(preparedSpec.tableWidthBl, NONE_VISUAL_ELEMENT.tableWidthBl) ?? null)) { return false; }
  if (compareDimensions(existingVe.blockSizePx, specValueOrDefault(preparedSpec.blockSizePx, NONE_VISUAL_ELEMENT.blockSizePx)) !== 0) { return false; }
  if (existingVe.lineItemTextRightPaddingPx !== specValueOrDefault(preparedSpec.lineItemTextRightPaddingPx, NONE_VISUAL_ELEMENT.lineItemTextRightPaddingPx)) { return false; }
  if (compareDimensions(existingVe.cellSizePx, specValueOrDefault(preparedSpec.cellSizePx, NONE_VISUAL_ELEMENT.cellSizePx)) !== 0) { return false; }
  if ((existingVe.row ?? null) !== (specValueOrDefault(preparedSpec.row, NONE_VISUAL_ELEMENT.row) ?? null)) { return false; }
  if ((existingVe.col ?? null) !== (specValueOrDefault(preparedSpec.col, NONE_VISUAL_ELEMENT.col) ?? null)) { return false; }
  if ((existingVe.numRows ?? null) !== (specValueOrDefault(preparedSpec.numRows, NONE_VISUAL_ELEMENT.numRows) ?? null)) { return false; }
  if ((existingVe.catalogScale ?? null) !== (specValueOrDefault(preparedSpec.catalogScale, NONE_VISUAL_ELEMENT.catalogScale) ?? null)) { return false; }
  if (HitboxFns.ArrayCompare(existingVe.hitboxes, specValueOrDefault(preparedSpec.hitboxes, NONE_VISUAL_ELEMENT.hitboxes)) !== 0) { return false; }
  if (!calendarMonthLayoutsEqual(existingVe.calendarMonthLayouts, specValueOrDefault(preparedSpec.calendarMonthLayouts, NONE_VISUAL_ELEMENT.calendarMonthLayouts))) { return false; }
  if (!calendarMiniDayLayoutsEqual(existingVe.calendarMiniDayLayouts, specValueOrDefault(preparedSpec.calendarMiniDayLayouts, NONE_VISUAL_ELEMENT.calendarMiniDayLayouts))) { return false; }
  if (!calendarRangeLayoutsEqual(existingVe.calendarRangeLayouts, specValueOrDefault(preparedSpec.calendarRangeLayouts, NONE_VISUAL_ELEMENT.calendarRangeLayouts))) { return false; }
  if (!moveSourceOutlinesEqual(existingVe.moveSourceOutlines, specValueOrDefault(preparedSpec.moveSourceOutlines, NONE_VISUAL_ELEMENT.moveSourceOutlines))) { return false; }
  if ((existingVe.parentPath ?? null) !== (specValueOrDefault(preparedSpec.parentPath, NONE_VISUAL_ELEMENT.parentPath) ?? null)) { return false; }
  if ((existingVe.evaluatedTitle ?? null) !== (specValueOrDefault(preparedSpec.evaluatedTitle, NONE_VISUAL_ELEMENT.evaluatedTitle) ?? null)) { return false; }
  if ((existingVe.listItemNumber ?? null) !== (specValueOrDefault(preparedSpec.listItemNumber, NONE_VISUAL_ELEMENT.listItemNumber) ?? null)) { return false; }
  if ((existingVe.attachmentBlockSizePx ?? null) !== (specValueOrDefault(preparedSpec.attachmentBlockSizePx, NONE_VISUAL_ELEMENT.attachmentBlockSizePx) ?? null)) { return false; }
  if ((existingVe.attachmentAnchorRightPx ?? null) !== (specValueOrDefault(preparedSpec.attachmentAnchorRightPx, NONE_VISUAL_ELEMENT.attachmentAnchorRightPx) ?? null)) { return false; }
  if (!attachmentsOverflowMarkersEqual(existingVe.attachmentsOverflowMarkerPx, specValueOrDefault(preparedSpec.attachmentsOverflowMarkerPx, NONE_VISUAL_ELEMENT.attachmentsOverflowMarkerPx))) { return false; }

  return true;
}

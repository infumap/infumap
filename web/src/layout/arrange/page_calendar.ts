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

import { LinkFns, LinkItem, isLink, asLinkItem, StandInItem } from "../../items/link-item";
import { isRating } from "../../items/rating-item";
import { ArrangeAlgorithm, PageItem, asPageItem, isPage } from "../../items/page-item";
import { ItemFns } from "../../items/base/item-polymorphism";
import { StoreContextModel } from "../../store/StoreProvider";
import { ItemGeometry } from "../item-geometry";
import { CalendarRangeLayout, CalendarRangeSegmentLayout, VeFns, VisualElementFlags, VisualElementPath, VisualElementRelationships, VisualElementSpec } from "../visual-element";
import { arrangeItem, ArrangeItemFlags, arrangedItemIsInOverlaySelection, getCommonVisualElementFlags } from "./item";
import { VesCache } from "../ves-cache";
import { arrangeCellPopupPath, calcSpatialPopupGeometry } from "./popup";
import { itemState } from "../../store/ItemState";
import { getVePropertiesForItem } from "./util";
import { NATURAL_BLOCK_SIZE_PX, CALENDAR_DAY_ROW_HEIGHT_BL, LINE_HEIGHT_PX, CALENDAR_DAY_LABEL_LEFT_MARGIN_PX, MIN_DETAILED_CHILD_SCALE, MIN_NON_ROOT_LIST_PAGE_SCALE, LINK_TRIANGLE_SIZE_PX } from "../../constants";
import { isComposite } from "../../items/composite-item";
import { initiateLoadChildItemsMaybe } from "../load";
import { HitboxFns, HitboxFlags } from "../hitbox";
import { compareOrderings } from "../../util/ordering";
import { BoundingBox, cloneBoundingBox, zeroBoundingBoxTopLeft } from "../../util/geometry";
import {
  calculateCalendarWindowForPage,
  calcCalendarRootChildAreaHeightPx,
  calculateCalendarDimensions,
  calculateCalendarPreviewDimensions,
  calculateCalendarPreviewVerticalLayout,
  calculateCalendarMiniDayLayouts,
  calculateCalendarMonthLayouts,
  calculateCalendarRangeMonthSegments,
  calculateCalendarVerticalLayout,
  CalendarDate,
  calendarDateFromDateTime,
  calendarMiniTitleHeightPx,
  calendarMiniTitleTopPx,
  calendarDateKey,
  calendarDayDifference,
  compareCalendarDates,
  CALENDAR_LAYOUT_CONSTANTS,
  getCalendarDayMetrics,
  getCalendarMiniRowHeightPx,
  getCalendarDividerCenterPx,
  getCalendarMonthLeftPx,
  getCalendarMonthWidthPx,
  isCalendarMonthVisible,
  moveCalendarDateTimeRangeToStart,
} from "../../util/calendar-layout";
import { Item, ItemType } from "../../items/base/item";
import { getMovingTreeItemInParentMaybe } from "./util";
import { movingItemCellBoundsInPagePx } from "./moving";
import { linkHasTriangle, linkTriangleHitbox } from "../link-triangle";
import { getMonthInfo } from "../../util/time";
import { asAttachmentsItem, calcSpatialAttachmentStripWidthPx, isAttachmentsItem } from "../../items/base/attachments-item";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { attachmentsStripWidthBl, planItemAttachments } from "./attachments";

function openPopupHitboxes(
  popupClickAreaBoundsPx: { x: number, y: number, w: number, h: number },
  excludeLinkTriangle: boolean,
): Array<ReturnType<typeof HitboxFns.create>> {
  if (!excludeLinkTriangle) {
    return [HitboxFns.create(HitboxFlags.OpenPopup, popupClickAreaBoundsPx)];
  }

  const triangleSizePx = LINK_TRIANGLE_SIZE_PX + 2;
  const rightBoundsPx = {
    x: popupClickAreaBoundsPx.x + triangleSizePx,
    y: popupClickAreaBoundsPx.y,
    w: Math.max(0, popupClickAreaBoundsPx.w - triangleSizePx),
    h: popupClickAreaBoundsPx.h,
  };
  const lowerLeftBoundsPx = {
    x: popupClickAreaBoundsPx.x,
    y: popupClickAreaBoundsPx.y + triangleSizePx,
    w: Math.min(triangleSizePx, popupClickAreaBoundsPx.w),
    h: Math.max(0, popupClickAreaBoundsPx.h - triangleSizePx),
  };

  const result: Array<ReturnType<typeof HitboxFns.create>> = [];
  if (rightBoundsPx.w > 0 && rightBoundsPx.h > 0) {
    result.push(HitboxFns.create(HitboxFlags.OpenPopup, rightBoundsPx));
  }
  if (lowerLeftBoundsPx.w > 0 && lowerLeftBoundsPx.h > 0) {
    result.push(HitboxFns.create(HitboxFlags.OpenPopup, lowerLeftBoundsPx));
  }
  return result;
}

function calendarItemHitboxes(
  displayItem: Item,
  linkItemMaybe: StandInItem | null,
  innerBoundsPx: { x: number, y: number, w: number, h: number },
  clickAreaBoundsPx: { x: number, y: number, w: number, h: number },
  popupClickAreaBoundsPx: { x: number, y: number, w: number, h: number },
): Array<ReturnType<typeof HitboxFns.create>> {
  const showLinkSettingsTriangle = linkHasTriangle(linkItemMaybe);
  const hitboxes = isRating(displayItem)
    ? [
      HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
      HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
    ]
    : [
      HitboxFns.create(HitboxFlags.Click, clickAreaBoundsPx),
      ...openPopupHitboxes(popupClickAreaBoundsPx, showLinkSettingsTriangle),
      HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
    ];

  if (showLinkSettingsTriangle) {
    hitboxes.push(linkTriangleHitbox());
  }

  return hitboxes;
}

/**
 * The attachments of an item in a calendar page are laid out as for a spatial item, right to left from its top right
 * corner, but inside its line, centred on it, rather than straddling its top edge: the item above is directly there.
 * They are sized to the line. Their bounds are relative to the item, as for a spatial item, so hit testing and popup
 * placement treat them as such, but the line item components don't draw attachments, so the page draws them
 * (CalendarItemAttachments). The item's text stops short of them, and the strip they occupy, plus one free slot, is
 * where other items can be dropped to attach them.
 */
function arrangeCalendarItemAttachments(
  store: StoreContextModel,
  displayItem: Item,
  itemVePath: VisualElementPath,
  itemSpec: VisualElementSpec,
): Array<VisualElementPath> {
  if (!isAttachmentsItem(displayItem)) { return []; }
  const attachmentIds = asAttachmentsItem(displayItem).computed_attachments;
  const itemBoundsPx = itemSpec.boundsPx;
  const attachmentBlockSizePx = itemBoundsPx.h;
  const iconBlockWidthPx = itemSpec.blockSizePx?.w ?? attachmentBlockSizePx;
  // The first block shows the item's icon (which opens it), so is left free.
  const availableWidthPx = Math.max(0, itemBoundsPx.w - iconBlockWidthPx);
  if (attachmentBlockSizePx <= 0 || availableWidthPx < attachmentBlockSizePx) { return []; }

  itemSpec.attachmentBlockSizePx = attachmentBlockSizePx;
  if (itemCanEdit(displayItem)) {
    const stripWidthPx = calcSpatialAttachmentStripWidthPx(availableWidthPx, attachmentBlockSizePx, attachmentIds.length);
    itemSpec.hitboxes = [
      ...(itemSpec.hitboxes ?? []),
      HitboxFns.create(HitboxFlags.Attach, {
        x: itemBoundsPx.w - stripWidthPx,
        y: 0,
        w: stripWidthPx,
        h: itemBoundsPx.h,
      }),
    ];
  }
  if (attachmentIds.length == 0) { return []; }

  // Laid out in the part of the item right of the icon block, then shifted into place.
  const planned = planItemAttachments(
    store, attachmentIds, { w: 1, h: 1 }, { x: 0, y: 0, w: availableWidthPx, h: itemBoundsPx.h }, itemVePath,
    attachmentBlockSizePx);
  const dx = iconBlockWidthPx;
  const dy = attachmentBlockSizePx / 2;
  const paths: Array<VisualElementPath> = [];
  for (const attachment of planned.attachments) {
    const boundsPx = attachment.spec.boundsPx;
    attachment.spec.boundsPx = { ...boundsPx, x: boundsPx.x + dx, y: boundsPx.y + dy };
    VesCache.arrange.writeVisualElement(attachment.spec, attachment.relationships, attachment.path);
    paths.push(attachment.path);
  }
  const marker = planned.overflowMarkerPx;
  itemSpec.attachmentsOverflowMarkerPx = marker == null
    ? null
    : { ...marker, rightX: marker.rightX + dx, centerY: marker.centerY + dy };
  itemSpec.lineItemTextRightPaddingPx = (itemSpec.lineItemTextRightPaddingPx ?? 0) +
    attachmentsStripWidthBl(attachmentIds, availableWidthPx / attachmentBlockSizePx) * attachmentBlockSizePx;
  return paths;
}

function miniCalendarHostScale(
  store: StoreContextModel,
  parentPath: VisualElementPath,
  geometry: ItemGeometry,
): number {
  const parentItem = itemState.get(VeFns.veidFromPath(parentPath).itemId);
  if (parentItem != null &&
    isPage(parentItem) &&
    asPageItem(parentItem).arrangeAlgorithm == ArrangeAlgorithm.List) {
    const proportionalListScale = geometry.viewportBoundsPx!.w / store.desktopMainAreaBoundsPx().w;
    return Math.max(MIN_NON_ROOT_LIST_PAGE_SCALE, proportionalListScale);
  }
  const geometryScale = geometry.blockSizePx?.h
    ? geometry.blockSizePx.h / NATURAL_BLOCK_SIZE_PX.h
    : 1.0;
  return Math.max(0.001, geometryScale);
}

const CALENDAR_RANGE_RESIZE_HITBOX_HEIGHT_PX = 6;

function calendarRangeEndpointBounds(
  x: number,
  width: number,
  endpointBottomPx: number,
  scale: number = 1.0,
): BoundingBox {
  const heightPx = CALENDAR_RANGE_RESIZE_HITBOX_HEIGHT_PX * scale;
  return {
    x,
    y: endpointBottomPx - heightPx / 2,
    w: width,
    h: heightPx,
  };
}

function calendarRangeResizeHitboxes(
  rangeLayouts: ReadonlyArray<CalendarRangeLayout>,
  yOffsetPx: number = 0,
): Array<ReturnType<typeof HitboxFns.create>> {
  const existingRanges = rangeLayouts.filter(rangeLayout =>
    rangeLayout.endDateTime != null &&
    compareCalendarDates(
      calendarDateFromDateTime(rangeLayout.endDateTime),
      calendarDateFromDateTime(rangeLayout.dateTime),
    ) > 0,
  );
  const resizeLayouts = rangeLayouts.filter(rangeLayout => {
    if (rangeLayout.endpointResizeBoundsPx == null) { return false; }
    if (rangeLayout.endDateTime != null) { return true; }

    const startDate = calendarDateFromDateTime(rangeLayout.dateTime);
    return !existingRanges.some(existingRange =>
      compareCalendarDates(startDate, calendarDateFromDateTime(existingRange.dateTime)) >= 0 &&
      compareCalendarDates(startDate, calendarDateFromDateTime(existingRange.endDateTime!)) <= 0,
    );
  });

  // scanHitboxes keeps the first matching metadata when endpoints coincide.
  // The shorter range is more specific, so its end remains adjustable inside a longer range.
  resizeLayouts.sort((a, b) => {
    if (a.endDateTime == null || b.endDateTime == null) {
      if (a.endDateTime == null && b.endDateTime != null) { return 1; }
      if (b.endDateTime == null && a.endDateTime != null) { return -1; }
    } else {
      const aDuration = calendarDayDifference(
        calendarDateFromDateTime(a.dateTime), calendarDateFromDateTime(a.endDateTime));
      const bDuration = calendarDayDifference(
        calendarDateFromDateTime(b.dateTime), calendarDateFromDateTime(b.endDateTime));
      if (aDuration != bDuration) { return aDuration - bDuration; }
    }
    return a.itemId.localeCompare(b.itemId);
  });

  return resizeLayouts.flatMap(rangeLayout => {
    if (rangeLayout.endpointResizeBoundsPx == null) { return []; }
    return [HitboxFns.create(
      HitboxFlags.CalendarRangeResize,
      {
        ...rangeLayout.endpointResizeBoundsPx,
        y: rangeLayout.endpointResizeBoundsPx.y + yOffsetPx,
      },
      HitboxFns.createMeta({
        calendarRangeItemId: rangeLayout.rangeOwnerItemId,
        calendarRangeOccurrenceItemId: rangeLayout.itemId,
        calendarRangeStartDateTime: rangeLayout.dateTime,
      }),
    )];
  });
}

function isLastCalendarLinkOccurrence(child: LinkItem, siblingIds: ReadonlyArray<string>): boolean {
  const linkToId = LinkFns.getLinkToId(child);
  for (const siblingId of siblingIds) {
    const sibling = itemState.get(siblingId);
    if (sibling == null || !isLink(sibling) || sibling.id == child.id ||
      LinkFns.getLinkToId(asLinkItem(sibling)) != linkToId) {
      continue;
    }
    const dateComparison = compareCalendarDates(
      calendarDateFromDateTime(sibling.dateTime),
      calendarDateFromDateTime(child.dateTime),
    );
    if (dateComparison > 0) { return false; }
    if (dateComparison < 0) { continue; }
    const orderingComparison = compareOrderings(sibling.ordering, child.ordering);
    if (orderingComparison > 0 || (orderingComparison == 0 && sibling.id > child.id)) {
      return false;
    }
  }
  return true;
}

function calendarRangeValues(
  store: StoreContextModel,
  child: Item,
  siblingIds: ReadonlyArray<string>,
  lastVisibleDate: CalendarDate | null,
): { ownerItem: Item, endDateTime: number | null } | null {
  if (!isLink(child)) {
    return { ownerItem: child, endDateTime: child.endDateTime };
  }

  const link = asLinkItem(child);
  if (!isLastCalendarLinkOccurrence(link, siblingIds)) { return null; }
  const ownerItem = itemState.get(LinkFns.getLinkToId(link));
  if (ownerItem == null) {
    // Only links on visible days are arranged, which loads their targets. The range of a link on an earlier day may
    // still reach a visible day, and is known only once its target is loaded.
    if (lastVisibleDate != null &&
      compareCalendarDates(calendarDateFromDateTime(link.dateTime), lastVisibleDate) <= 0) {
      getVePropertiesForItem(store, link);
    }
    return null;
  }
  if (isLink(ownerItem)) { return null; }
  return {
    ownerItem,
    endDateTime: moveCalendarDateTimeRangeToStart(
      ownerItem.dateTime,
      ownerItem.endDateTime,
      child.dateTime,
    ).endDateTime,
  };
}

function arrangeMiniCalendarPage(
  store: StoreContextModel,
  displayItem_pageWithChildren: PageItem,
  linkItemMaybe_pageWithChildren: StandInItem | null,
  pageWithChildrenVePath: VisualElementPath,
  geometry: ItemGeometry,
  flags: ArrangeItemFlags,
  pageSpec: VisualElementSpec,
  pageRelationships: VisualElementRelationships,
  highlightedPath: VisualElementPath | null,
  movingItemInThisPage: Item | null,
): void {
  const childAreaBoundsPx = pageSpec.childAreaBoundsPx!;
  const hostScale = miniCalendarHostScale(store, pageSpec.parentPath!, geometry);
  const baseRowHeightPx = LINE_HEIGHT_PX * hostScale;
  const blockSizePx = {
    w: NATURAL_BLOCK_SIZE_PX.w * hostScale,
    h: NATURAL_BLOCK_SIZE_PX.h * hostScale,
  };
  const lineItemTextRightPaddingPx = 6;
  const leftRightMarginPx = CALENDAR_LAYOUT_CONSTANTS.LEFT_RIGHT_MARGIN * hostScale;
  const dayLabelWidthPx = CALENDAR_DAY_LABEL_LEFT_MARGIN_PX * hostScale;
  const itemLeftPaddingPx = 2 * hostScale;
  const columnLeftPx = leftRightMarginPx;
  const columnWidthPx = Math.max(0, childAreaBoundsPx.w - leftRightMarginPx * 2);
  const itemWidthPx = Math.max(0, columnWidthPx - dayLabelWidthPx - itemLeftPaddingPx);
  const calendarItemLeftPx = columnLeftPx + dayLabelWidthPx + itemLeftPaddingPx;
  const effectiveItemWidthPx = Math.max(0, itemWidthPx - 2 * hostScale);
  const titleBoundsPx = {
    x: leftRightMarginPx,
    y: calendarMiniTitleTopPx(baseRowHeightPx),
    w: columnWidthPx,
    h: calendarMiniTitleHeightPx(baseRowHeightPx),
  };
  pageSpec.hitboxes = [
    ...(pageSpec.hitboxes ?? []).filter(hitbox =>
      !(hitbox.type & (
        HitboxFlags.Click |
        HitboxFlags.Move |
        HitboxFlags.OpenPopup |
        HitboxFlags.ShowPointer |
        HitboxFlags.ContentEditable
      ))
    ),
    HitboxFns.create(HitboxFlags.Move, titleBoundsPx),
    HitboxFns.create(HitboxFlags.Click, titleBoundsPx, HitboxFns.createMeta({ openActualItem: true })),
  ];

  const calendarChildren: Array<Item> = [];
  const itemsByDate = new Map<string, Array<Item>>();
  for (const childId of displayItem_pageWithChildren.computed_children) {
    const child = itemState.get(childId);
    if (child == null) { continue; }
    if (movingItemInThisPage && child.id === movingItemInThisPage.id) { continue; }
    calendarChildren.push(child);

    const itemDate = new Date(child.dateTime * 1000);
    const dateKey = calendarDateKey(itemDate.getFullYear(), itemDate.getMonth() + 1, itemDate.getDate());
    if (!itemsByDate.has(dateKey)) {
      itemsByDate.set(dateKey, []);
    }
    itemsByDate.get(dateKey)!.push(child);
  }

  itemsByDate.forEach((items) => {
    items.sort((a, b) => {
      const cmp = compareOrderings(a.ordering, b.ordering);
      if (cmp !== 0) return cmp;
      return a.id < b.id ? -1 : (a.id > b.id ? 1 : 0);
    });
  });

  const itemCountsByDate = new Map<string, number>();
  itemsByDate.forEach((items, dateKey) => {
    itemCountsByDate.set(dateKey, items.length);
  });

  const calendarMiniDayLayouts = calculateCalendarMiniDayLayouts(
    childAreaBoundsPx,
    itemCountsByDate,
    baseRowHeightPx,
  );
  const rowHeightPx = getCalendarMiniRowHeightPx(calendarMiniDayLayouts, baseRowHeightPx);
  const visibleDateKeys = new Set(calendarMiniDayLayouts.map(dayLayout => dayLayout.key));
  const calendarChildPaths: Array<VisualElementPath> = [];
  const itemBoundsById = new Map<string, BoundingBox>();

  for (const dayLayout of calendarMiniDayLayouts) {
    const itemsForDate = itemsByDate.get(dayLayout.key) ?? [];
    if (!visibleDateKeys.has(dayLayout.key)) { continue; }

    itemsForDate.forEach((childItem, stackIndex) => {
      const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, childItem);

      if (isComposite(displayItem)) {
        initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem, linkItemMaybe));
      }

      const visibleItemHeight = Math.min(rowHeightPx, blockSizePx.h);
      const itemTopInset = Math.min(hostScale, Math.max(0, visibleItemHeight * 0.2));
      const arrangedItemHeight = Math.max(0, visibleItemHeight - itemTopInset);
      const boundsPx = {
        x: calendarItemLeftPx,
        y: dayLayout.topPx + stackIndex * rowHeightPx + itemTopInset,
        w: effectiveItemWidthPx,
        h: arrangedItemHeight,
      };
      itemBoundsById.set(childItem.id, boundsPx);
      const innerBoundsPx = {
        x: 0,
        y: 0,
        w: effectiveItemWidthPx,
        h: arrangedItemHeight,
      };
      const effectiveWidthBl = blockSizePx.w > 0 ? Math.floor(effectiveItemWidthPx / blockSizePx.w) : 0;
      const clickAreaBoundsPx = effectiveWidthBl > 1 ? {
        x: blockSizePx.w,
        y: 0,
        w: Math.max(0, effectiveItemWidthPx - blockSizePx.w),
        h: arrangedItemHeight,
      } : {
        x: 0,
        y: 0,
        w: effectiveItemWidthPx,
        h: arrangedItemHeight,
      };
      const popupClickAreaBoundsPx = {
        x: 0,
        y: 0,
        w: Math.min(blockSizePx.w, effectiveItemWidthPx),
        h: arrangedItemHeight,
      };

      const childPath = VeFns.addVeidToPath(VeFns.veidFromItems(displayItem, linkItemMaybe), pageWithChildrenVePath);
      const isChildHighlighted = highlightedPath !== null && highlightedPath === childPath;
      const calendarItemVeSpec: VisualElementSpec = {
        displayItem,
        linkItemMaybe,
        actualLinkItemMaybe: linkItemMaybe,
        flags: VisualElementFlags.LineItem |
          VisualElementFlags.DisableLineItemExpand |
          (isChildHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None),
        _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
        boundsPx,
        hitboxes: calendarItemHitboxes(displayItem, linkItemMaybe, innerBoundsPx, clickAreaBoundsPx, popupClickAreaBoundsPx),
        parentPath: pageWithChildrenVePath,
        col: 0,
        row: dayLayout.rowStart + stackIndex,
        blockSizePx,
        lineItemTextRightPaddingPx,
      };

      const attachmentsPaths = arrangeCalendarItemAttachments(store, displayItem, childPath, calendarItemVeSpec);
      VesCache.arrange.writeVisualElement(calendarItemVeSpec, { attachmentsPaths }, childPath);
      calendarChildPaths.push(childPath);
    });
  }

  const lastVisibleDayLayout = calendarMiniDayLayouts[calendarMiniDayLayouts.length - 1] ?? null;
  const lastVisibleDate = lastVisibleDayLayout == null
    ? null
    : { year: lastVisibleDayLayout.year, month: lastVisibleDayLayout.month, day: lastVisibleDayLayout.day };
  const calendarRangeLayouts: Array<CalendarRangeLayout> = [];
  for (const child of calendarChildren) {
    const rangeValues = calendarRangeValues(
      store, child, displayItem_pageWithChildren.computed_children, lastVisibleDate);
    if (rangeValues == null) { continue; }
    const { ownerItem: rangeOwnerItem, endDateTime } = rangeValues;
    const itemBounds = itemBoundsById.get(child.id) ?? null;
    if (endDateTime == null) {
      if (itemBounds == null) { continue; }
      calendarRangeLayouts.push({
        itemId: child.id,
        rangeOwnerItemId: rangeOwnerItem.id,
        dateTime: child.dateTime,
        endDateTime: null,
        segments: [],
        endpointResizeBoundsPx: calendarRangeEndpointBounds(
          itemBounds.x,
          itemBounds.w,
          itemBounds.y + itemBounds.h,
          hostScale,
        ),
      });
      continue;
    }

    const startDate = calendarDateFromDateTime(child.dateTime);
    const endDate = calendarDateFromDateTime(endDateTime);
    const visibleRangeDays = calendarMiniDayLayouts.filter(dayLayout => {
      const date = { year: dayLayout.year, month: dayLayout.month, day: dayLayout.day };
      return compareCalendarDates(date, startDate) >= 0 && compareCalendarDates(date, endDate) <= 0;
    });
    if (visibleRangeDays.length == 0) { continue; }

    const segments: Array<CalendarRangeSegmentLayout> = [];
    for (const dayLayout of visibleRangeDays) {
      const date = { year: dayLayout.year, month: dayLayout.month, day: dayLayout.day };
      const previous = segments[segments.length - 1];
      if (previous != null && previous.year == dayLayout.year && previous.month == dayLayout.month) {
        previous.endDay = dayLayout.day;
        previous.endsAtRangeEnd = compareCalendarDates(date, endDate) == 0;
        previous.boundsPx.h = dayLayout.topPx + dayLayout.heightPx - previous.boundsPx.y;
        continue;
      }

      const startsAtRangeStart = compareCalendarDates(date, startDate) == 0;
      const segmentTopPx = dayLayout.topPx;
      segments.push({
        year: dayLayout.year,
        month: dayLayout.month,
        startDay: dayLayout.day,
        endDay: dayLayout.day,
        startsAtRangeStart,
        endsAtRangeEnd: compareCalendarDates(date, endDate) == 0,
        boundsPx: {
          x: columnLeftPx,
          y: segmentTopPx,
          w: columnWidthPx,
          h: dayLayout.topPx + dayLayout.heightPx - segmentTopPx,
        },
      });
    }

    const endSegment = segments.find(segment => segment.endsAtRangeEnd) ?? null;
    calendarRangeLayouts.push({
      itemId: child.id,
      rangeOwnerItemId: rangeOwnerItem.id,
      dateTime: child.dateTime,
      endDateTime,
      segments,
      endpointResizeBoundsPx: endSegment == null
        ? null
        : calendarRangeEndpointBounds(
          endSegment.boundsPx.x,
          endSegment.boundsPx.w,
          endSegment.boundsPx.y + endSegment.boundsPx.h,
          hostScale,
        ),
    });
  }

  pageSpec.calendarMonthLayouts = [];
  pageSpec.calendarMiniDayLayouts = calendarMiniDayLayouts;
  pageSpec.calendarRangeLayouts = calendarRangeLayouts;
  pageSpec.hitboxes = [
    ...(pageSpec.hitboxes ?? []),
    ...calendarRangeResizeHitboxes(calendarRangeLayouts),
  ];
  pageSpec.blockSizePx = blockSizePx;

  if (movingItemInThisPage) {
    const movingItemDimensionsBl = ItemFns.calcSpatialDimensionsBl(movingItemInThisPage);
    const scrollVeid = VeFns.veidFromItems(displayItem_pageWithChildren, linkItemMaybe_pageWithChildren);
    const movingItemBoundsPx = movingItemCellBoundsInPagePx(
      store,
      pageWithChildrenVePath,
      geometry,
      childAreaBoundsPx,
      scrollVeid,
      {
        w: movingItemDimensionsBl.w * blockSizePx.w,
        h: movingItemDimensionsBl.h * blockSizePx.h,
      },
      flags,
    );
    const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, movingItemInThisPage);
    const movingItemPath = VeFns.addVeidToPath(VeFns.veidFromItems(displayItem, linkItemMaybe), pageWithChildrenVePath);
    const movingItemVeSpec: VisualElementSpec = {
      displayItem,
      linkItemMaybe,
      actualLinkItemMaybe: linkItemMaybe,
      flags: VisualElementFlags.Moving,
      _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.IsMoving,
      boundsPx: movingItemBoundsPx,
      hitboxes: [],
      parentPath: pageWithChildrenVePath,
      col: 0,
      row: 0,
      blockSizePx,
      lineItemTextRightPaddingPx,
    };

    VesCache.arrange.writeVisualElement(movingItemVeSpec, {}, movingItemPath);
    calendarChildPaths.push(movingItemPath);
  }

  pageRelationships.childrenPaths = calendarChildPaths;
}


export function arrange_calendar_page(
  store: StoreContextModel,
  parentPath: VisualElementPath,
  displayItem_pageWithChildren: PageItem,
  linkItemMaybe_pageWithChildren: StandInItem | null,
  actualLinkItemMaybe_pageWithChildren: StandInItem | null,
  geometry: ItemGeometry,
  flags: ArrangeItemFlags): { spec: VisualElementSpec, relationships: VisualElementRelationships } {

  const pageWithChildrenVeid = VeFns.veidFromItems(displayItem_pageWithChildren, linkItemMaybe_pageWithChildren ? linkItemMaybe_pageWithChildren : actualLinkItemMaybe_pageWithChildren);
  const pageWithChildrenVePath = VeFns.addVeidToPath(pageWithChildrenVeid, parentPath);

  const movingItemInThisPage = getMovingTreeItemInParentMaybe(displayItem_pageWithChildren.id);

  const isFull = geometry.boundsPx.h == store.desktopMainAreaBoundsPx().h;
  if (isFull) {
    VesCache.titles.pushTopTitledPage(pageWithChildrenVePath);
  }

  // Nested calendars, including dock items and pages carrying the generic embedded-interactive flag,
  // use the interactive mini-calendar. Only actual navigation roots use the full calendar layout.
  const rendersAsTranslucentPage =
    !(flags & (
      ArrangeItemFlags.IsTopRoot |
      ArrangeItemFlags.IsPopupRoot |
      ArrangeItemFlags.IsListPageMainRoot
    ));

  // A preview (e.g. the selected item of a translucent list page) is a miniature of the full size page, at this scale
  // (see calculateCalendarPreviewVerticalLayout).
  const previewScale = flags & ArrangeItemFlags.IsPreview
    ? geometry.blockSizePx.w / NATURAL_BLOCK_SIZE_PX.w
    : null;

  const childAreaBoundsPx = (() => {
    let result = zeroBoundingBoxTopLeft(cloneBoundingBox(geometry.viewportBoundsPx!)!);
    if (rendersAsTranslucentPage) {
      result.h = geometry.viewportBoundsPx!.h;
      return result;
    }

    if (previewScale != null) {
      result.h = calcCalendarRootChildAreaHeightPx(geometry.viewportBoundsPx!.h / previewScale) * previewScale;
      return result;
    }

    // For popup, always scale to fit exactly (no scrollbars)
    if (flags & ArrangeItemFlags.IsPopupRoot) {
      result.h = Math.round(geometry.viewportBoundsPx!.h);
      return result;
    }

    result.h = calcCalendarRootChildAreaHeightPx(geometry.viewportBoundsPx!.h);
    return result;
  })();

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
      (isHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None) |
      (isSelectionHighlighted ? VisualElementFlags.SelectionHighlighted : VisualElementFlags.None),
    _arrangeFlags_useForPartialRearrangeOnly: flags,
    boundsPx: geometry.boundsPx,
    viewportBoundsPx: geometry.viewportBoundsPx!,
    hitboxes: geometry.hitboxes,
    childAreaBoundsPx,
    blockSizePx: previewScale == null ? undefined : geometry.blockSizePx,
    parentPath,
  };

  const pageRelationships: VisualElementRelationships = {};

  if (rendersAsTranslucentPage) {
    arrangeMiniCalendarPage(
      store,
      displayItem_pageWithChildren,
      linkItemMaybe_pageWithChildren,
      pageWithChildrenVePath,
      geometry,
      flags,
      pageSpec,
      pageRelationships,
      highlightedPath,
      movingItemInThisPage,
    );
    return { spec: pageSpec, relationships: pageRelationships };
  }

  // Arrange child items in calendar grid layout (6 blocks wide)
  let calendarChildPaths: Array<VisualElementPath> = [];
  const calendarWindow = calculateCalendarWindowForPage(
    store, pageWithChildrenVePath, childAreaBoundsPx.w / (previewScale ?? 1.0), displayItem_pageWithChildren);

  // Sort children by dateTime, but exclude moving item if it's in this page
  // Also filter to only show items from the visible calendar window
  const calendarChildren = displayItem_pageWithChildren.computed_children
    .map(childId => itemState.get(childId)!)
    .filter(child => {
      if (child == null) return false;
      if (movingItemInThisPage && child.id === movingItemInThisPage.id) return false;
      return true;
    });
  const childrenWithDateTime = calendarChildren
    .filter(child => {
      const itemDate = new Date(child.dateTime * 1000);
      return isCalendarMonthVisible(calendarWindow, itemDate.getFullYear(), itemDate.getMonth() + 1);
    })
    .sort((a, b) => a.dateTime - b.dateTime);

  // Calendar layout dimensions (using arranged childAreaBoundsPx)
  const childAreaBounds = childAreaBoundsPx;
  const calendarMonthResize = calendarWindow.monthsPerPage == 12 && previewScale == null
    ? store.perVe.getCalendarMonthResize(pageWithChildrenVePath)
    : null;
  const calendarDimensions = previewScale == null
    ? calculateCalendarDimensions(childAreaBounds, calendarMonthResize, calendarWindow)
    : calculateCalendarPreviewDimensions(childAreaBounds, previewScale, calendarWindow);
  const calendarVerticalLayout = previewScale == null
    ? calculateCalendarVerticalLayout(childAreaBounds, !!(flags & ArrangeItemFlags.IsPopupRoot))
    : calculateCalendarPreviewVerticalLayout(childAreaBounds.h, previewScale);
  const titleBarHeightPx = geometry.boundsPx.h - geometry.viewportBoundsPx!.h;
  const dividerTopPx = (() => {
    if (flags & ArrangeItemFlags.IsPopupRoot) {
      return calendarVerticalLayout.monthTitleTopPx;
    }
    return CALENDAR_LAYOUT_CONSTANTS.TITLE_HEIGHT + CALENDAR_LAYOUT_CONSTANTS.TITLE_TO_MONTH_SPACING;
  })();
  const dividerHitboxes: Array<ReturnType<typeof HitboxFns.create>> = [];
  if ((flags & ArrangeItemFlags.IsTopRoot || flags & ArrangeItemFlags.IsListPageMainRoot) &&
    previewScale == null &&
    calendarWindow.monthsPerPage == 12) {
    for (let dividerMonth = 1; dividerMonth < CALENDAR_LAYOUT_CONSTANTS.COLUMNS_COUNT; ++dividerMonth) {
      const dividerCenterPx = getCalendarDividerCenterPx(calendarDimensions, dividerMonth);
      dividerHitboxes.push(HitboxFns.create(
        HitboxFlags.HorizontalResize,
        {
          x: dividerCenterPx - CALENDAR_LAYOUT_CONSTANTS.MONTH_SPACING / 2,
          y: dividerTopPx + titleBarHeightPx,
          w: CALENDAR_LAYOUT_CONSTANTS.MONTH_SPACING,
          h: childAreaBounds.h - dividerTopPx,
        },
        HitboxFns.createMeta({ calendarDividerMonth: dividerMonth }),
      ));
    }
  }

  // Item dimensions - icon + text layout like other line items
  // For popups, scale blockSizePx to match the calendar scaling
  const blockSizePx = (() => {
    if (previewScale != null) {
      return geometry.blockSizePx;
    }
    if (flags & ArrangeItemFlags.IsPopupRoot) {
      return {
        w: NATURAL_BLOCK_SIZE_PX.w * calendarVerticalLayout.scale,
        h: NATURAL_BLOCK_SIZE_PX.h * calendarVerticalLayout.scale,
      };
    }
    return NATURAL_BLOCK_SIZE_PX;
  })();
  // Horizontal spacing is in proportion for a preview.
  const horizontalScale = previewScale ?? 1.0;
  const dayLabelWidthPx = CALENDAR_DAY_LABEL_LEFT_MARGIN_PX * horizontalScale;
  const itemLeftPadding = 2 * horizontalScale;
  const lineItemTextRightPaddingPx = 6 * horizontalScale;
  // As for list pages, the items of a preview too small for their text to be legible are drawn as outlines.
  const itemOutlineFlags = previewScale != null && previewScale < MIN_DETAILED_CHILD_SCALE
    ? VisualElementFlags.LineItemOutline
    : VisualElementFlags.None;

  // Group items by date for stacking
  const itemsByDate = new Map<string, typeof childrenWithDateTime>();
  childrenWithDateTime.forEach(child => {
    const itemDate = new Date(child.dateTime * 1000);
    const dateKey = calendarDateKey(itemDate.getFullYear(), itemDate.getMonth() + 1, itemDate.getDate());
    if (!itemsByDate.has(dateKey)) {
      itemsByDate.set(dateKey, []);
    }
    itemsByDate.get(dateKey)!.push(child);
  });

  // Sort items within each date by ordering
  itemsByDate.forEach((items) => {
    items.sort((a, b) => {
      const cmp = compareOrderings(a.ordering, b.ordering);
      if (cmp !== 0) return cmp;
      return a.id < b.id ? -1 : (a.id > b.id ? 1 : 0);
    });
  });

  const itemCountsByDate = new Map<string, number>();
  itemsByDate.forEach((items, dateKey) => {
    itemCountsByDate.set(dateKey, items.length);
  });
  const calendarMonthLayouts = calculateCalendarMonthLayouts(
    calendarWindow,
    calendarVerticalLayout.availableHeightForDays,
    calendarVerticalLayout.dayAreaTopPx,
    itemCountsByDate,
  );
  const itemBoundsById = new Map<string, BoundingBox>();

  // Arrange items by date
  itemsByDate.forEach((itemsForDate) => {
    const visibleItems = itemsForDate;
    const firstItem = visibleItems[0];
    const itemDate = new Date(firstItem.dateTime * 1000);
    const month = itemDate.getMonth() + 1; // 1-12
    const day = itemDate.getDate(); // 1-31

    // Calculate base position for this date
    const monthLeftPos = getCalendarMonthLeftPx(calendarDimensions, month);
    const monthWidth = getCalendarMonthWidthPx(calendarDimensions, month);
    const dayMetrics = getCalendarDayMetrics(calendarDimensions, calendarMonthLayouts, month, day);
    const dayTopPos = dayMetrics.topPx;
    const rowHeight = dayMetrics.rowHeightPx;
    const visibleItemHeight = Math.min(rowHeight, blockSizePx.h);
    const itemWidth = Math.max(0, monthWidth - dayLabelWidthPx - itemLeftPadding);

    visibleItems.forEach((childItem, stackIndex) => {
      const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, childItem);

      if (isComposite(displayItem)) {
        initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(displayItem, linkItemMaybe));
      }

      const effectiveItemWidth = Math.max(0, itemWidth - 2);
      const itemStepHeight = rowHeight;
      const itemTopInset = Math.min(1, Math.max(0, visibleItemHeight * 0.2));
      const arrangedItemHeight = Math.max(0, visibleItemHeight - itemTopInset);

      // Stack items vertically within the day
      const boundsPx = {
        x: monthLeftPos + dayLabelWidthPx + itemLeftPadding,
        y: dayTopPos + stackIndex * itemStepHeight + itemTopInset,
        w: effectiveItemWidth,
        h: arrangedItemHeight
      };
      itemBoundsById.set(childItem.id, boundsPx);

      const innerBoundsPx = {
        x: 0,
        y: 0,
        w: effectiveItemWidth,
        h: arrangedItemHeight
      };

      // Line item hitbox layout: icon area + text area
      const effectiveWidthBl = Math.floor(effectiveItemWidth / blockSizePx.w);
      const clickAreaBoundsPx = effectiveWidthBl > 1 ? {
        x: blockSizePx.w, // Start after icon block
        y: 0,
        w: effectiveItemWidth - blockSizePx.w, // Text area width
        h: arrangedItemHeight
      } : {
        x: 0, // If only icon fits, click anywhere
        y: 0,
        w: effectiveItemWidth,
        h: arrangedItemHeight
      };

      const popupClickAreaBoundsPx = {
        x: 0,
        y: 0,
        w: blockSizePx.w, // Icon area only
        h: arrangedItemHeight
      };

      const calendarItemGeometry = {
        boundsPx,
        blockSizePx,
        viewportBoundsPx: null,
        hitboxes: calendarItemHitboxes(displayItem, linkItemMaybe, innerBoundsPx, clickAreaBoundsPx, popupClickAreaBoundsPx),
      };

      const childPath = VeFns.addVeidToPath(VeFns.veidFromItems(displayItem, linkItemMaybe), pageWithChildrenVePath);

      const isChildHighlighted = highlightedPath !== null && highlightedPath === childPath;

      const calendarItemVeSpec: VisualElementSpec = {
        displayItem,
        linkItemMaybe,
        actualLinkItemMaybe: linkItemMaybe,
        flags: VisualElementFlags.LineItem |
          VisualElementFlags.DisableLineItemExpand | itemOutlineFlags |
          (isChildHighlighted ? VisualElementFlags.FindHighlighted : VisualElementFlags.None),
        _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
        boundsPx: calendarItemGeometry.boundsPx,
        hitboxes: calendarItemGeometry.hitboxes,
        parentPath: pageWithChildrenVePath,
        col: 0,
        row: dayMetrics.rowStart + stackIndex,
        blockSizePx: blockSizePx,
        lineItemTextRightPaddingPx,
      };

      // Not in a preview too small for its items' text to be legible, where they are drawn as outlines.
      const calendarItemRelationships: VisualElementRelationships = {
        attachmentsPaths: itemOutlineFlags == VisualElementFlags.None
          ? arrangeCalendarItemAttachments(store, displayItem, childPath, calendarItemVeSpec)
          : [],
      };
      VesCache.arrange.writeVisualElement(calendarItemVeSpec, calendarItemRelationships, childPath);
      calendarChildPaths.push(childPath);
    });
  });

  const lastVisibleMonth = calendarWindow.months[calendarWindow.months.length - 1];
  const lastVisibleDate = {
    year: lastVisibleMonth.year,
    month: lastVisibleMonth.month,
    day: getMonthInfo(lastVisibleMonth.month, lastVisibleMonth.year).daysInMonth,
  };
  const calendarRangeLayouts: Array<CalendarRangeLayout> = [];
  for (const child of calendarChildren) {
    const rangeValues = calendarRangeValues(
      store, child, displayItem_pageWithChildren.computed_children, lastVisibleDate);
    if (rangeValues == null) { continue; }
    const { ownerItem: rangeOwnerItem, endDateTime } = rangeValues;
    const itemBounds = itemBoundsById.get(child.id) ?? null;
    if (endDateTime == null) {
      if (itemBounds == null) { continue; }
      calendarRangeLayouts.push({
        itemId: child.id,
        rangeOwnerItemId: rangeOwnerItem.id,
        dateTime: child.dateTime,
        endDateTime: null,
        segments: [],
        endpointResizeBoundsPx: calendarRangeEndpointBounds(
          itemBounds.x,
          itemBounds.w,
          itemBounds.y + itemBounds.h,
          calendarVerticalLayout.scale,
        ),
      });
      continue;
    }

    const monthSegments = calculateCalendarRangeMonthSegments(
      child.dateTime,
      endDateTime,
      calendarWindow.months,
    );
    if (monthSegments.length == 0) { continue; }

    const segments = monthSegments.map(monthSegment => {
      const monthLeftPx = getCalendarMonthLeftPx(calendarDimensions, monthSegment.month);
      const monthWidthPx = getCalendarMonthWidthPx(calendarDimensions, monthSegment.month);
      const startDayMetrics = getCalendarDayMetrics(
        calendarDimensions,
        calendarMonthLayouts,
        monthSegment.month,
        monthSegment.startDay,
      );
      const endDayMetrics = getCalendarDayMetrics(
        calendarDimensions,
        calendarMonthLayouts,
        monthSegment.month,
        monthSegment.endDay,
      );
      const topPx = startDayMetrics.topPx;
      const bottomPx = endDayMetrics.topPx + endDayMetrics.heightPx;
      return {
        ...monthSegment,
        boundsPx: {
          x: monthLeftPx,
          y: topPx,
          w: monthWidthPx,
          h: Math.max(0, bottomPx - topPx),
        },
      };
    });
    const endSegment = segments.find(segment => segment.endsAtRangeEnd) ?? null;
    calendarRangeLayouts.push({
      itemId: child.id,
      rangeOwnerItemId: rangeOwnerItem.id,
      dateTime: child.dateTime,
      endDateTime,
      segments,
      endpointResizeBoundsPx: endSegment == null
        ? null
        : calendarRangeEndpointBounds(
          endSegment.boundsPx.x,
          endSegment.boundsPx.w,
          endSegment.boundsPx.y + endSegment.boundsPx.h,
          calendarVerticalLayout.scale,
        ),
    });
  }

  // Attach page-level hitboxes to the page visual element
  pageSpec.hitboxes = [
    ...(pageSpec.hitboxes || []),
    ...dividerHitboxes,
    ...calendarRangeResizeHitboxes(calendarRangeLayouts, titleBarHeightPx),
  ];
  pageSpec.calendarMonthLayouts = calendarMonthLayouts;
  pageSpec.calendarRangeLayouts = calendarRangeLayouts;

  // Add moving item if it exists and belongs to this page
  if (movingItemInThisPage) {
    const movingItemDimensionsBl = ItemFns.calcSpatialDimensionsBl(movingItemInThisPage);
    const scrollVeid = flags & ArrangeItemFlags.IsPopupRoot
      ? store.history.currentPopupSpec()!.actualVeid
      : VeFns.veidFromItems(displayItem_pageWithChildren, linkItemMaybe_pageWithChildren);
    const translucentDisplayScale = (() => {
      if (!rendersAsTranslucentPage) { return 1.0; }
      const parentItem = itemState.get(VeFns.veidFromPath(parentPath).itemId);
      return parentItem != null &&
        isPage(parentItem) &&
        asPageItem(parentItem).arrangeAlgorithm == ArrangeAlgorithm.List
        ? geometry.viewportBoundsPx!.w / store.desktopMainAreaBoundsPx().w
        : 1.0;
    })();
    const movingBlockSizePx = {
      w: blockSizePx.w * translucentDisplayScale,
      h: blockSizePx.h * translucentDisplayScale,
    };
    const movingItemBoundsPx = movingItemCellBoundsInPagePx(
      store,
      pageWithChildrenVePath,
      geometry,
      childAreaBoundsPx,
      scrollVeid,
      {
        w: movingItemDimensionsBl.w * movingBlockSizePx.w,
        h: movingItemDimensionsBl.h * movingBlockSizePx.h,
      },
      flags,
    );
    const { displayItem, linkItemMaybe } = getVePropertiesForItem(store, movingItemInThisPage);
    const movingItemPath = VeFns.addVeidToPath(VeFns.veidFromItems(displayItem, linkItemMaybe), pageWithChildrenVePath);
    const movingItemVeSpec: VisualElementSpec = {
      displayItem,
      linkItemMaybe,
      actualLinkItemMaybe: linkItemMaybe,
      flags: VisualElementFlags.Moving,
      _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.IsMoving,
      boundsPx: movingItemBoundsPx,
      hitboxes: [],
      parentPath: pageWithChildrenVePath,
      col: 0,
      row: 0,
      blockSizePx: movingBlockSizePx,
      lineItemTextRightPaddingPx,
    };

    VesCache.arrange.writeVisualElement(movingItemVeSpec, {}, movingItemPath);
    calendarChildPaths.push(movingItemPath);
  }

  pageRelationships.childrenPaths = calendarChildPaths;

  if (flags & ArrangeItemFlags.IsTopRoot) {
    const currentPopupSpec = store.history.currentPopupSpec();
    if (currentPopupSpec != null) {
      const popupItemType = itemState.get(currentPopupSpec.actualVeid.itemId)!.itemType;
      const isFromAttachment = currentPopupSpec.isFromAttachment ?? false;
      const isPageOrImagePopup = popupItemType == ItemType.Page || popupItemType == ItemType.Image;
      const isSourceAnchoredPopup = !isPageOrImagePopup &&
        (isFromAttachment || currentPopupSpec.sourceTopLeftGr != null);
      if (isSourceAnchoredPopup) {
        const { geometry, linkItem, actualLinkItemMaybe, wasAutoAdjusted } = calcSpatialPopupGeometry(
          store,
          displayItem_pageWithChildren,
          currentPopupSpec.actualVeid,
          pageSpec.childAreaBoundsPx!
        );

        const popupVes = arrangeItem(
          store, pageWithChildrenVePath, displayItem_pageWithChildren.arrangeAlgorithm, linkItem, actualLinkItemMaybe, geometry,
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

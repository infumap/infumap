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

import { BoundingBox, vectorAdd, getBoundingBoxTopLeft, Vector, Dimensions, cloneBoundingBox, offsetBoundingBoxTopLeftBy } from "../util/geometry";
import { Hitbox } from "./hitbox";
import { Item, EMPTY_ITEM, ItemType } from "../items/base/item";
import { VisualElementSignal } from "../util/signals";
import { LinkItem, asLinkItem, isLink, LinkFns, StandInItem } from "../items/link-item";
import { shownAnswerIdMaybe } from "../items/work-item";
import { StoreContextModel } from "../store/StoreProvider";
import { EMPTY_UID, UMBRELLA_PAGE_UID, Uid } from "../util/uid";
import { assert, panic } from "../util/lang";
import { asTableItem, isTable } from "../items/table-item";
import { VesCache } from "./ves-cache";
import { itemState } from "../store/ItemState";
import { RelationshipToParent } from "./relationship-to-parent";
import { GRID_SIZE, Z_INDEX_GLOBAL_ITEMS, Z_INDEX_GLOBAL_MOVING, Z_INDEX_GLOBAL_POPUP } from "../constants";
import { ArrangeAlgorithm, PageFns, asPageItem, isPage } from "../items/page-item";
import { ArrangeItemFlags } from "./arrange/item";
import { asTitledItem, isTitledItem } from "../items/base/titled-item";
import { TableColumnAlign } from "../items/base/tabular-item";


/**
 * Uniquely identifies a visual element and it's hierarchical context as displayed.
 */
export type VisualElementPath = string;


/**
 * Uniquely identifies a visual element (without hierarchical context).
 */
export type Veid = {
  /**
   * The item to be visually depicted. If the VisualElement corresponds to a link item, itemId is the
   * linked-to item unless this is invalid or unknown, in which case itemId is the link item itself.
   */
  itemId: Uid,

  /**
   * If the visual element corresponds to a link item, a reference to that.
   */
  linkIdMaybe: Uid | null
}

export const EMPTY_VEID: Veid = {
  itemId: EMPTY_UID,
  linkIdMaybe: null
};

export function isEmptyVeid(veid: Veid | null | undefined): boolean {
  return veid == null || veid.itemId == "" || veid.itemId == EMPTY_UID;
}


/** Position (center of the right edge) and size of the marker indicating attachments are hidden. */
export interface AttachmentsOverflowMarker {
  rightX: number,
  centerY: number,
  blockSizePx: number,
}

export enum VisualElementFlags {
  None = 0x000000,
  Selected = 0x000001, // The item is selected.
  HasToolbarFocus = 0x000002, // The item has toolbar focus.
  LineItem = 0x000004, // Render as a line item (like in a table), not desktop item.
  Detailed = 0x000008, // The visual element has detail / can be interacted with.
  InsideTable = 0x000010, // The visual element is inside a table.
  Attachment = 0x000020, // The visual element is an attachment.
  ShowChildren = 0x000040, // Children are visible and an item dragged over the container (page) is positioned according to the mouse position.
  Fixed = 0x000080, // positioning is fixed, not absolute.
  InsideCompositeOrDoc = 0x000100, // The visual element is inside a composite item.
  ZAbove = 0x000200, // Render above everything else (except moving).
  Moving = 0x000400, // Render the visual element partially transparent and on top of everything else.
  IsDock = 0x000800, // render the page as the dock.
  IsTrash = 0x001000, // render the page as the trash icon.
  UmbrellaPage = 0x002000, // the very top level page.
  Popup = 0x004000, // Is a popped up something (page or image or anything).
  TopLevelRoot = 0x008000, // The top most page root element.
  ListPageRoot = 0x010000, // Is the root item in a list page.
  EmbeddedInteractiveRoot = 0x020000, // Is an embedded interactive page.
  DockItem = 0x040000, // Is an item inside the dock.
  FocusPageSelected = 0x080000, // Line item is in focussed page and selected.
  FindHighlighted = 0x100000, // The item is highlighted by find-on-page.
  SelectionHighlighted = 0x200000, // Highlighted by selection marquee.
  DisableLineItemExpand = 0x400000, // The line item should not show or handle contextual expansion.
  DocumentTypography = 0x800000, // Text inside a composite rendered in document flow.
  LineItemOutline = 0x1000000, // Line item too small for its text to be legible, drawn as an outline.
  Preview = 0x2000000, // A page root (e.g. the selected item of a list page) shown inside a non-interactive page.
  HasHiddenAttachments = 0x4000000, // Table row with attachments beyond the visible columns.
  QueryWorkspaceRoot = 0x8000000, // The chat transcript or search results page of a query, filling the query's workspace.
}

export function veFlagIsRoot(flags: VisualElementFlags): boolean {
  return !!(flags & VisualElementFlags.TopLevelRoot |
    flags & VisualElementFlags.Popup |
    flags & VisualElementFlags.ListPageRoot |
    flags & VisualElementFlags.IsDock |
    flags & VisualElementFlags.EmbeddedInteractiveRoot);
}

/** A detailed table item or Table-arranged page that renders its children in columns. */
export function isTableView(ve: Pick<VisualElement, "displayItem" | "linkItemMaybe" | "flags">): boolean {
  if (!(ve.flags & VisualElementFlags.Detailed) ||
    !(ve.flags & VisualElementFlags.ShowChildren) ||
    (ve.flags & VisualElementFlags.LineItem)) { return false; }
  if (isTable(ve.displayItem)) { return true; }
  return isPage(ve.displayItem) &&
    (ve.linkItemMaybe?.overrideArrangeAlgorithm || asPageItem(ve.displayItem).arrangeAlgorithm) == ArrangeAlgorithm.Table;
}

/**
 * Returns true if the visual element is a translucent page.
 * TODO (low): this is overly complex. should review VisualElementFlags, can surely be simplified.
 */
export function isVeTranslucentPage(ve: Pick<VisualElement, "displayItem" | "flags">): boolean {
  if (!isPage(ve.displayItem)) {
    return false;
  }

  const flags = ve.flags;
  // Check if it's any of the specific page types that are NOT translucent
  if (
    flags & VisualElementFlags.UmbrellaPage ||
    flags & VisualElementFlags.IsDock ||
    flags & VisualElementFlags.IsTrash ||
    flags & VisualElementFlags.Popup ||
    flags & VisualElementFlags.TopLevelRoot ||
    flags & VisualElementFlags.ListPageRoot ||
    flags & VisualElementFlags.EmbeddedInteractiveRoot ||
    flags & VisualElementFlags.QueryWorkspaceRoot
  ) {
    return false;
  }

  // Check the condition for Page_Opaque: if this is true, it's Opaque, otherwise potentially Translucent
  // Page_Opaque is rendered if: !(flags & VisualElementFlags.Detailed) || !(flags & VisualElementFlags.ShowChildren)
  // So, for it to be translucent, the opposite (Detailed AND ShowChildren) must be true.
  const isOpaqueCondition = !(flags & VisualElementFlags.Detailed) || !(flags & VisualElementFlags.ShowChildren);
  if (isOpaqueCondition) {
    return false;
  }

  // If none of the above specific types and not opaque, it's considered translucent by default in Page.tsx
  return true;
}

export type ListPageRowBand = "top" | "middle" | "bottom";

/**
 * Where an item being dragged was in its page (see VisualElement.moveSourceOutlines): relative to the page's child
 * area, or for a row of a list page, to the child area of its band.
 */
export interface MoveSourceOutline {
  boundsPx: BoundingBox,
  listPageRowBand: ListPageRowBand | null,
  /** The grid cell, catalog row or document child index, counting the slots kept empty during the move. */
  slotIndex: number | null,
}

/** The veid the scroll position of page pageVe (for a list page, of its list) is kept under. */
export function pageScrollVeid(store: StoreContextModel, pageVe: VisualElement): Veid {
  return pageVe.flags & VisualElementFlags.Popup
    ? store.history.currentPopupSpec()?.actualVeid ?? VeFns.actualVeidFromVe(pageVe)
    : VeFns.actualVeidFromVe(pageVe);
}

/** How far the pinned top or bottom band of list page pageVe is scrolled, in px. */
export function listPageBandScrollYPx(store: StoreContextModel, pageVe: VisualElement, band: "top" | "bottom"): number {
  const scrollableHeightPx = band == "top"
    ? pageVe.listPagePinnedTopContentHeightPx - pageVe.listPagePinnedTopHeightPx
    : pageVe.listPagePinnedBottomContentHeightPx - pageVe.listPagePinnedBottomHeightPx;
  if (scrollableHeightPx <= 0) { return 0; }
  return scrollableHeightPx * store.perItem.getListPageBandScrollYProp(pageScrollVeid(store, pageVe), band);
}

function listPageScrollOffsetPxForDescendant(
  store: StoreContextModel,
  pageVe: VisualElement,
  descendantVe: VisualElement,
): { x: number, y: number } | null {
  if (!(descendantVe.flags & VisualElementFlags.LineItem)) {
    return null;
  }
  if (pageVe.flags & VisualElementFlags.IsDock) {
    return null;
  }
  if (!isPage(pageVe.displayItem) || asPageItem(pageVe.displayItem).arrangeAlgorithm != ArrangeAlgorithm.List) {
    return null;
  }
  if (!pageVe.listChildAreaBoundsPx || !pageVe.listViewportBoundsPx) {
    return null;
  }

  if (descendantVe.listPageRowBand == "top") {
    return { x: 0, y: listPageBandScrollYPx(store, pageVe, "top") };
  }
  if (descendantVe.listPageRowBand == "bottom") {
    return {
      x: 0,
      y: listPageBandScrollYPx(store, pageVe, "bottom") - (pageVe.viewportBoundsPx!.h - pageVe.listPagePinnedBottomHeightPx),
    };
  }

  const pageVeid = pageScrollVeid(store, pageVe);
  const scrollOffsetY =
    Math.max(0, pageVe.listChildAreaBoundsPx.h - pageVe.listViewportBoundsPx.h) *
    store.perItem.getPageScrollYProp(pageVeid);
  return {
    x: Math.max(0, pageVe.listChildAreaBoundsPx.w - pageVe.listViewportBoundsPx.w) * store.perItem.getPageScrollXProp(pageVeid),
    y: scrollOffsetY - pageVe.listPagePinnedTopHeightPx,
  };
}

function pageAncestorScrollOffsetPx(
  store: StoreContextModel,
  pageVe: VisualElement,
  descendantVe: VisualElement,
  context: string,
): Vector {
  if (pageVe.tableBodyViewportBoundsPx != null &&
    pageVe.tableRowBlockSizePx != null &&
    (descendantVe.flags & VisualElementFlags.InsideTable)) {
    return {
      x: 0,
      y: store.perItem.getTableScrollYPos(VeFns.veidFromVe(pageVe)) * pageVe.tableRowBlockSizePx.h,
    };
  }
  if (pageVe.tableBodyViewportBoundsPx != null) { return { x: 0, y: 0 }; }

  const listScrollOffsetPx = listPageScrollOffsetPxForDescendant(store, pageVe, descendantVe);
  if (listScrollOffsetPx != null) {
    return listScrollOffsetPx;
  }

  if (!(pageVe.flags & VisualElementFlags.ShowChildren) ||
    ((descendantVe.flags & VisualElementFlags.IsTrash) && (pageVe.flags & VisualElementFlags.IsDock)) ||
    !pageVe.childAreaBoundsPx) {
    return { x: 0, y: 0 };
  }

  // Scroll props are written relative to the viewport (bounds minus any title header), see the page scroll handlers.
  const viewportBoundsPx = pageVe.viewportBoundsPx ?? pageVe.boundsPx;
  const scrollHeightPx = Math.max(0, pageVe.childAreaBoundsPx.h - viewportBoundsPx.h);
  const scrollWidthPx = Math.max(0, pageVe.childAreaBoundsPx.w - viewportBoundsPx.w);

  if (pageVe.flags & VisualElementFlags.Popup) {
    const popupSpec = store.history.currentPopupSpec();
    if (!popupSpec) { return { x: 0, y: 0 }; }
    assert(itemState.get(popupSpec.actualVeid.itemId)!.itemType == ItemType.Page, `${context}: popup spec type not page.`);
    return {
      x: scrollWidthPx * store.perItem.getPageScrollXProp(popupSpec.actualVeid),
      y: scrollHeightPx * store.perItem.getPageScrollYProp(popupSpec.actualVeid),
    };
  }

  const pageVeid = VeFns.actualVeidFromVe(pageVe);
  return {
    x: scrollWidthPx * store.perItem.getPageScrollXProp(pageVeid),
    y: scrollHeightPx * store.perItem.getPageScrollYProp(pageVeid),
  };
}

function documentPageContentLeftPx(pageVe: VisualElement): number {
  if (!isPage(pageVe.displayItem) ||
    asPageItem(pageVe.displayItem).arrangeAlgorithm != ArrangeAlgorithm.Document ||
    !pageVe.viewportBoundsPx ||
    !pageVe.childAreaBoundsPx) {
    return 0;
  }

  return Math.max((pageVe.viewportBoundsPx.w - pageVe.childAreaBoundsPx.w) / 2, 0);
}

/**
 * Specifies a visual element, corresponding to a rendered item in the visual tree.
 */
export interface VisualElement {
  /**
   * The item to be visually depicted. If the VisualElement corresponds to a link item, 'displayItem' is the
   * linked-to item unless this is invalid or unknown, in which case 'item' is the link item itself.
   */
  displayItem: Item,

  /**
   * If the visual element corresponds to a link item, a reference to that. If the visual element is a popup
   * or selected item in a list page, this will be the popup or selection link item (not the actually selected
   * user link item, if there is one).
   */
  linkItemMaybe: StandInItem | null,

  /**
   * The actual link item (if there is one), never the popup or selected link.
   */
  actualLinkItemMaybe: StandInItem | null,

  /**
   * Various flags that indicate how the visual element should be rendered.
   */
  flags: VisualElementFlags,

  /**
   * If set, the element is currently being resized, and these were the original bounds.
   */
  resizingFromBoundsPx: BoundingBox | null,

  /**
   * The complete bounds of the visual element, relative to the containing visual element's childAreaBoundsPx.
   */
  boundsPx: BoundingBox,

  /**
   * The (outer) bounds of the part of the visual element that contains child visual elements.
   */
  viewportBoundsPx: BoundingBox | null,

  /**
   * The (inner) bounds of the part of the visual element that contains child visual elements.
   * This may be larger than viewportBoundsPx, if the area scrolls.
   */
  childAreaBoundsPx: BoundingBox | null,

  /** Row viewport of a Table-arranged page, below its optional column header. */
  tableBodyViewportBoundsPx: BoundingBox | null,

  /** Row and column block size of a Table-arranged page. */
  tableRowBlockSizePx: Dimensions | null,

  /**
   * The (outer) bounds of the part of the list page visual element that contains list item visual elements.
   */
  listViewportBoundsPx: BoundingBox | null,

  /**
   * The (inner) bounds of the part of the list page visual element that contains list items.
   * This may be larger than listViewportBoundsPx, if the area scrolls.
   */
  listChildAreaBoundsPx: BoundingBox | null,

  listPageRowBand: ListPageRowBand | null,
  /** The heights of the pinned top / bottom band viewports of a list page, capped so they don't crowd out the list. */
  listPagePinnedTopHeightPx: number,
  listPagePinnedBottomHeightPx: number,
  /** The heights of the pinned top / bottom band contents. A band scrolls when this exceeds its viewport height. */
  listPagePinnedTopContentHeightPx: number,
  listPagePinnedBottomContentHeightPx: number,

  /**
   * The bounds of the table the element is inside, if it's inside a table.
   */
  tableDimensionsPx: Dimensions | null,

  /**
   * The indentation of the row of the element (due to expansion of child containers), if it's inside a table.
   */
  indentBl: number | null,

  /**
   * The default alignment of the table column the element is in, if it's a cell inside a table. Null means left.
   */
  hiddenAttachmentCount: number,
  tableColumnAlign: TableColumnAlign | null,

  /**
   * The width in blocks that the columns and row heights of a table view (table item or table page) were arranged for.
   */
  tableWidthBl: number | null,

  /**
   * Size of a 1x1 bl block in pixels. Not set in all cases.
   */
  blockSizePx: Dimensions | null,

  /**
   * Extra rendered right padding for line-item text truncation. This does not affect bounds or shading.
   */
  lineItemTextRightPaddingPx: number,

  /**
   * Size of one grid cell. Set only in the case of grid pages.
   */
  cellSizePx: Dimensions | null,

  row: number | null,  // Set only if inside table. the actual row number - i.e. not necessarily the visible row number.
  col: number | null,  // Set only if inside table.

  /**
   * The number of grid rows. Set only in the case of grid pages.
   */
  numRows: number | null,

  /**
   * The scale at which a catalog page is drawn, relative to its layout at full size. Set only in the case of catalog pages.
   */
  catalogScale: number | null,

  hitboxes: Array<Hitbox>,  // higher index => higher precedence.

  calendarMonthLayouts: Array<CalendarMonthLayout>,
  calendarMiniDayLayouts: Array<CalendarMiniDayLayout>,
  calendarRangeLayouts: Array<CalendarRangeLayout>,

  /**
   * While items are dragged from this page, the slots they were in, which are outlined. Pages that lay out their
   * children in order keep these slots empty until the drop.
   */
  moveSourceOutlines: Array<MoveSourceOutline>,

  parentPath: VisualElementPath | null,

  evaluatedTitle: string | null,

  /**
   * Context-derived number for ordered list note rendering.
   * Set only by flow layouts such as composite and document pages.
   */
  listItemNumber: number | null,

  /**
   * If set, the block size (px) used for laying out attachments (and attachment drop targets),
   * in place of the block size implied by boundsPx. See ItemGeometry.attachmentBlockSizePx.
   */
  attachmentBlockSizePx: number | null,

  /**
   * If set, the x position (px, relative to the left of boundsPx) of the right edge of the right-most attachment
   * slot, in place of the right edge of boundsPx. See ItemGeometry.attachmentAnchorRightPx.
   */
  attachmentAnchorRightPx: number | null,

  /**
   * If there are more attachments than fit along the top of the item, the overflow is not rendered, and a marker
   * is drawn at this position (relative to the same origin as the attachments) instead.
   */
  attachmentsOverflowMarkerPx: AttachmentsOverflowMarker | null,

  /**
   * Anything from displayItem that would require a re-render if changed.
   * Manage this explicitly to avoid a costly comparison of all displayItem properties.
   */
  displayItemFingerprint: string,

  /**
   * The flags that were used during arrangement when creating the visual element. This gives
   * the required context for partial rearrangements. TODO (LOW): track this in a separate hash
   * map to keep out of this interface.
   */
  _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags,
}


export interface CalendarDayLayout {
  day: number,
  rowStart: number,
  rowCount: number,
  topPx: number,
  heightPx: number,
}

export interface CalendarMonthLayout {
  key: string,
  year: number,
  month: number,
  totalRows: number,
  rowHeightPx: number,
  days: Array<CalendarDayLayout>,
}

export interface CalendarMiniDayLayout {
  key: string,
  year: number,
  month: number,
  day: number,
  dayOfWeek: number,
  rowStart: number,
  rowCount: number,
  topPx: number,
  heightPx: number,
}

export interface CalendarRangeSegmentLayout {
  year: number,
  month: number,
  startDay: number,
  endDay: number,
  startsAtRangeStart: boolean,
  endsAtRangeEnd: boolean,
  boundsPx: BoundingBox,
}

export interface CalendarRangeLayout {
  itemId: Uid,
  rangeOwnerItemId: Uid,
  dateTime: number,
  endDateTime: number | null,
  segments: Array<CalendarRangeSegmentLayout>,
  endpointResizeBoundsPx: BoundingBox | null,
}


/**
 * Sentinel value used when there is no top level visual element. This makes typing much easier to deal with
 * than using VisualElement | null
 */
export const NONE_VISUAL_ELEMENT: VisualElement = {
  displayItem: EMPTY_ITEM(),
  linkItemMaybe: null,
  actualLinkItemMaybe: null,
  flags: VisualElementFlags.None,
  _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
  resizingFromBoundsPx: null,
  boundsPx: { x: 0, y: 0, w: 0, h: 0 },
  childAreaBoundsPx: null,
  tableBodyViewportBoundsPx: null,
  tableRowBlockSizePx: null,
  tableDimensionsPx: null,
  indentBl: null,
  hiddenAttachmentCount: 0,
  tableColumnAlign: null,
  tableWidthBl: null,
  viewportBoundsPx: null,
  listChildAreaBoundsPx: null,
  listViewportBoundsPx: null,
  listPageRowBand: null,
  listPagePinnedTopHeightPx: 0,
  listPagePinnedBottomHeightPx: 0,
  listPagePinnedTopContentHeightPx: 0,
  listPagePinnedBottomContentHeightPx: 0,
  blockSizePx: null,
  lineItemTextRightPaddingPx: 0,
  col: null,
  row: null,
  cellSizePx: null,
  numRows: null,
  catalogScale: null,
  hitboxes: [],
  calendarMonthLayouts: [],
  calendarMiniDayLayouts: [],
  calendarRangeLayouts: [],
  moveSourceOutlines: [],

  parentPath: null,
  evaluatedTitle: null,
  listItemNumber: null,
  attachmentBlockSizePx: null,
  attachmentAnchorRightPx: null,
  attachmentsOverflowMarkerPx: null,

  displayItemFingerprint: "",
};


/**
 * Specification for a visual element to be created.
 * 
 * This interface contains only fields that are stored directly on the VisualElement object.
 * For relationship/hierarchy data (children, attachments, popups, etc.), see VisualElementRelationships.
 */
export interface VisualElementSpec {
  displayItem: Item,
  displayItemFingerprint?: string,
  linkItemMaybe?: StandInItem | null,
  actualLinkItemMaybe?: StandInItem | null,
  flags?: VisualElementFlags,
  _arrangeFlags_useForPartialRearrangeOnly?: ArrangeItemFlags,
  boundsPx: BoundingBox,
  childAreaBoundsPx?: BoundingBox,
  tableBodyViewportBoundsPx?: BoundingBox,
  tableRowBlockSizePx?: Dimensions,
  viewportBoundsPx?: BoundingBox,
  listChildAreaBoundsPx?: BoundingBox,
  listViewportBoundsPx?: BoundingBox,
  listPageRowBand?: ListPageRowBand | null,
  listPagePinnedTopHeightPx?: number,
  listPagePinnedBottomHeightPx?: number,
  listPagePinnedTopContentHeightPx?: number,
  listPagePinnedBottomContentHeightPx?: number,
  tableDimensionsPx?: Dimensions,
  indentBl?: number,
  hiddenAttachmentCount?: number,
  tableColumnAlign?: TableColumnAlign | null,
  tableWidthBl?: number | null,
  blockSizePx?: Dimensions,
  lineItemTextRightPaddingPx?: number,
  col?: number,
  row?: number,
  cellSizePx?: Dimensions,
  numRows?: number,
  catalogScale?: number,
  hitboxes?: Array<Hitbox>,
  calendarMonthLayouts?: Array<CalendarMonthLayout>,
  calendarMiniDayLayouts?: Array<CalendarMiniDayLayout>,
  calendarRangeLayouts?: Array<CalendarRangeLayout>,
  moveSourceOutlines?: Array<MoveSourceOutline>,
  parentPath?: VisualElementPath,
  evaluatedTitle?: string | null,
  listItemNumber?: number | null,
  attachmentBlockSizePx?: number | null,
  attachmentAnchorRightPx?: number | null,
  attachmentsOverflowMarkerPx?: AttachmentsOverflowMarker | null,
}

/**
 * Specification for a visual element's relationships (children, attachments, popups, etc.).
 * 
 * These fields are managed by VesCache, not stored directly on the VisualElement object.
 * This separation clarifies that VisualElement contains the element's own properties,
 * while VesCache manages the hierarchical relationships between elements.
 */
export interface VisualElementRelationships {
  // Prefer `*Paths` in new arrange code; `*Ves` remains as a migration adapter.
  childrenVes?: Array<VisualElementSignal>,
  childrenPaths?: Array<VisualElementPath>,
  attachmentsVes?: Array<VisualElementSignal>,
  attachmentsPaths?: Array<VisualElementPath>,
  popupVes?: VisualElementSignal | null,
  popupPath?: VisualElementPath | null,
  selectedVes?: VisualElementSignal | null,
  selectedPath?: VisualElementPath | null,
  dockVes?: VisualElementSignal | null,
  dockPath?: VisualElementPath | null,
  focusedChildItemMaybe?: Item | null,
}



export const VeFns = {

  /**
   * Create a visual element from the provided spec.
   */
  create: (override: VisualElementSpec): VisualElement => {
    let result: VisualElement = {
      displayItem: EMPTY_ITEM(),
      linkItemMaybe: null,
      actualLinkItemMaybe: null,
      flags: VisualElementFlags.None,
      _arrangeFlags_useForPartialRearrangeOnly: ArrangeItemFlags.None,
      resizingFromBoundsPx: null,
      boundsPx: { x: 0, y: 0, w: 0, h: 0 },
      childAreaBoundsPx: null,
      tableBodyViewportBoundsPx: null,
      tableRowBlockSizePx: null,
      viewportBoundsPx: null,
      tableDimensionsPx: null,
      listChildAreaBoundsPx: null,
      listViewportBoundsPx: null,
      listPageRowBand: null,
      listPagePinnedTopHeightPx: 0,
      listPagePinnedBottomHeightPx: 0,
      listPagePinnedTopContentHeightPx: 0,
      listPagePinnedBottomContentHeightPx: 0,
      indentBl: null,
      hiddenAttachmentCount: 0,
      tableColumnAlign: null,
      tableWidthBl: null,
      blockSizePx: null,
      lineItemTextRightPaddingPx: 0,
      col: null,
      row: null,
      cellSizePx: null,
      numRows: null,
      catalogScale: null,
      hitboxes: [],
      calendarMonthLayouts: [],
      calendarMiniDayLayouts: [],
      calendarRangeLayouts: [],
      moveSourceOutlines: [],

      parentPath: null,
      evaluatedTitle: null,
      listItemNumber: null,
      attachmentBlockSizePx: null,
      attachmentAnchorRightPx: null,
      attachmentsOverflowMarkerPx: null,

      displayItemFingerprint: "",
    };

    overrideVeFields(result, override);

    return result;
  },

  /**
   * Sets all properties of the provided ve to the default, then overwrites with the
   * provided override. Retains the existing sub-signals - mouseIsOver etc.
   */
  clearAndOverwrite: (ve: VisualElement, override: VisualElementSpec) => {
    ve.displayItem = EMPTY_ITEM();
    ve.linkItemMaybe = null;
    ve.actualLinkItemMaybe = null;
    ve.flags = VisualElementFlags.None;
    ve._arrangeFlags_useForPartialRearrangeOnly = ArrangeItemFlags.None;
    ve.resizingFromBoundsPx = null;
    ve.boundsPx = { x: 0, y: 0, w: 0, h: 0 };
    ve.childAreaBoundsPx = null;
    ve.tableBodyViewportBoundsPx = null;
    ve.tableRowBlockSizePx = null;
    ve.viewportBoundsPx = null;
    ve.listChildAreaBoundsPx = null;
    ve.listViewportBoundsPx = null;
    ve.listPageRowBand = null;
    ve.listPagePinnedTopHeightPx = 0;
    ve.listPagePinnedBottomHeightPx = 0;
    ve.listPagePinnedTopContentHeightPx = 0;
    ve.listPagePinnedBottomContentHeightPx = 0;
    ve.tableDimensionsPx = null;
    ve.indentBl = null;
    ve.hiddenAttachmentCount = 0;
    ve.tableColumnAlign = null;
    ve.tableWidthBl = null;
    ve.blockSizePx = null;
    ve.lineItemTextRightPaddingPx = 0;
    ve.col = null;
    ve.row = null;
    ve.cellSizePx = null;
    ve.numRows = null;
    ve.catalogScale = null;
    ve.hitboxes = [];
    ve.calendarMonthLayouts = [];
    ve.calendarMiniDayLayouts = [];
    ve.calendarRangeLayouts = [];
    ve.moveSourceOutlines = [];

    ve.parentPath = null;
    ve.evaluatedTitle = null;
    ve.listItemNumber = null;
    ve.attachmentBlockSizePx = null;
    ve.attachmentAnchorRightPx = null;
    ve.attachmentsOverflowMarkerPx = null;

    ve.displayItemFingerprint = "";

    overrideVeFields(ve, override);
    return ve;
  },

  veidFromItems: (item: Item, linkMaybe: { id: Uid } | null) => {
    return ({ itemId: item.id, linkIdMaybe: linkMaybe ? linkMaybe.id : null });
  },

  veidFromVe: (visualElement: VisualElement): Veid => {
    return ({
      itemId: visualElement.displayItem.id,
      linkIdMaybe: visualElement.linkItemMaybe == null ? null : visualElement.linkItemMaybe.id
    });
  },

  actualVeidFromVe: (visualElement: VisualElement): Veid => {
    return ({
      itemId: visualElement.displayItem.id,
      linkIdMaybe: visualElement.actualLinkItemMaybe == null ? null : visualElement.actualLinkItemMaybe.id
    });
  },

  /**
   * Tree item is the link item if it exists, otherwise the item itself.
   * @param visualElement - the visual element to get the tree item from.
   * @returns the tree item.
   */
  treeItem: (visualElement: VisualElement): Item => {
    return visualElement.linkItemMaybe != null
      ? visualElement.linkItemMaybe!
      : visualElement.displayItem;
  },

  /**
   * Tree item is the link item if it exists, otherwise the item itself.
   * @param visualElementPath - the path to get the tree item from.
   * @returns the tree item.
   */
  treeItemFromPath: (visualElementPath: VisualElementPath): Item | null => {
    const veid = VeFns.veidFromPath(visualElementPath);
    let item;
    if (veid.linkIdMaybe) {
      item = itemState.get(veid.linkIdMaybe);
    } else {
      item = itemState.get(veid.itemId);
    }
    return item;
  },

  /**
   * Tree item is the link item if it exists, otherwise the item itself.
   * @param veid - the veid to get the tree item from.
   * @returns the tree item.
   */
  treeItemFromVeid: (veid: Veid): Item | null => {
    let item;
    if (veid.linkIdMaybe) {
      item = itemState.get(veid.linkIdMaybe);
    } else {
      item = itemState.get(veid.itemId);
    }
    return item;
  },

  addVeidToPath: (veid: Veid, path: VisualElementPath): VisualElementPath => {

    if (!veid.itemId || veid.itemId === "") {
      console.error("MALFORMED PATH CREATION: addVeidToPath called with empty itemId");
      console.error("  veid:", veid);
      console.error("  path:", path);
      console.error("  Stack trace:");
      console.trace();
      panic(`addVeidToPath: veid.itemId is empty or null. This will create a malformed path.`);
    }

    let current = veid.itemId;
    if (veid.linkIdMaybe != null) {
      current += "[" + veid.linkIdMaybe! + "]";
    }
    if (path != "") {
      current += "-";
    }
    current += path;
    return current;
  },

  pathDepth: (path: VisualElementPath): number => {
    let parts = path.split("-");
    return parts.length;
  },

  /**
   * Create a string representing the hierarchical path of the visual element from the top level page.
   * The veid of the visual element is at the beginning of the string, that of the top level page at the end.
   */
  veToPath: (visualElement: VisualElement): VisualElementPath => {
    let current = visualElement.displayItem.id;

    if (!current || current === "") {
      console.error("MALFORMED PATH CREATION: veToPath called with empty displayItem.id");
      console.error("  visualElement:", visualElement);
      console.error("  Stack trace:");
      console.trace();
      panic(`veToPath: visualElement.displayItem.id is empty. This will create a malformed path.`);
    }

    if (visualElement.linkItemMaybe != null) {
      current += "[" + visualElement.linkItemMaybe!.id + "]";
    }

    if (visualElement.parentPath == null) {
      return current;
    }

    const result = current + "-" + visualElement.parentPath!;

    if (result.startsWith("-") || result.includes("--") || result.includes("-[")) {
      console.error("MALFORMED PATH CREATION: veToPath created malformed path");
      console.error("  result:", result);
      console.error("  from visualElement:", visualElement);
      console.error("  Stack trace:");
      console.trace();
    }

    return result;
  },

  computeFocusPathRelativeToRoot: (visualElement: VisualElement, rootVeid: Veid): VisualElementPath => {
    let currVe: VisualElement | null = visualElement;
    const hierarchy: Veid[] = [];
    while (currVe != null) {
      // Use actualVeidFromVe for root comparison (matches how rootVeid is computed)
      const actualCurrVeid = VeFns.actualVeidFromVe(currVe);
      const isRoot = actualCurrVeid.itemId === rootVeid.itemId && actualCurrVeid.linkIdMaybe === rootVeid.linkIdMaybe;

      // For the root element, use actualVeidFromVe since it will become the main page
      // without synthetic links. For nested elements, use veidFromVe to include
      // synthetic links (like LIST_PAGE_MAIN_ITEM_LINK_ITEM) that match VesCache paths.
      const currVeid = isRoot ? actualCurrVeid : VeFns.veidFromVe(currVe);
      hierarchy.push(currVeid);

      if (isRoot) {
        break;
      }
      currVe = currVe.parentPath ? (VesCache.current.readNode(currVe.parentPath) ?? null) : null;
    }

    let focusPath = UMBRELLA_PAGE_UID;
    for (let i = hierarchy.length - 1; i >= 0; i--) {
      focusPath = VeFns.addVeidToPath(hierarchy[i], focusPath);
    }
    return focusPath;
  },

  parentPath: (path: VisualElementPath): VisualElementPath => {
    const pos = path.indexOf("-");
    if (pos == -1) {
      return "";
    }

    const result = path.substring(pos + 1);

    if (result.startsWith("-") || result.includes("--")) {
      console.error("MALFORMED PATH CREATION: parentPath returning malformed path");
      console.error("  result:", result);
      console.error("  from input:", path);
      console.error("  Stack trace:");
      console.trace();
    }

    return result;
  },

  veidFromId: (id: Uid): Veid => {
    let item = itemState.get(id)!;
    if (isLink(item)) {
      const linkItem = asLinkItem(item);
      const linkToId = LinkFns.getLinkToId(linkItem);
      return ({ itemId: shownAnswerIdMaybe(itemState.get(linkToId)) ?? linkToId, linkIdMaybe: linkItem.id });
    }
    const answerId = shownAnswerIdMaybe(item);
    if (answerId != null) { return ({ itemId: answerId, linkIdMaybe: id }); }
    return ({ itemId: id, linkIdMaybe: null });
  },

  veidFromPath: (path: VisualElementPath): Veid => {
    if (path == "") { return EMPTY_VEID; }
    const parts = path.split("-");
    return getIdsFromPathPart(parts[0]);
  },

  actualVeidFromPath: (path: VisualElementPath): Veid => {
    return VeFns.actualVeidFromVe(VesCache.current.readNode(path)!);
  },

  itemIdFromPath: (path: VisualElementPath): Uid => {
    if (path == "") { return EMPTY_UID; }
    const parts = path.split("-");
    let { itemId } = getIdsFromPathPart(parts[0]);
    return itemId;
  },

  compareVeids: (a: Veid, b: Veid) => {
    if (a.itemId != b.itemId) { return 1; }
    if (a.linkIdMaybe != b.linkIdMaybe) { return 1; }
    return 0;
  },

  veBoundsRelativeToDesktopPx: (store: StoreContextModel, visualElement: VisualElement): BoundingBox => {
    const resolveParentVe = (path: VisualElementPath | null): VisualElement | null => {
      if (!path) { return null; }
      const ve = VesCache.current.readNode(path);
      if (!ve) {
        console.warn("veBoundsRelativeToDesktopPx: parent path missing from VesCache", {
          parentPath: path,
          childId: visualElement.displayItem.id
        });
        return null;
      }
      return ve;
    };
    const fallbackBounds = (veForSize: VisualElement = visualElement) => {
      if (isPage(visualElement.displayItem) && visualElement.viewportBoundsPx && visualElement.childAreaBoundsPx) {
        const popupTitleHeightMaybePx = visualElement.boundsPx.h - visualElement.viewportBoundsPx.h;
        return {
          x: r.x,
          y: r.y + popupTitleHeightMaybePx,
          w: visualElement.childAreaBoundsPx.w,
          h: visualElement.childAreaBoundsPx.h
        };
      }
      return { x: r.x, y: r.y, w: veForSize.boundsPx.w, h: veForSize.boundsPx.h };
    };

    let ve: VisualElement | null = visualElement;
    if (ve.flags & VisualElementFlags.Fixed) {
      if (isPage(ve.displayItem) && ve.viewportBoundsPx && ve.childAreaBoundsPx) {
        const pageVeid = VeFns.actualVeidFromVe(ve);
        const adjY = Math.max(0, ve.childAreaBoundsPx.h - ve.viewportBoundsPx.h) * store.perItem.getPageScrollYProp(pageVeid);
        const adjX = Math.max(0, ve.childAreaBoundsPx.w - ve.viewportBoundsPx.w) * store.perItem.getPageScrollXProp(pageVeid);
        return {
          x: ve.viewportBoundsPx.x + adjX,
          y: ve.viewportBoundsPx.y + adjY,
          w: ve.childAreaBoundsPx.w,
          h: ve.childAreaBoundsPx.h,
        };
      }
      return cloneBoundingBox(ve.boundsPx)!;
    }
    if (ve.parentPath == null) {
      return cloneBoundingBox(ve.boundsPx)!;
    }

    let r = getBoundingBoxTopLeft(ve.boundsPx);

    // handle case of attachment in a table.
    const treeItem = VeFns.treeItem(ve);
    if (treeItem.relationshipToParent == RelationshipToParent.Attachment) {
      const veParent = resolveParentVe(ve.parentPath!);
      if (!veParent) { return fallbackBounds(ve); }
      // A table's own attachments sit on its top edge, outside the scrolling viewport below the headers.
      if (isTable(veParent.displayItem) && isTableView(veParent)) {
        return offsetBoundingBoxTopLeftBy(ve.boundsPx, VeFns.veBoundsRelativeToDesktopPx(store, veParent));
      }
      // An attachment of the item in a table attachment cell has bounds in the same space as the cell.
      if ((veParent.flags & VisualElementFlags.InsideTable) && (veParent.flags & VisualElementFlags.Attachment)) {
        const cellBoundsPx = VeFns.veBoundsRelativeToDesktopPx(store, veParent);
        return {
          x: cellBoundsPx.x + ve.boundsPx.x - veParent.boundsPx.x,
          y: cellBoundsPx.y + ve.boundsPx.y - veParent.boundsPx.y,
          w: ve.boundsPx.w,
          h: ve.boundsPx.h,
        };
      }
      const veParentParent = resolveParentVe(veParent.parentPath!);
      if (!veParentParent) { return fallbackBounds(veParent); }
      if (isTableView(veParentParent)) {
        if (isTable(veParentParent.displayItem)) {
          const tableItem = asTableItem(veParentParent.displayItem);
          const fullHeightBl = tableItem.spatialHeightGr / GRID_SIZE;
          const blockHeightPx = ve.boundsPx.h / fullHeightBl;
          r.y -= blockHeightPx * store.perItem.getTableScrollYPos(VeFns.veidFromVe(ve));
        }
        // skip the item that is a child of the table - the attachment ve is relative to the table.
        // TODO (LOW): it would be better if the attachment were relative to the item, not the table.
        ve = veParent;
      }
    }

    ve = resolveParentVe(ve.parentPath!);
    if (!ve) { return fallbackBounds(); }
    while (ve != null) {
      const ancestorIsFixed = !!(ve.flags & VisualElementFlags.Fixed);
      const childViewport = ve.tableBodyViewportBoundsPx != null &&
        (visualElement.flags & VisualElementFlags.InsideTable)
        ? ve.tableBodyViewportBoundsPx : ve.viewportBoundsPx;
      r = vectorAdd(r, getBoundingBoxTopLeft(childViewport ?? ve.boundsPx));
      if (isTable(ve.displayItem)) {
        const tableItem = asTableItem(ve.displayItem);
        const fullHeightBl = tableItem.spatialHeightGr / GRID_SIZE;
        const blockHeightPx = ve.boundsPx.h / fullHeightBl;
        r.y -= blockHeightPx * store.perItem.getTableScrollYPos(VeFns.veidFromVe(ve));
      } else if (isPage(ve.displayItem)) {
        r.x += documentPageContentLeftPx(ve);
        const scrollOffsetPx = pageAncestorScrollOffsetPx(store, ve, visualElement, "veBoundsRelativeToDesktopPx");
        r.x -= scrollOffsetPx.x;
        r.y -= scrollOffsetPx.y;
      }
      if (ancestorIsFixed) { break; }
      ve = ve.parentPath == null ? null : resolveParentVe(ve.parentPath!);
      if (ve === null) { break; }
    }

    if (isPage(visualElement.displayItem) && visualElement.viewportBoundsPx && visualElement.childAreaBoundsPx) {
      const pageVeid = VeFns.actualVeidFromVe(visualElement);
      const adjY = Math.max(0, visualElement.childAreaBoundsPx!.h - visualElement.viewportBoundsPx.h) * store.perItem.getPageScrollYProp(pageVeid);
      const adjX = Math.max(0, visualElement.childAreaBoundsPx!.w - visualElement.viewportBoundsPx.w) * store.perItem.getPageScrollXProp(pageVeid);
      const popupTitleHeightMaybePx = visualElement.boundsPx.h - visualElement.viewportBoundsPx!.h;
      return {
        x: r.x + adjX,
        y: r.y + popupTitleHeightMaybePx + adjY,
        w: visualElement.childAreaBoundsPx!.w,
        h: visualElement.childAreaBoundsPx!.h
      };
    }

    return { x: r.x, y: r.y, w: visualElement.boundsPx.w, h: visualElement.boundsPx.h };
  },

  desktopPxToTopLevelPagePx: (store: StoreContextModel, desktopPosPx: Vector): Vector => {
    const ve = store.umbrellaVisualElement.get();
    const adjY = (ve.childAreaBoundsPx!.h - ve.boundsPx.h) * store.perItem.getPageScrollYProp(VeFns.veidFromVe(ve));
    const adjX = (ve.childAreaBoundsPx!.w - ve.boundsPx.w) * store.perItem.getPageScrollXProp(VeFns.veidFromVe(ve));
    return ({
      x: desktopPosPx.x + adjX,
      y: desktopPosPx.y + adjY
    });
  },

  desktopPxToPageGr: (store: StoreContextModel, pageVe: VisualElement, desktopPosPx: Vector): Vector | null => {
    if (!isPage(pageVe.displayItem) || !pageVe.childAreaBoundsPx || !pageVe.viewportBoundsPx) {
      return null;
    }

    const viewportBoundsPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, pageVe);
    const scrollVeid = VeFns.actualVeidFromVe(pageVe);
    const scrollXPx = Math.max(0, pageVe.childAreaBoundsPx.w - pageVe.viewportBoundsPx.w) * store.perItem.getPageScrollXProp(scrollVeid);
    const scrollYPx = Math.max(0, pageVe.childAreaBoundsPx.h - pageVe.viewportBoundsPx.h) * store.perItem.getPageScrollYProp(scrollVeid);
    const pageItem = asPageItem(pageVe.displayItem);
    const innerSizeBl = {
      w: pageItem.innerSpatialWidthGr / GRID_SIZE,
      h: Math.floor(pageItem.innerSpatialWidthGr / GRID_SIZE / pageItem.naturalAspect)
    };

    return {
      x: (desktopPosPx.x - viewportBoundsPx.x + scrollXPx) * ((innerSizeBl.w * GRID_SIZE) / pageVe.childAreaBoundsPx.w),
      y: (desktopPosPx.y - viewportBoundsPx.y + scrollYPx) * ((innerSizeBl.h * GRID_SIZE) / pageVe.childAreaBoundsPx.h)
    };
  },

  desktopPxToCurrentPageGr: (store: StoreContextModel, desktopPosPx: Vector): Vector | null => {
    const currentPagePath = store.history.currentPagePath();
    if (!currentPagePath) { return null; }
    const currentPageVe = VesCache.current.readNode(currentPagePath);
    if (!currentPageVe) { return null; }
    return VeFns.desktopPxToPageGr(store, currentPageVe, desktopPosPx);
  },

  /**
   * Like desktopPxToPageGr, but in the coordinate space source-anchored popups are positioned in. This differs
   * for pages which are not laid out on the page's spatial grid (see PageFns.calcNonSpatialPopupBlockSizePxMaybe).
   */
  desktopPxToPopupContainerGr: (store: StoreContextModel, pageVe: VisualElement, desktopPosPx: Vector): Vector | null => {
    if (!isPage(pageVe.displayItem) || !PageFns.pageHasNonSpatialPopupContainer(asPageItem(pageVe.displayItem))) {
      return VeFns.desktopPxToPageGr(store, pageVe, desktopPosPx);
    }
    if (!pageVe.childAreaBoundsPx || !pageVe.viewportBoundsPx) { return null; }

    const viewportBoundsPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, pageVe);
    const scrollVeid = VeFns.actualVeidFromVe(pageVe);
    // Table pages scroll their rows inside the table content, not the page, and their popups are not scrolled with it.
    const isTablePage = asPageItem(pageVe.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Table;
    const scrollXPx = isTablePage ? 0 : Math.max(0, pageVe.childAreaBoundsPx.w - pageVe.viewportBoundsPx.w) * store.perItem.getPageScrollXProp(scrollVeid);
    const scrollYPx = isTablePage ? 0 : Math.max(0, pageVe.childAreaBoundsPx.h - pageVe.viewportBoundsPx.h) * store.perItem.getPageScrollYProp(scrollVeid);
    const blockSizePx = PageFns.calcNonSpatialPopupBlockSizePxMaybe(asPageItem(pageVe.displayItem), pageVe.childAreaBoundsPx)!;

    return {
      x: (desktopPosPx.x - viewportBoundsPx.x + scrollXPx) / blockSizePx.w * GRID_SIZE,
      y: (desktopPosPx.y - viewportBoundsPx.y + scrollYPx) / blockSizePx.h * GRID_SIZE,
    };
  },

  desktopPxToPopupTopLeftAnchorGr: (store: StoreContextModel, desktopPosPx: Vector, pageVe?: VisualElement | null): Vector | null => {
    const currentPagePath = store.history.currentPagePath();
    const anchorPageVe = pageVe ?? (currentPagePath ? VesCache.current.readNode(currentPagePath) : null);
    if (!anchorPageVe) { return null; }
    const topLeftGr = VeFns.desktopPxToPopupContainerGr(store, anchorPageVe, desktopPosPx);
    if (!topLeftGr) { return null; }

    return {
      x: topLeftGr.x - GRID_SIZE / 2,
      y: topLeftGr.y + GRID_SIZE / 2,
    };
  },

  printCurrentVisualElementTree: (store: StoreContextModel) => {
    printRecursive(store.umbrellaVisualElement.get(), 0, "c");
  },

  isInTable: (visualElement: VisualElement): boolean => {
    if (visualElement.parentPath == null) { return false; }
    const parent = VesCache.current.readNode(visualElement.parentPath)!;
    if (VeFns.treeItem(visualElement).relationshipToParent == RelationshipToParent.Child && isTableView(parent)) { return true; }
    if (VeFns.treeItem(visualElement).relationshipToParent != RelationshipToParent.Attachment) { return false; }
    const parentParent = VesCache.current.readNode(parent.parentPath!)!;
    return isTableView(parentParent);
  },

  // Global stacking policy:
  // - Moving items override everything in the ordinary item scene.
  // - Popups / explicit "above" items override ordinary items, but remain below app-level overlays.
  // - Selected detail roots also override ordinary items, but they do that by rendering in separate
  //   parent slots rather than by getting their own per-item z-index branch here.
  // - Ordinary desktop siblings are intended to share one global stacking band, with sibling DOM order
  //   deciding which item is on top. That DOM order should ultimately come from item ordering.
  // - Internal layering for complex items (for example table header/body/scroll layers) should stay
  //   local to the item rather than introducing new global z-index bands.
  zIndexStyle: (visualElement: VisualElement): string => {
    if (visualElement.flags & VisualElementFlags.Moving) {
      return ` z-index: ${Z_INDEX_GLOBAL_MOVING};`;
    }

    if (visualElement.flags & VisualElementFlags.ZAbove || visualElement.flags & VisualElementFlags.Popup) {
      return ` z-index: ${Z_INDEX_GLOBAL_POPUP};`;
    }

    return ` z-index: ${Z_INDEX_GLOBAL_ITEMS};`;
  },

  opacityStyle: (visualElement: VisualElement): string => {
    return visualElement.flags & VisualElementFlags.Moving ? " opacity: 0.3;" : "";
  },

  /**
   * Like veBoundsRelativeToDesktopPx, but for pages returns the on-screen viewport rectangle
   * rather than the full childArea size. This is useful for interactions that should be
   * clipped to what is visibly covered by the page (e.g., marquee selection intersection).
   */
  veViewportBoundsRelativeToDesktopPx: (store: StoreContextModel, visualElement: VisualElement): BoundingBox => {
    const resolveParentVe = (path: VisualElementPath | null): VisualElement | null => {
      if (!path) { return null; }
      const ve = VesCache.current.readNode(path);
      if (!ve) {
        console.warn("veViewportBoundsRelativeToDesktopPx: parent path missing from VesCache", {
          parentPath: path,
          childId: visualElement.displayItem.id
        });
        return null;
      }
      return ve;
    };
    const fallbackBounds = (veForSize: VisualElement = visualElement) => {
      if (isPage(visualElement.displayItem) && visualElement.viewportBoundsPx) {
        const popupTitleHeightMaybePx = visualElement.boundsPx.h - visualElement.viewportBoundsPx.h;
        return {
          x: r.x,
          y: r.y + popupTitleHeightMaybePx,
          w: visualElement.viewportBoundsPx.w,
          h: visualElement.viewportBoundsPx.h,
        };
      }
      return { x: r.x, y: r.y, w: veForSize.boundsPx.w, h: veForSize.boundsPx.h };
    };

    let ve: VisualElement | null = visualElement;
    if (ve.flags & VisualElementFlags.Fixed) {
      if (isPage(ve.displayItem) && ve.viewportBoundsPx) {
        return cloneBoundingBox(ve.viewportBoundsPx)!;
      }
      return cloneBoundingBox(ve.boundsPx)!;
    }
    if (ve.parentPath == null) {
      if (isPage(ve.displayItem) && ve.viewportBoundsPx) {
        const popupTitleHeightMaybePx = ve.boundsPx.h - ve.viewportBoundsPx.h;
        return {
          x: ve.boundsPx.x,
          y: ve.boundsPx.y + popupTitleHeightMaybePx,
          w: ve.viewportBoundsPx.w,
          h: ve.viewportBoundsPx.h,
        };
      }
      return cloneBoundingBox(ve.boundsPx)!;
    }

    let r = getBoundingBoxTopLeft(ve.boundsPx);

    // handle case of attachment in a table.
    const treeItem = VeFns.treeItem(ve);
    if (treeItem.relationshipToParent == RelationshipToParent.Attachment) {
      const veParent = resolveParentVe(ve.parentPath!);
      if (!veParent) { return fallbackBounds(ve); }
      if (isTable(veParent.displayItem) && isTableView(veParent)) {
        return offsetBoundingBoxTopLeftBy(ve.boundsPx, VeFns.veBoundsRelativeToDesktopPx(store, veParent));
      }
      const veParentParent = resolveParentVe(veParent.parentPath!);
      if (!veParentParent) { return fallbackBounds(veParent); }
      if (isTableView(veParentParent)) {
        if (isTable(veParentParent.displayItem)) {
          const tableItem = asTableItem(veParentParent.displayItem);
          const fullHeightBl = tableItem.spatialHeightGr / GRID_SIZE;
          const blockHeightPx = ve.boundsPx.h / fullHeightBl;
          r.y -= blockHeightPx * store.perItem.getTableScrollYPos(VeFns.veidFromVe(ve));
        }
        // skip the item that is a child of the table - the attachment ve is relative to the table.
        // TODO (LOW): it would be better if the attachment were relative to the item, not the table.
        ve = veParent;
      }
    }

    ve = resolveParentVe(ve.parentPath!);
    if (!ve) { return fallbackBounds(); }
    while (ve != null) {
      const ancestorIsFixed = !!(ve.flags & VisualElementFlags.Fixed);
      const childViewport = ve.tableBodyViewportBoundsPx != null &&
        (visualElement.flags & VisualElementFlags.InsideTable)
        ? ve.tableBodyViewportBoundsPx : ve.viewportBoundsPx;
      r = vectorAdd(r, getBoundingBoxTopLeft(childViewport ?? ve.boundsPx));
      if (isTable(ve.displayItem)) {
        const tableItem = asTableItem(ve.displayItem);
        const fullHeightBl = tableItem.spatialHeightGr / GRID_SIZE;
        const blockHeightPx = visualElement.boundsPx.h / fullHeightBl;
        r.y -= blockHeightPx * store.perItem.getTableScrollYPos(VeFns.veidFromVe(ve));
      } else if (isPage(ve.displayItem)) {
        r.x += documentPageContentLeftPx(ve);
        const scrollOffsetPx = pageAncestorScrollOffsetPx(store, ve, visualElement, "veViewportBoundsRelativeToDesktopPx");
        r.x -= scrollOffsetPx.x;
        r.y -= scrollOffsetPx.y;
      }
      if (ancestorIsFixed) { break; }
      ve = ve.parentPath == null ? null : resolveParentVe(ve.parentPath!);
      if (ve === null) { break; }
    }

    if (isPage(visualElement.displayItem) && visualElement.viewportBoundsPx) {
      const popupTitleHeightMaybePx = visualElement.boundsPx.h - visualElement.viewportBoundsPx!.h;
      return {
        x: r.x,
        y: r.y + popupTitleHeightMaybePx,
        w: visualElement.viewportBoundsPx!.w,
        h: visualElement.viewportBoundsPx!.h,
      };
    }

    return { x: r.x, y: r.y, w: visualElement.boundsPx.w, h: visualElement.boundsPx.h };
  },

  /**
   * The scroll offset currently applied to the children of a page.
   */
  pageScrollOffsetPx: (store: StoreContextModel, pageVe: VisualElement): Vector => {
    return pageAncestorScrollOffsetPx(store, pageVe, pageVe, "pageScrollOffsetPx");
  },

  toDebugString: (ve: VisualElement): string => {
    let result = "";
    if (isTitledItem(ve.displayItem)) {
      result += "'" + asTitledItem(ve.displayItem).title + "' (" + ve.displayItem.id + ")  ";
    } else {
      result += "[N/A] (" + ve.displayItem.id + ")  ";
    }
    result += `[x: ${ve.boundsPx.x}, y: ${ve.boundsPx.y}, w: ${ve.boundsPx.w}, h: ${ve.boundsPx.h}]`;
    result += ` parent: ${ve.parentPath}`;
    return result;
  },

  validatePath: (path: VisualElementPath): void => {
    if (!path || path === "") { return; }

    try {
      const parts = path.split("-");
      for (const part of parts) {
        if (part.length !== 32 && part.length !== 66) {
          panic(`validatePath: Invalid path segment length ${part.length} in path "${path}"`);
        }
      }
    } catch (e) {
      console.error(e);
      panic(`validatePath: Error validating path "${path}"`);
    }
  },
}


function getIdsFromPathPart(part: string): Veid {
  let itemId = part;
  let linkIdMaybe = null;
  if (part.length == EMPTY_UID.length * 2 + 2) {
    itemId = part.substring(0, EMPTY_UID.length);
    linkIdMaybe = part.substring(EMPTY_UID.length + 1, part.length - 1);
  } else if (part.length != EMPTY_UID.length) {
    panic(`getIdsFromPathPart: wrong uid length. Expected ${EMPTY_UID.length} or ${EMPTY_UID.length * 2 + 2}, got ${part.length} for part: "${part}"`);
  }
  return { itemId, linkIdMaybe };
}


function printRecursive(visualElement: VisualElement, level: number, relationship: string) {
  let indent = "";
  for (let i = 0; i < level; ++i) { indent += "-"; }
  console.debug(relationship + " " + indent + " [" + (visualElement.linkItemMaybe ? "link: " + visualElement.linkItemMaybe!.id : "") + "] {" + (visualElement.displayItem ? "itemid: " + visualElement.displayItem.id : "") + "}");


}


function overrideVeFields(result: VisualElement, override: VisualElementSpec) {
  result.displayItem = override.displayItem;

  if (typeof (override.linkItemMaybe) != 'undefined') { result.linkItemMaybe = override.linkItemMaybe; }
  if (typeof (override.actualLinkItemMaybe) != 'undefined') { result.actualLinkItemMaybe = override.actualLinkItemMaybe; }
  if (typeof (override.flags) != 'undefined') { result.flags = override.flags; }
  if (typeof (override._arrangeFlags_useForPartialRearrangeOnly) != 'undefined') { result._arrangeFlags_useForPartialRearrangeOnly = override._arrangeFlags_useForPartialRearrangeOnly; }
  if (typeof (override.boundsPx) != 'undefined') { result.boundsPx = override.boundsPx; }
  if (typeof (override.childAreaBoundsPx) != 'undefined') { result.childAreaBoundsPx = override.childAreaBoundsPx; }
  if (typeof (override.tableBodyViewportBoundsPx) != 'undefined') { result.tableBodyViewportBoundsPx = override.tableBodyViewportBoundsPx; }
  if (typeof (override.tableRowBlockSizePx) != 'undefined') { result.tableRowBlockSizePx = override.tableRowBlockSizePx; }
  if (typeof (override.viewportBoundsPx) != 'undefined') { result.viewportBoundsPx = override.viewportBoundsPx; }
  if (typeof (override.listChildAreaBoundsPx) != 'undefined') { result.listChildAreaBoundsPx = override.listChildAreaBoundsPx; }
  if (typeof (override.listViewportBoundsPx) != 'undefined') { result.listViewportBoundsPx = override.listViewportBoundsPx; }
  if (typeof (override.listPageRowBand) != 'undefined') { result.listPageRowBand = override.listPageRowBand; }
  if (typeof (override.listPagePinnedTopHeightPx) != 'undefined') { result.listPagePinnedTopHeightPx = override.listPagePinnedTopHeightPx; }
  if (typeof (override.listPagePinnedBottomHeightPx) != 'undefined') { result.listPagePinnedBottomHeightPx = override.listPagePinnedBottomHeightPx; }
  if (typeof (override.listPagePinnedTopContentHeightPx) != 'undefined') { result.listPagePinnedTopContentHeightPx = override.listPagePinnedTopContentHeightPx; }
  if (typeof (override.listPagePinnedBottomContentHeightPx) != 'undefined') { result.listPagePinnedBottomContentHeightPx = override.listPagePinnedBottomContentHeightPx; }
  if (typeof (override.tableDimensionsPx) != 'undefined') { result.tableDimensionsPx = override.tableDimensionsPx; }
  if (typeof (override.indentBl) != 'undefined') { result.indentBl = override.indentBl; }
  if (override.hiddenAttachmentCount !== undefined) { result.hiddenAttachmentCount = override.hiddenAttachmentCount; }
  if (typeof (override.tableColumnAlign) != 'undefined') { result.tableColumnAlign = override.tableColumnAlign; }
  if (typeof (override.tableWidthBl) != 'undefined') { result.tableWidthBl = override.tableWidthBl; }
  if (typeof (override.blockSizePx) != 'undefined') { result.blockSizePx = override.blockSizePx; }
  if (typeof (override.lineItemTextRightPaddingPx) != 'undefined') { result.lineItemTextRightPaddingPx = override.lineItemTextRightPaddingPx; }
  if (typeof (override.col) != 'undefined') { result.col = override.col; }
  if (typeof (override.row) != 'undefined') { result.row = override.row; }
  if (typeof (override.cellSizePx) != 'undefined') { result.cellSizePx = override.cellSizePx; }
  if (typeof (override.numRows) != 'undefined') { result.numRows = override.numRows; }
  if (typeof (override.catalogScale) != 'undefined') { result.catalogScale = override.catalogScale; }
  if (typeof (override.hitboxes) != 'undefined') { result.hitboxes = override.hitboxes; }
  if (typeof (override.calendarMonthLayouts) != 'undefined') { result.calendarMonthLayouts = override.calendarMonthLayouts; }
  if (typeof (override.calendarMiniDayLayouts) != 'undefined') { result.calendarMiniDayLayouts = override.calendarMiniDayLayouts; }
  if (typeof (override.calendarRangeLayouts) != 'undefined') { result.calendarRangeLayouts = override.calendarRangeLayouts; }
  if (typeof (override.moveSourceOutlines) != 'undefined') { result.moveSourceOutlines = override.moveSourceOutlines; }
  if (typeof (override.parentPath) != 'undefined') { result.parentPath = override.parentPath; }
  if (typeof (override.evaluatedTitle) != 'undefined') { result.evaluatedTitle = override.evaluatedTitle; }
  if (typeof (override.listItemNumber) != 'undefined') { result.listItemNumber = override.listItemNumber; }
  if (typeof (override.attachmentBlockSizePx) != 'undefined') { result.attachmentBlockSizePx = override.attachmentBlockSizePx; }
  if (typeof (override.attachmentAnchorRightPx) != 'undefined') { result.attachmentAnchorRightPx = override.attachmentAnchorRightPx; }
  if (typeof (override.attachmentsOverflowMarkerPx) != 'undefined') { result.attachmentsOverflowMarkerPx = override.attachmentsOverflowMarkerPx; }
  if (typeof (override.displayItemFingerprint) != 'undefined') { result.displayItemFingerprint = override.displayItemFingerprint; }
  // tableVesRows is moved to VesCache, do not copy to VisualElement
  // attachmentsVes is moved to VesCache, do not copy to VisualElement
  // popupVes is moved to VesCache, do not copy to VisualElement
  // selectedVes is moved to VesCache, do not copy to VisualElement
  // dockVes is moved to VesCache, do not copy to VisualElement

  if (isTable(result.displayItem) && (result.flags & VisualElementFlags.Detailed) && result.childAreaBoundsPx == null) {
    console.error("A detailed table visual element was created without childAreaBoundsPx set.", result);
    console.trace();
  }
  // TODO (LOW): some additional sanity checking here would help catch arrange bugs.
}

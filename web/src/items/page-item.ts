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

import { ANCHOR_BOX_SIZE_PX, ATTACH_AREA_SIZE_PX, NATURAL_BLOCK_SIZE_PX, CALENDAR_DAY_ROW_HEIGHT_BL, COMPOSITE_MOVE_OUT_AREA_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_SIZE_PX, GRID_SIZE, ITEM_BORDER_WIDTH_PX, RESIZE_BOX_SIZE_PX, PAGE_POPUP_TITLE_HEIGHT_BL, PAGE_EMBEDDED_INTERACTIVE_TITLE_HEIGHT_BL, LIST_PAGE_TOP_PADDING_PX, PADDING_PROP, CONTAINER_IN_COMPOSITE_PADDING_PX, LINE_HEIGHT_PX, ANCHOR_OFFSET_PX, PAGE_DOCUMENT_LEFT_MARGIN_BL, PAGE_DOCUMENT_RIGHT_MARGIN_BL } from '../constants';
import { HitboxFlags, HitboxFns, HitboxMeta } from '../layout/hitbox';
import { compositeMoveOutHitboxBoundsPx } from '../layout/composite-move-out';
import { BoundingBox, cloneBoundingBox, cloneDimensions, Dimensions, isInside, Vector, zeroBoundingBoxTopLeft } from '../util/geometry';
import { currentUnixTimeSeconds, panic } from '../util/lang';
import { EMPTY_UID, newUid, UMBRELLA_PAGE_UID, Uid, SOLO_ITEM_HOLDER_PAGE_UID } from '../util/uid';
import { AttachmentsItem, AttachmentsMixin, calcGeometryOfAttachmentItemImpl, calcSpatialAttachmentHitboxBoundsPx } from './base/attachments-item';
import { itemCanEdit, itemCanEditChildren, normalizeItemCapabilities } from './base/capabilities-item';
import { ContainerItem, asContainerItem, isContainer } from './base/container-item';
import { Item, ItemTypeMixin, ItemType } from './base/item';
import { TitledItem } from './base/titled-item';
import { XSizableItem, XSizableMixin } from './base/x-sizeable-item';
import { ItemGeometry } from '../layout/item-geometry';
import { StoreContextModel } from '../store/StoreProvider';
import { PositionalMixin } from './base/positional-item';
import { VisualElement, VisualElementFlags, VeFns, Veid, EMPTY_VEID, VisualElementPath, isEmptyVeid, isVeTranslucentPage, isTableView, pageScrollVeid, type ListPageRowBand } from '../layout/visual-element';
import { VesCache } from '../layout/ves-cache';
import { VisualElementSignal } from '../util/signals';
import { NoteFns, isNote } from './note-item';
import { appendEmptyNoteToDocumentPage } from '../input/edit';
import { PermissionFlags, PermissionFlagsMixin } from './base/permission-flags-item';
import { calcBoundsInCell, handleListPageLineItemClickMaybe, isInsideDocumentPageClickContext, isInsidePopupHierarchy } from './base/item-common-fns';
import { switchToPage } from '../layout/navigation';
import { arrangeNow, requestArrange } from '../layout/arrange';
import { itemState } from '../store/ItemState';
import { getTextStyleForNote, InfuTextStyle, measureLineCount, measureWidthBl } from '../layout/text';
import { FlagsMixin, PageFlags, itemCanExpandInLineItem } from './base/flags-item';
import { serverOrRemote } from '../server';
import { ItemFns } from './base/item-polymorphism';
import { isTable } from './table-item';
import { isImage } from './image-item';
import { shownAnswerIdMaybe } from './work-item';
import { isRating } from './rating-item';
import { RelationshipToParent } from '../layout/relationship-to-parent';
import { compareOrderings, newOrdering } from '../util/ordering';
import { closestCaretPositionToClientPx, setCaretPosition } from '../util/caret';
import { CursorEventState, MouseActionState } from '../input/state';
import { TableColumn, TabularItem, TabularMixin, bindingFingerprint } from './base/tabular-item';
import { ColorableMixin } from './base/colorable-item';
import { AspectItem, AspectMixin } from './base/aspect-item';
import { markChildrenLoadAsInitiatedOrComplete } from '../layout/load';
import { NoteFlags } from './base/flags-item';
import { calcPopupActionStripLayout } from '../util/popupHeaderActions';
import { LinkFns, asLinkItem, isLink } from './link-item';
import { isLinkInTrash } from './trash-link';
import { SavedTableSettings } from './base/conversion-settings';


export const ArrangeAlgorithm = {
  None: "none",
  SpatialStretch: "spatial-stretch",
  Grid: "grid",
  Catalog: "catalog",
  Justified: "justified",
  List: "list",
  Table: "table",
  Document: "document",
  Dock: "dock",
  Composite: "composite",
  SingleCell: "single-cell",
  Calendar: "calendar",
};

export type ArrangeAlgorithm = typeof ArrangeAlgorithm[keyof typeof ArrangeAlgorithm];

export function autoPageAspect(store: StoreContextModel): number {
  const bounds = store.desktopMainAreaBoundsPx();
  return Math.round(bounds.w / bounds.h * 1000) / 1000;
}

/**
 * Sets the aspect of a newly created page to match the current desktop area, and sizes the
 * default popup to suit.
 */
export function applyAutoPageAspectToNewPage(store: StoreContextModel, page: PageItem): void {
  page.naturalAspect = autoPageAspect(store);
  page.defaultPopupPositionGr = {
    x: Math.round((page.innerSpatialWidthGr / 2) / GRID_SIZE) * GRID_SIZE,
    y: Math.round((page.innerSpatialWidthGr / page.naturalAspect) * 0.4 / GRID_SIZE) * GRID_SIZE
  };
  const widthCandidate1Gr = Math.floor((page.innerSpatialWidthGr / 2.0) / GRID_SIZE) * GRID_SIZE;
  const parentInnerHeightGr = page.innerSpatialWidthGr / page.naturalAspect;
  const heightCandidate = Math.floor((parentInnerHeightGr / 2.0) / GRID_SIZE) * GRID_SIZE;
  const widthCandidate2Gr = Math.floor(heightCandidate * page.naturalAspect / GRID_SIZE) * GRID_SIZE;
  page.defaultPopupWidthGr = Math.min(widthCandidate1Gr, widthCandidate2Gr);
}

export const DEFAULT_DOCUMENT_WIDTH_BL = 30;

export function dockForcesEmbeddedInteractiveArrangeAlgorithm(arrangeAlgorithm: string): boolean {
  return arrangeAlgorithm == ArrangeAlgorithm.List ||
    arrangeAlgorithm == ArrangeAlgorithm.Table ||
    arrangeAlgorithm == ArrangeAlgorithm.Grid ||
    arrangeAlgorithm == ArrangeAlgorithm.Catalog ||
    arrangeAlgorithm == ArrangeAlgorithm.Justified;
}

export interface PageItem extends PageMeasurable, TabularItem, XSizableItem, ContainerItem, AttachmentsItem, TitledItem, PermissionFlagsMixin, ColorableMixin, AspectItem, Item {
  savedTableSettings: SavedTableSettings | null;
  innerSpatialWidthGr: number;
  listWidthGr: number;
  arrangeAlgorithm: string;
  gridNumberOfColumns: number;
  gridCellAspect: number;
  docWidthBl: number;
  justifiedRowAspect: number;
  calendarDayRowHeightBl: number;
  defaultPopupPositionGr: Vector;
  defaultPopupWidthGr: number;
  popupPositionGr: Vector | null;
  popupWidthGr: number | null;

  pendingPopupPositionGr: Vector | null;
  pendingPopupWidthGr: number | null;

  defaultCellPopupPositionNorm: Vector;
  defaultCellPopupWidthNorm: number;
  cellPopupPositionNorm: Vector | null;
  cellPopupWidthNorm: number | null;
  pendingCellPopupPositionNorm: Vector | null;
  pendingCellPopupWidthNorm: number | null;
}

export function pageUsesEmbeddedInteractiveMode(page: Pick<PageMeasurable, "arrangeAlgorithm" | "flags">): boolean {
  // Nested calendars provide their own interactive preview and do not use the generic embedded-page mode.
  return page.arrangeAlgorithm != ArrangeAlgorithm.Calendar &&
    !!(page.flags & PageFlags.EmbeddedInteractive);
}

export interface PageMeasurable extends ItemTypeMixin, PositionalMixin, XSizableMixin, FlagsMixin, TabularMixin, AspectMixin, AttachmentsMixin {
  innerSpatialWidthGr: number;
  listWidthGr: number;
  arrangeAlgorithm: string;
  id: Uid;
  gridNumberOfColumns: number;
  gridCellAspect: number;
  docWidthBl: number,
  justifiedRowAspect: number;
  calendarDayRowHeightBl: number;

  childrenLoaded: boolean;
  computed_children: Array<Uid>;
}

function pageHeaderHeightBl(page: PageMeasurable, isPopup: boolean): number {
  if (isPopup) {
    return PAGE_POPUP_TITLE_HEIGHT_BL;
  }
  return pageEmbeddedInteractiveTitleHeightBl(page);
}

function pageEmbeddedInteractiveTitleHeightBl(page: PageMeasurable): number {
  return page.flags & PageFlags.HideEmbeddedInteractiveTitle ? 0 : PAGE_EMBEDDED_INTERACTIVE_TITLE_HEIGHT_BL;
}

export interface ListPageVisibleRow {
  treeItemId: Uid;
  veid: Veid;
  displayItem: Item;
  depth: number;
  parentContainerId: Uid;
  ancestorIds: Array<Uid>;
}

function getListPageChildVeidMaybe(childId: Uid | null | undefined): Veid | null {
  if (!childId) { return null; }
  const childItem = itemState.get(childId);
  if (!childItem) { return null; }

  if (isLink(childItem)) {
    const linkItem = asLinkItem(childItem);
    const linkToId = LinkFns.getLinkToId(linkItem);
    const linkedItem = itemState.get(linkToId);
    return {
      itemId: linkedItem ? shownAnswerIdMaybe(linkedItem) ?? linkedItem.id : linkItem.id,
      linkIdMaybe: linkItem.id,
    };
  }

  const answerId = shownAnswerIdMaybe(childItem);
  if (answerId != null) {
    return { itemId: answerId, linkIdMaybe: childItem.id };
  }

  return {
    itemId: childItem.id,
    linkIdMaybe: null,
  };
}

function getListPageVisibleRowMaybe(
  childId: Uid,
  depth: number,
  parentContainerId: Uid,
  ancestorIds: Array<Uid>,
): ListPageVisibleRow | null {
  const veid = getListPageChildVeidMaybe(childId);
  if (!veid || !isRenderableListPageSelectedVeid(veid)) { return null; }
  const displayItem = itemState.get(veid.itemId);
  if (!displayItem) { return null; }
  return {
    treeItemId: childId,
    veid,
    displayItem,
    depth,
    parentContainerId,
    ancestorIds: Array.from(ancestorIds),
  };
}

function isRenderableListPageSelectedVeid(veid: Veid): boolean {
  if (isEmptyVeid(veid)) { return false; }
  if (itemState.get(veid.itemId) == null) { return false; }
  if (veid.linkIdMaybe != null && itemState.get(veid.linkIdMaybe) == null) { return false; }
  return true;
}

/**
 * The search status pages are opened from the empty query. Skills has its own pinned row in the list.
 */
function listPageHiddenChildIds(store: StoreContextModel, page: PageItem): ReadonlyArray<Uid> {
  const user = store.user.getUserMaybe();
  return user != null && page.id == user.queriesPageId
    ? [user.searchAttentionPageId, user.searchProcessingPageId]
    : [];
}

function getDirectListPageVisibleRows(store: StoreContextModel, page: PageItem): Array<ListPageVisibleRow> {
  const rows: Array<ListPageVisibleRow> = [];
  const hiddenChildIds = listPageHiddenChildIds(store, page);
  for (const childId of page.computed_children) {
    if (hiddenChildIds.includes(childId)) { continue; }
    const row = getListPageVisibleRowMaybe(childId, 0, page.id, []);
    if (row != null) {
      rows.push(row);
    }
  }
  return rows;
}

function getListPageVisibleRowsImpl(
  store: StoreContextModel,
  page: PageItem,
  listPagePath: VisualElementPath,
): Array<ListPageVisibleRow> {
  const rows: Array<ListPageVisibleRow> = [];
  const hiddenChildIds = listPageHiddenChildIds(store, page);

  const walk = (container: ContainerItem, depth: number, ancestorIds: Array<Uid>) => {
    for (const childId of container.computed_children) {
      if (depth == 0 && hiddenChildIds.includes(childId)) { continue; }
      const row = getListPageVisibleRowMaybe(childId, depth, container.id, ancestorIds);
      if (row == null) { continue; }

      rows.push(row);

      const rowPath = VeFns.addVeidToPath(row.veid, listPagePath);
      const rowItem = itemState.get(row.treeItemId);
      const trashLink = rowItem && isLink(rowItem) &&
        isLinkInTrash(asLinkItem(rowItem), store.user.getUserMaybe()?.trashPageId);
      if (!trashLink && isContainer(row.displayItem) && itemCanExpandInLineItem(row.displayItem) && store.perVe.getIsExpanded(rowPath)) {
        walk(
          asContainerItem(row.displayItem),
          depth + 1,
          Array.from(new Set([...ancestorIds, row.treeItemId, row.displayItem.id])),
        );
      }
    }
  };

  walk(page, 0, []);
  return rows;
}

function listPageRowIsExcluded(row: ListPageVisibleRow, excludedChildIdMaybe: Uid | null): boolean {
  if (excludedChildIdMaybe == null) { return false; }
  return row.treeItemId == excludedChildIdMaybe ||
    row.displayItem.id == excludedChildIdMaybe ||
    row.ancestorIds.includes(excludedChildIdMaybe);
}

function findFirstSelectableListPageChildVeid(
  page: PageItem,
  excludedChildIdMaybe: Uid | null,
  rows: Array<ListPageVisibleRow>,
): Veid {
  for (const row of rows) {
    if (listPageRowIsExcluded(row, excludedChildIdMaybe)) {
      continue;
    }
    if (isRenderableListPageSelectedVeid(row.veid)) {
      return row.veid;
    }
  }
  return EMPTY_VEID;
}

function findSelectableListPageChildVeidFromIndex(
  page: PageItem,
  startIdx: number,
  step: number,
  excludedChildIdMaybe: Uid | null,
  rows: Array<ListPageVisibleRow>,
): Veid {
  for (let idx = startIdx; idx >= 0 && idx < rows.length; idx += step) {
    const row = rows[idx];
    if (listPageRowIsExcluded(row, excludedChildIdMaybe)) {
      continue;
    }
    if (isRenderableListPageSelectedVeid(row.veid)) {
      return row.veid;
    }
  }
  return EMPTY_VEID;
}

function findSelectableListPageChildVeidFromOrdering(
  page: PageItem,
  ordering: Uint8Array,
  excludedChildIdMaybe: Uid | null,
  rows: Array<ListPageVisibleRow>,
  parentContainerIdMaybe: Uid | null = null,
): Veid {
  let prevVeid = EMPTY_VEID;
  let nextVeid = EMPTY_VEID;

  for (const row of rows) {
    if (parentContainerIdMaybe != null && row.parentContainerId != parentContainerIdMaybe) {
      continue;
    }
    if (listPageRowIsExcluded(row, excludedChildIdMaybe)) {
      continue;
    }

    const child = itemState.get(row.treeItemId);
    if (!child) { continue; }
    const cmp = compareOrderings(child.ordering, ordering);
    if (cmp < 0) {
      prevVeid = row.veid;
    } else if (cmp > 0 && isEmptyVeid(nextVeid)) {
      nextVeid = row.veid;
    }
  }

  if (!isEmptyVeid(prevVeid)) { return prevVeid; }
  return nextVeid;
}

function findNearestVisibleListPageAncestorVeid(
  selectedVeid: Veid,
  visibleRowsMaybe: Array<ListPageVisibleRow> | null,
): Veid {
  if (visibleRowsMaybe == null) { return EMPTY_VEID; }
  const treeItem = VeFns.treeItemFromVeid(selectedVeid);
  let parentId = treeItem?.parentId ?? null;
  while (parentId != null && parentId != EMPTY_UID) {
    const row = visibleRowsMaybe.find(row => row.treeItemId == parentId || row.displayItem.id == parentId);
    if (row != null && isRenderableListPageSelectedVeid(row.veid)) {
      return row.veid;
    }
    parentId = itemState.get(parentId)?.parentId ?? null;
  }
  return EMPTY_VEID;
}

function addUniqueVeid(candidates: Veid[], candidate: Veid | null) {
  if (candidate == null || isEmptyVeid(candidate)) { return; }
  if (candidates.some(existing => VeFns.compareVeids(existing, candidate) === 0)) { return; }
  candidates.push(candidate);
}

type PopupPageActionKey = "child" | "default";

function calcPagePopupActionStripLayout(innerWidthPx: number, seamYPx: number, hasChildChanges: boolean, hasDefaultChanges: boolean) {
  const heightPx = 19;
  return calcPopupActionStripLayout<PopupPageActionKey>([
    ...(hasChildChanges ? [{ key: "child", label: "pin here" } as const] : []),
    ...(hasDefaultChanges ? [{ key: "default", label: "set default" } as const] : []),
  ], innerWidthPx, seamYPx - Math.round(heightPx / 2), {
    fontSizePx: 11,
    gapPx: 4,
    heightPx,
    horizontalPaddingPx: 9,
    minActionWidthPx: 58,
    rightInsetPx: 10,
  });
}

function pageItemForPopupDefaultReset(item: Item): PageItem | null {
  if (isPage(item)) {
    return asPageItem(item);
  }
  if (!isLink(item)) {
    return null;
  }

  const linkedItem = itemState.get(LinkFns.getLinkToId(asLinkItem(item)));
  return linkedItem && isPage(linkedItem) ? asPageItem(linkedItem) : null;
}

function clearCellPopupPositioning(page: PageItem): boolean {
  const hadStoredPositioning = page.cellPopupPositionNorm != null || page.cellPopupWidthNorm != null;
  page.pendingCellPopupPositionNorm = null;
  page.pendingCellPopupWidthNorm = null;
  page.cellPopupPositionNorm = null;
  page.cellPopupWidthNorm = null;
  return hadStoredPositioning;
}

function clearSpatialPopupPositioning(page: PageItem): boolean {
  const hadStoredPositioning = page.popupPositionGr != null || page.popupWidthGr != null;
  page.pendingPopupPositionGr = null;
  page.pendingPopupWidthGr = null;
  page.popupPositionGr = null;
  page.popupWidthGr = null;
  return hadStoredPositioning;
}

function maybeEditDocumentPageRowFromClick(
  visualElement: VisualElement,
  store: StoreContextModel,
): boolean {
  if (asPageItem(visualElement.displayItem).arrangeAlgorithm != ArrangeAlgorithm.Document ||
    !visualElement.viewportBoundsPx ||
    !visualElement.childAreaBoundsPx) {
    return false;
  }

  const childVes = VesCache.render.getChildren(VeFns.veToPath(visualElement))();
  if (childVes.length == 0) { return false; }

  const viewportBoundsPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, visualElement);
  const mouseDesktopPx = CursorEventState.getLatestDesktopPx(store);
  // Only clicks in the visible viewport map to rows. Checking after adding the
  // scroll offset would map title bar clicks onto rows scrolled out of view.
  if (!isInside(mouseDesktopPx, viewportBoundsPx)) { return false; }
  const pageVeid = VeFns.actualVeidFromVe(visualElement);
  const scrollYPx = store.perItem.getPageScrollYProp(pageVeid) *
    Math.max(visualElement.childAreaBoundsPx.h - visualElement.viewportBoundsPx.h, 0);
  const posInDocumentYPx = mouseDesktopPx.y - viewportBoundsPx.y + scrollYPx;

  if (posInDocumentYPx < 0) { return false; }
  if (editLastDocumentRowFromBelowClickMaybe(visualElement, childVes, posInDocumentYPx, store)) { return true; }
  return handleDocumentRowSideClickMaybe(childVes, posInDocumentYPx, store);
}

/**
 * Pages, images, ratings and tables (or links to them) do not span the document
 * width like notes do, so clicks beside them are ignored.
 */
export function documentRowSideClickIsInert(displayItem: Item): boolean {
  return isPage(displayItem) || isImage(displayItem) || isRating(displayItem) || isTable(displayItem);
}

/**
 * Routes a click beside the document rows to the row whose vertical band contains it.
 */
export function handleDocumentRowSideClickMaybe(
  childVes: Array<VisualElementSignal>,
  posInDocumentYPx: number,
  store: StoreContextModel,
): boolean {
  for (let i = 0; i < childVes.length; ++i) {
    const childVe = childVes[i].get();
    const prevChildVe = i > 0 ? childVes[i - 1].get() : null;
    const nextChildVe = i + 1 < childVes.length ? childVes[i + 1].get() : null;

    const bandTopPx = prevChildVe == null
      ? childVe.boundsPx.y
      : (prevChildVe.boundsPx.y + prevChildVe.boundsPx.h + childVe.boundsPx.y) / 2;
    const bandBottomPx = nextChildVe == null
      ? childVe.boundsPx.y + childVe.boundsPx.h
      : (childVe.boundsPx.y + childVe.boundsPx.h + nextChildVe.boundsPx.y) / 2;

    if (posInDocumentYPx < bandTopPx || posInDocumentYPx > bandBottomPx) { continue; }

    if (!documentRowSideClickIsInert(childVe.displayItem)) {
      ItemFns.handleClick(childVes[i], null, HitboxFlags.Click, store);
    }
    return true;
  }

  return false;
}

/**
 * A click below the last row of a document page continues the document: the caret goes
 * to the end of the last row if it is a note, otherwise a new note is appended.
 */
export function editLastDocumentRowFromBelowClickMaybe(
  documentPageVe: VisualElement,
  childVes: Array<VisualElementSignal>,
  posInDocumentYPx: number,
  store: StoreContextModel,
): boolean {
  if (childVes.length == 0) { return false; }
  const lastChildVe = childVes[childVes.length - 1].get();
  if (posInDocumentYPx <= lastChildVe.boundsPx.y + lastChildVe.boundsPx.h) { return false; }

  if (isNote(lastChildVe.displayItem)) {
    NoteFns.handleClick(lastChildVe, store, false, true);
    return true;
  }
  return appendEmptyNoteToDocumentPage(store, documentPageVe);
}

export function documentPageChildClickIsInsideVisibleBounds(
  visualElement: VisualElement,
  store: StoreContextModel,
): boolean {
  const visibleBoundsPx = visualElement.viewportBoundsPx
    ? VeFns.veViewportBoundsRelativeToDesktopPx(store, visualElement)
    : VeFns.veBoundsRelativeToDesktopPx(store, visualElement);
  return isInside(CursorEventState.getLatestDesktopPx(store), visibleBoundsPx);
}


/**
 * Scroll the band of list page pageVe that its row rowVe is in (the list, or a pinned band, which scrolls when it is
 * full) to the position nextScrollPx gives, from the current position, the band's viewport height, and the extent of
 * the row and the rows either side of it.
 */
function scrollListPageRowBand(
  store: StoreContextModel,
  pageVe: VisualElement,
  rowVe: VisualElement,
  nextScrollPx: (scrollPx: number, viewportHeightPx: number, contextTopPx: number, contextBottomPx: number) => number,
): void {
  if (!pageVe.listChildAreaBoundsPx || !pageVe.listViewportBoundsPx || rowVe.listPageRowBand == null) { return; }
  const band = rowVe.listPageRowBand;
  const scrollVeid = pageScrollVeid(store, pageVe);
  const [viewportHeightPx, contentHeightPx] =
    band == "top" ? [pageVe.listPagePinnedTopHeightPx, pageVe.listPagePinnedTopContentHeightPx] :
      band == "bottom" ? [pageVe.listPagePinnedBottomHeightPx, pageVe.listPagePinnedBottomContentHeightPx] :
        [pageVe.listViewportBoundsPx.h, pageVe.listChildAreaBoundsPx.h];
  const maxScrollPx = contentHeightPx - viewportHeightPx;
  if (maxScrollPx <= 0) { return; }
  const scrollProp = band == "middle"
    ? store.perItem.getPageScrollYProp(scrollVeid)
    : store.perItem.getListPageBandScrollYProp(scrollVeid, band);
  const scrollPx = scrollProp * maxScrollPx;
  const rowHeightPx = rowVe.boundsPx.h;
  // List rows are all the same height, so the neighbours span one row height either side.
  const contextTopPx = Math.max(0, rowVe.boundsPx.y - rowHeightPx);
  const contextBottomPx = Math.min(contentHeightPx, rowVe.boundsPx.y + 2 * rowHeightPx);
  const nextPx = Math.max(0, Math.min(maxScrollPx, nextScrollPx(scrollPx, viewportHeightPx, contextTopPx, contextBottomPx)));
  if (nextPx == scrollPx) { return; }
  if (band == "middle") {
    store.perItem.setPageScrollYProp(scrollVeid, nextPx / maxScrollPx);
  } else {
    store.perItem.setListPageBandScrollYProp(scrollVeid, band, nextPx / maxScrollPx);
  }
}

export const PageFns = {
  findOutermostListPage: (visualElement: VisualElement): VisualElement => {
    let targetVe = visualElement;
    let currVe: VisualElement | null = visualElement;
    while (currVe != null) {
      if (isPage(currVe.displayItem) && asPageItem(currVe.displayItem).arrangeAlgorithm === ArrangeAlgorithm.List) {
        targetVe = currVe;
      }
      if (currVe.flags & VisualElementFlags.Popup) {
        break;
      }
      currVe = currVe.parentPath ? VesCache.current.readNode(currVe.parentPath) ?? null : null;
    }
    return targetVe;
  },

  switchToOutermostListPageMaybe: (
    visualElement: VisualElement,
    store: StoreContextModel,
    previousFocusPath?: VisualElementPath | null,
    previousCurrentVeid?: Veid | null,
  ): void => {
    const targetVe = PageFns.findOutermostListPage(visualElement);
    // If the target is currently rendered as a popup and doesn't already have focus,
    // don't switch pages - just let focus be set on the popup.
    // But if it already has focus (user clicking again), make it the root.
    if ((targetVe.flags & VisualElementFlags.Popup) && !(targetVe.flags & VisualElementFlags.HasToolbarFocus)) {
      return;
    }
    const targetVeid = VeFns.actualVeidFromVe(targetVe);
    const currentVeid = store.history.currentPageVeid();

    // If we clicked on a page that is the selected item in a list page (ListPageRoot),
    // switch to that page directly as the new root instead of the parent list page.
    if (isPage(visualElement.displayItem) && (visualElement.flags & VisualElementFlags.ListPageRoot)) {
      const clickedVeid = VeFns.actualVeidFromVe(visualElement);
      if (clickedVeid.itemId !== currentVeid?.itemId || clickedVeid.linkIdMaybe !== currentVeid?.linkIdMaybe) {
        switchToPage(store, clickedVeid, true, false, false);
        const switchedToVeid = store.history.currentPageVeid();
        const switchedRoot = previousCurrentVeid != null &&
          switchedToVeid != null &&
          (previousCurrentVeid.itemId !== switchedToVeid.itemId ||
            previousCurrentVeid.linkIdMaybe !== switchedToVeid.linkIdMaybe);
        if (previousFocusPath && switchedRoot) {
          store.history.changeParentPageFocusPath(previousFocusPath);
        }
        return;
      }
    }

    if (isPage(targetVe.displayItem) && (targetVeid.itemId !== currentVeid?.itemId || targetVeid.linkIdMaybe !== currentVeid?.linkIdMaybe)) {
      let focusPath = VeFns.computeFocusPathRelativeToRoot(visualElement, targetVeid);

      // If we're clicking directly on the root list page (not through a nested child),
      // restore focus to a previously focused page if one was saved (from navigating away).
      // If there's no saved focus (first time clicking into this page from translucent view),
      // focus stays on the root list page.
      const clickedVeid = VeFns.actualVeidFromVe(visualElement);
      if (clickedVeid.itemId === targetVeid.itemId && clickedVeid.linkIdMaybe === targetVeid.linkIdMaybe) {
        // Check if there's a saved focused page for this list page
        const savedFocusedVeid = store.perItem.getFocusedListPageItem(targetVeid);
        let targetFocusVeid: Veid | null = null;

        if (!isEmptyVeid(savedFocusedVeid)) {
          // Use the saved focused page (user navigated away and is returning)
          targetFocusVeid = savedFocusedVeid;
          // Clear the saved focus after using it
          store.perItem.clearFocusedListPageItem(targetVeid);
        }
        // Note: We no longer walk the selection chain when there's no saved focus.
        // This ensures that when clicking into a translucent list page for the first time,
        // focus stays on the root list page rather than jumping to a nested selected page.

        // Switch to page with default focus (so arrange runs and creates VEs)
        switchToPage(store, targetVeid, true, false, false, focusPath);

        // After arrange, find the correct path from topTitledPages for the target focus
        if (targetFocusVeid) {
          const topPages = store.topTitledPages.get();

          // Find the path in topTitledPages that matches targetFocusVeid
          let targetPath: string | null = null;
          for (const pagePath of topPages) {
            const pageVeid = VeFns.veidFromPath(pagePath);
            if (pageVeid.itemId === targetFocusVeid.itemId) {
              targetPath = pagePath;
              break;
            }
          }

          if (targetPath) {
            store.history.setFocus(targetPath);
            arrangeNow(store, "switch-to-outermost-list-page-restore-focus");
            store.touchToolbar();
          }
        }
      } else {
        switchToPage(store, targetVeid, true, false, false, focusPath);
        const switchedToVeid = store.history.currentPageVeid();
        const switchedRoot = previousCurrentVeid != null &&
          switchedToVeid != null &&
          (previousCurrentVeid.itemId !== switchedToVeid.itemId ||
            previousCurrentVeid.linkIdMaybe !== switchedToVeid.linkIdMaybe);
        if (previousFocusPath && switchedRoot) {
          store.history.changeParentPageFocusPath(previousFocusPath);
        }
      }
    } else if (isPage(targetVe.displayItem) && isPage(visualElement.displayItem) &&
      !(visualElement.flags & VisualElementFlags.ListPageRoot)) {
      // The outermost list page is already the current page, but we clicked on a nested page
      // (e.g., a page inside a spatial page displayed in the selectedVes area of the list).
      // In this case, switch to the clicked page directly.
      // But don't switch if we clicked on the selectedVes page itself (ListPageRoot) - that
      // should just receive focus, not become the new root.
      const clickedVeid = VeFns.actualVeidFromVe(visualElement);
      if (clickedVeid.itemId !== currentVeid?.itemId || clickedVeid.linkIdMaybe !== currentVeid?.linkIdMaybe) {
        switchToPage(store, clickedVeid, true, false, false);
        const switchedToVeid = store.history.currentPageVeid();
        const switchedRoot = previousCurrentVeid != null &&
          switchedToVeid != null &&
          (previousCurrentVeid.itemId !== switchedToVeid.itemId ||
            previousCurrentVeid.linkIdMaybe !== switchedToVeid.linkIdMaybe);
        if (previousFocusPath && switchedRoot) {
          store.history.changeParentPageFocusPath(previousFocusPath);
        }
      }
    }
  },



  /**
   * The absolute top level page.
   */
  umbrellaPage: () => umbrellaPage(),

  /**
   * A page to hold an item when the user navigates to the URL of a non-page item.
   */
  soloItemHolderPage: () => soloItemHolderPage(),

  /**
   * Create a page item.
   */
  create: (ownerId: Uid, parentId: Uid, relationshipToParent: string, title: string, ordering: Uint8Array): PageItem => {
    let id = newUid();
    markChildrenLoadAsInitiatedOrComplete(id);
    return ({
      origin: null,
      itemType: ItemType.Page,
      ownerId,
      id,
      parentId,
      relationshipToParent,
      field: null,
      groupId: null,
      pinnedTo: null,
      creationDate: currentUnixTimeSeconds(),
      lastModifiedDate: currentUnixTimeSeconds(),
      dateTime: currentUnixTimeSeconds(),
      endDateTime: null,
      ordering,
      title,
      spatialPositionGr: { x: 0.0, y: 0.0 },


      spatialWidthGr: 4.0 * GRID_SIZE,

      naturalAspect: 2.0,
      backgroundColorIndex: 0,

      innerSpatialWidthGr: 60.0 * GRID_SIZE,
      listWidthGr: 8 * GRID_SIZE,
      arrangeAlgorithm: ArrangeAlgorithm.SpatialStretch,
      defaultPopupPositionGr: { x: 30.0 * GRID_SIZE, y: 15.0 * GRID_SIZE },
      defaultPopupWidthGr: 10.0 * GRID_SIZE,
      popupPositionGr: null,
      popupWidthGr: null,
      gridNumberOfColumns: 6,
      gridCellAspect: 1.5,
      docWidthBl: DEFAULT_DOCUMENT_WIDTH_BL,
      justifiedRowAspect: 7.0,
      calendarDayRowHeightBl: CALENDAR_DAY_ROW_HEIGHT_BL,

      orderChildrenBy: "value[ASC]",

      flags: PageFlags.None,
      permissionFlags: PermissionFlags.None,

      tableColumns: [{
        name: "Title",
        widthGr: 8 * GRID_SIZE,
      }],

      numberOfVisibleColumns: 1,
      savedTableSettings: null,
      computed_children: [],
      computed_attachments: [],
      childrenLoaded: false,

      pendingPopupPositionGr: null,
      pendingPopupWidthGr: null,

      defaultCellPopupPositionNorm: { x: 0.5, y: 0.5 },
      defaultCellPopupWidthNorm: 0.6,
      cellPopupPositionNorm: null,
      cellPopupWidthNorm: null,
      pendingCellPopupPositionNorm: null,
      pendingCellPopupWidthNorm: null,
    });
  },

  fromObject: (o: any, origin: string | null): PageItem => {
    // TODO: dynamic type check of o.
    return ({
      origin,
      capabilities: normalizeItemCapabilities(o.capabilities),
      itemType: o.itemType,
      ownerId: o.ownerId,
      id: o.id,
      parentId: o.parentId ? o.parentId : null,
      relationshipToParent: o.relationshipToParent,
      field: o.field ?? null,
      groupId: o.groupId ?? null,
      pinnedTo: o.pinnedTo ?? null,
      creationDate: o.creationDate,
      lastModifiedDate: o.lastModifiedDate,
      dateTime: o.dateTime,
      endDateTime: o.endDateTime ?? null,
      ordering: new Uint8Array(o.ordering),
      title: o.title,
      spatialPositionGr: o.spatialPositionGr,


      spatialWidthGr: o.spatialWidthGr,

      naturalAspect: o.naturalAspect,
      backgroundColorIndex: o.backgroundColorIndex,

      innerSpatialWidthGr: o.innerSpatialWidthGr,
      listWidthGr: o.listWidthGr ?? o.tableColumns?.[0]?.widthGr ?? 8 * GRID_SIZE,
      arrangeAlgorithm: o.arrangeAlgorithm,
      defaultPopupPositionGr: o.defaultPopupPositionGr,
      defaultPopupWidthGr: o.defaultPopupWidthGr,
      popupPositionGr: o.popupPositionGr ?? null,
      popupWidthGr: o.popupWidthGr ?? null,
      gridNumberOfColumns: o.gridNumberOfColumns,
      gridCellAspect: o.gridCellAspect,
      docWidthBl: o.docWidthBl,
      justifiedRowAspect: o.justifiedRowAspect,
      calendarDayRowHeightBl: CALENDAR_DAY_ROW_HEIGHT_BL,

      orderChildrenBy: o.orderChildrenBy,

      flags: o.flags,
      permissionFlags: o.permissionFlags,

      tableColumns: o.tableColumns.map((column: TableColumn) => ({ ...column })),
      numberOfVisibleColumns: o.numberOfVisibleColumns,
      savedTableSettings: o.savedTableSettings ?? null,

      computed_children: [],
      computed_attachments: [],

      childrenLoaded: false,

      pendingPopupPositionGr: null,
      pendingPopupWidthGr: null,

      defaultCellPopupPositionNorm: o.defaultCellPopupPositionNorm ?? { x: 0.5, y: 0.5 },
      defaultCellPopupWidthNorm: o.defaultCellPopupWidthNorm ?? 0.6,
      cellPopupPositionNorm: o.cellPopupPositionNorm ?? null,
      cellPopupWidthNorm: o.cellPopupWidthNorm ?? null,
      pendingCellPopupPositionNorm: null,
      pendingCellPopupWidthNorm: null,
    });
  },

  toObject: (p: PageItem): object => {
    return ({
      itemType: p.itemType,
      ownerId: p.ownerId,
      id: p.id,
      parentId: p.parentId == EMPTY_UID ? null : p.parentId,
      relationshipToParent: p.relationshipToParent,
      field: p.field,
      groupId: p.groupId,
      pinnedTo: p.pinnedTo,
      creationDate: p.creationDate,
      lastModifiedDate: p.lastModifiedDate,
      dateTime: p.dateTime,
      endDateTime: p.endDateTime,
      ordering: Array.from(p.ordering),
      title: p.title,
      spatialPositionGr: p.spatialPositionGr,


      spatialWidthGr: p.spatialWidthGr,

      naturalAspect: p.naturalAspect,
      backgroundColorIndex: p.backgroundColorIndex,

      innerSpatialWidthGr: p.innerSpatialWidthGr,
      listWidthGr: p.listWidthGr,
      arrangeAlgorithm: p.arrangeAlgorithm,
      defaultPopupPositionGr: p.defaultPopupPositionGr,
      defaultPopupWidthGr: p.defaultPopupWidthGr,
      gridNumberOfColumns: p.gridNumberOfColumns,
      gridCellAspect: p.gridCellAspect,
      docWidthBl: p.docWidthBl,
      justifiedRowAspect: p.justifiedRowAspect,
      calendarDayRowHeightBl: CALENDAR_DAY_ROW_HEIGHT_BL,

      orderChildrenBy: p.orderChildrenBy,

      permissionFlags: p.permissionFlags,
      flags: p.flags,

      tableColumns: p.tableColumns.map(column => ({ ...column })),
      numberOfVisibleColumns: p.numberOfVisibleColumns,
      savedTableSettings: p.savedTableSettings ?? undefined,
      popupPositionGr: p.popupPositionGr ?? undefined,
      popupWidthGr: p.popupWidthGr ?? undefined,
      defaultCellPopupPositionNorm: p.defaultCellPopupPositionNorm,
      defaultCellPopupWidthNorm: p.defaultCellPopupWidthNorm,
      cellPopupPositionNorm: p.cellPopupPositionNorm ?? undefined,
      cellPopupWidthNorm: p.cellPopupWidthNorm ?? undefined,
    });
  },

  pageTitleStyle: (): InfuTextStyle => {
    return { fontSize: 32, lineHeightMultiplier: 1.5, isBold: true, isCode: false, alignClass: "text-left" };
  },

  pageTitleStyle_List: (): InfuTextStyle => {
    return { fontSize: 16, lineHeightMultiplier: 1.0, isBold: true, isCode: false, alignClass: "text-left" };
  },

  documentTitleStyle: (): InfuTextStyle => {
    return getTextStyleForNote(NoteFlags.Heading1);
  },

  showDocumentTitleInDocument: (page: PageMeasurable): boolean => {
    return page.arrangeAlgorithm == ArrangeAlgorithm.Document && !(page.flags & PageFlags.HideDocumentTitle);
  },

  /**
   * Whether the title in a page popup's title bar can be edited in place. Document pages that show their title in
   * the document are edited there instead.
   */
  headerTitleIsEditable: (page: PageItem): boolean => {
    return itemCanEdit(page) && !PageFns.showDocumentTitleInDocument(page);
  },

  /**
   * Whether the page title being edited is the one in a header (rather than the one in the document). Only one of
   * the two can have the ":title" element id at a time.
   */
  isEditingHeaderTitle: (store: StoreContextModel, page: PageItem, vePath: VisualElementPath): boolean => {
    const textEditInfo = store.overlay.textEditInfo();
    if (textEditInfo == null || textEditInfo.itemPath != vePath) { return false; }
    return !!textEditInfo.pageHeaderTitle || !PageFns.showDocumentTitleInDocument(page);
  },

  showEmbeddedInteractiveTitle: (page: PageMeasurable): boolean => {
    return !(page.flags & PageFlags.HideEmbeddedInteractiveTitle);
  },

  embeddedInteractiveTitleHeightBl: (page: PageMeasurable): number => {
    return pageEmbeddedInteractiveTitleHeightBl(page);
  },

  calcDocumentTitleHeightBl: (page: PageItem): number => {
    const titleText = page.title == "" ? " " : page.title;
    return measureLineCount(titleText, page.docWidthBl, NoteFlags.Heading1);
  },

  calcTitleSpatialDimensionsBl: (page: PageItem): Dimensions => {
    const style = PageFns.pageTitleStyle();
    const widthBl = measureWidthBl(page.title, style);
    return { w: widthBl, h: style.lineHeightMultiplier };
  },

  calcSpatialDimensionsBl: (page: PageMeasurable, adjustBl?: Dimensions): Dimensions => {
    let bh = Math.round(page.spatialWidthGr / GRID_SIZE / page.naturalAspect * 2.0) / 2.0;
    const result = { w: page.spatialWidthGr / GRID_SIZE, h: bh < 0.5 ? 0.5 : bh };
    if (adjustBl) {
      result.h += adjustBl.h;
      result.w += adjustBl.w;
    }
    return result;
  },

  /**
   * Block size of a document page's content, given the rendered width of its document column (childAreaBoundsPx.w).
   */
  calcDocumentBlockSizePx: (page: PageItem, documentWidthPx: number): Dimensions => {
    const totalWidthBl = page.docWidthBl + PAGE_DOCUMENT_LEFT_MARGIN_BL + PAGE_DOCUMENT_RIGHT_MARGIN_BL;
    const scale = totalWidthBl <= 0 ? 1.0 : documentWidthPx / (totalWidthBl * NATURAL_BLOCK_SIZE_PX.w);
    return { w: NATURAL_BLOCK_SIZE_PX.w * scale, h: NATURAL_BLOCK_SIZE_PX.h * scale };
  },

  /**
   * The block size used to position and size source-anchored popups over a page whose children are not laid out on
   * its spatial grid, or null if the page's spatial grid is used. Such popups are positioned relative to the page's
   * (scrollable) viewport rather than its child area.
   */
  pageHasNonSpatialPopupContainer: (page: PageItem): boolean => {
    return page.arrangeAlgorithm == ArrangeAlgorithm.Document ||
      page.arrangeAlgorithm == ArrangeAlgorithm.Grid ||
      page.arrangeAlgorithm == ArrangeAlgorithm.Justified ||
      page.arrangeAlgorithm == ArrangeAlgorithm.Catalog ||
      page.arrangeAlgorithm == ArrangeAlgorithm.List ||
      page.arrangeAlgorithm == ArrangeAlgorithm.Table;
  },

  calcNonSpatialPopupBlockSizePxMaybe: (page: PageItem, childAreaBoundsPx: BoundingBox): Dimensions | null => {
    switch (page.arrangeAlgorithm) {
      case ArrangeAlgorithm.Document:
        return PageFns.calcDocumentBlockSizePx(page, childAreaBoundsPx.w);
      case ArrangeAlgorithm.Grid:
      case ArrangeAlgorithm.Justified:
      case ArrangeAlgorithm.Catalog:
      case ArrangeAlgorithm.List:
      case ArrangeAlgorithm.Table:
        // Children are scaled to fit their cells (or drawn as list rows), so there is no page block size. Use the natural one.
        return { w: NATURAL_BLOCK_SIZE_PX.w, h: NATURAL_BLOCK_SIZE_PX.h };
      default:
        return null;
    }
  },

  calcInnerSpatialDimensionsBl: (page: PageMeasurable): Dimensions => {
    return ({
      w: page.innerSpatialWidthGr / GRID_SIZE,
      h: Math.floor(page.innerSpatialWidthGr / GRID_SIZE / page.naturalAspect)
    });
  },

  calcGeometry_Spatial: (
    page: PageMeasurable, containerBoundsPx: BoundingBox, containerInnerSizeBl: Dimensions,
    parentIsPopup: boolean, emitHitboxes: boolean, isPopup: boolean,
    hasChildChanges: boolean, hasDefaultChanges: boolean, smallScreenMode: boolean): ItemGeometry => {

    const sizeBl = PageFns.calcSpatialDimensionsBl(page);
    const blockSizePx = {
      w: containerBoundsPx.w / containerInnerSizeBl.w,
      h: containerBoundsPx.h / containerInnerSizeBl.h
    };
    const boundsPx = {
      x: (page.spatialPositionGr.x / GRID_SIZE) * blockSizePx.w + containerBoundsPx.x,
      y: (page.spatialPositionGr.y / GRID_SIZE) * blockSizePx.h + containerBoundsPx.y,
      w: sizeBl.w * blockSizePx.w + ITEM_BORDER_WIDTH_PX,
      h: sizeBl.h * blockSizePx.h + ITEM_BORDER_WIDTH_PX,
    };

    if (!isPopup && !pageUsesEmbeddedInteractiveMode(page)) {
      const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
      const popupClickBoundsPx = parentIsPopup
        ? cloneBoundingBox(innerBoundsPx)!
        : {
          x: innerBoundsPx.w / 3.0, y: innerBoundsPx.h / 3.0,
          w: innerBoundsPx.w / 3.0, h: innerBoundsPx.h / 3.0
        };
      const result = ({
        boundsPx,
        blockSizePx,
        viewportBoundsPx: boundsPx,
        hitboxes: !emitHitboxes ? [] : [
          HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
          HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
          HitboxFns.create(HitboxFlags.ContentEditable, innerBoundsPx),
        ],
      });
      if (!smallScreenMode) {
        result.hitboxes.push(HitboxFns.create(HitboxFlags.ShowPointer, popupClickBoundsPx));
        result.hitboxes.push(HitboxFns.create(HitboxFlags.OpenPopup, popupClickBoundsPx));
      }
      result.hitboxes.push(HitboxFns.create(
        HitboxFlags.Attach,
        calcSpatialAttachmentHitboxBoundsPx(innerBoundsPx, blockSizePx.w, blockSizePx.h, page.computed_attachments.length),
      ));
      result.hitboxes.push(HitboxFns.create(HitboxFlags.Resize, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX }));
      return result;
    }

    let headerHeightBl = pageHeaderHeightBl(page, isPopup);
    let viewportBoundsPx = cloneBoundingBox(boundsPx)!;
    boundsPx.h = boundsPx.h + headerHeightBl * blockSizePx.h;
    viewportBoundsPx.y = viewportBoundsPx.y + headerHeightBl * blockSizePx.h;

    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);

    const hitboxes = [
      // Dragging should come from the title bar, not invisible strips around the page border.
      HitboxFns.create(HitboxFlags.Move | HitboxFlags.Click | HitboxFlags.ContentEditable, { x: 0, y: 0, h: blockSizePx.h * headerHeightBl, w: innerBoundsPx.w }),
      HitboxFns.create(HitboxFlags.Resize, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX + 2, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX + 2, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX }),
    ];

    if (isPopup) {
      const actionLayout = calcPagePopupActionStripLayout(innerBoundsPx.w, Math.round(blockSizePx.h * headerHeightBl), hasChildChanges, hasDefaultChanges);
      const childAction = actionLayout.actions.find(action => action.key === "child");
      const defaultAction = actionLayout.actions.find(action => action.key === "default");
      if (headerHeightBl > 0 && childAction) {
        hitboxes.push(HitboxFns.create(HitboxFlags.AnchorChild, childAction.boundsPx));
      }
      if (headerHeightBl > 0 && defaultAction) {
        hitboxes.push(HitboxFns.create(HitboxFlags.AnchorDefault, defaultAction.boundsPx));
      }
    }

    const result = {
      boundsPx,
      viewportBoundsPx,
      blockSizePx,
      hitboxes: !emitHitboxes ? [] : hitboxes,
    };

    return result;
  },

  calcGeometry_InCell: (
    page: PageMeasurable, cellBoundsPx: BoundingBox,
    expandable: boolean, parentIsPopup: boolean,
    parentIsDock: boolean, isPopup: boolean,
    hasChildChanges: boolean, hasDefaultChanges: boolean,
    ignoreCellHeight: boolean, smallScreenMode: boolean): ItemGeometry => {

    const treatAsEmbeddedInteractive =
      pageUsesEmbeddedInteractiveMode(page) ||
      (parentIsDock && dockForcesEmbeddedInteractiveArrangeAlgorithm(page.arrangeAlgorithm));

    if (!isPopup && !treatAsEmbeddedInteractive) {
      const sizeBl = PageFns.calcSpatialDimensionsBl(page);
      let boundsPx;
      if (ignoreCellHeight) {
        const aspect = sizeBl.w / sizeBl.h;
        boundsPx = {
          x: cellBoundsPx.x,
          w: cellBoundsPx.w,
          h: Math.round(cellBoundsPx.w / aspect),
          y: Math.round(cellBoundsPx.y + (cellBoundsPx.h - (cellBoundsPx.w / aspect)) / 2.0)
        };
      } else {
        boundsPx = calcBoundsInCell(sizeBl, cellBoundsPx);
      }
      const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);

      if (expandable) {
        const hitboxes = [
          HitboxFns.create(HitboxFlags.ShiftLeft, { x: 0, y: 0, h: innerBoundsPx.h, w: RESIZE_BOX_SIZE_PX }),
          HitboxFns.create(HitboxFlags.ShiftLeft, { x: 0, y: 0, h: RESIZE_BOX_SIZE_PX, w: innerBoundsPx.w }),
          HitboxFns.create(HitboxFlags.ShiftLeft, { x: 0, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX, w: innerBoundsPx.w }),
          HitboxFns.create(HitboxFlags.ShiftLeft, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX, y: 0, h: innerBoundsPx.h, w: RESIZE_BOX_SIZE_PX }),
        ];
        return ({
          boundsPx: cloneBoundingBox(boundsPx)!,
          blockSizePx: NATURAL_BLOCK_SIZE_PX,
          viewportBoundsPx: boundsPx,
          hitboxes
        });
      }

      const popupClickBoundsPx = parentIsPopup
        ? cloneBoundingBox(innerBoundsPx)!
        : {
          x: innerBoundsPx.w / 3.0, y: innerBoundsPx.h / 3.0,
          w: innerBoundsPx.w / 3.0, h: innerBoundsPx.h / 3.0
        };

      const hitboxes = [
        HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
        HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
      ];

      if (!smallScreenMode) {
        hitboxes.push(HitboxFns.create(HitboxFlags.ShowPointer, popupClickBoundsPx));
        hitboxes.push(HitboxFns.create(HitboxFlags.OpenPopup, popupClickBoundsPx));
      }

      return ({
        boundsPx: cloneBoundingBox(boundsPx)!,
        viewportBoundsPx: cloneBoundingBox(boundsPx)!,
        blockSizePx: NATURAL_BLOCK_SIZE_PX,
        hitboxes,
      });
    }

    // page types with a header.

    const headerHeightBl = pageHeaderHeightBl(page, isPopup);
    const adjustedCellBoundsPx = cloneBoundingBox(cellBoundsPx)!;
    adjustedCellBoundsPx.h -= headerHeightBl * NATURAL_BLOCK_SIZE_PX.h;
    if (adjustedCellBoundsPx.h < 10) { adjustedCellBoundsPx.h = 10; } // TODO (LOW): better behavior for small sizing.

    const sizeBl = PageFns.calcSpatialDimensionsBl(page);

    let boundsPx;
    if (ignoreCellHeight) {
      // In the dock, height is resized in px against the dock width, so don't quantize to the page's spatial blocks.
      const aspect = parentIsDock ? page.naturalAspect : sizeBl.w / sizeBl.h;
      boundsPx = {
        x: adjustedCellBoundsPx.x,
        w: adjustedCellBoundsPx.w,
        h: Math.round(adjustedCellBoundsPx.w / aspect),
        y: Math.round(adjustedCellBoundsPx.y + (adjustedCellBoundsPx.h - (adjustedCellBoundsPx.w / aspect)) / 2.0)
      };
    } else {
      boundsPx = calcBoundsInCell(sizeBl, adjustedCellBoundsPx);
    }

    const viewportBoundsPx = cloneBoundingBox(boundsPx)!;
    boundsPx.h += headerHeightBl * NATURAL_BLOCK_SIZE_PX.h;
    viewportBoundsPx.y += headerHeightBl * NATURAL_BLOCK_SIZE_PX.h
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);

    const blockSizePx = cloneDimensions(NATURAL_BLOCK_SIZE_PX)!;

    const hitboxes: Array<{ type: HitboxFlags, boundsPx: BoundingBox, meta: HitboxMeta | null }> = [];

    if (isPopup) {
      const actionLayout = calcPagePopupActionStripLayout(innerBoundsPx.w, Math.round(NATURAL_BLOCK_SIZE_PX.h * headerHeightBl), hasChildChanges, hasDefaultChanges);

      hitboxes.push(
        // Keep page dragging on the title bar only.
        HitboxFns.create(HitboxFlags.Move | HitboxFlags.ContentEditable | HitboxFlags.Click, { x: 0, y: 0, h: NATURAL_BLOCK_SIZE_PX.h * headerHeightBl, w: innerBoundsPx.w })
      );

      if (!parentIsDock) {
        hitboxes.push(HitboxFns.create(HitboxFlags.Resize, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX }));
      }

      if (parentIsDock) {
        hitboxes.push(HitboxFns.create(HitboxFlags.VerticalResize, { x: 0, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX, w: innerBoundsPx.w }));
      }

      const childAction = actionLayout.actions.find(action => action.key === "child");
      const defaultAction = actionLayout.actions.find(action => action.key === "default");
      if (headerHeightBl > 0 && childAction) {
        hitboxes.push(HitboxFns.create(HitboxFlags.AnchorChild, childAction.boundsPx));
      }
      if (headerHeightBl > 0 && defaultAction) {
        hitboxes.push(HitboxFns.create(HitboxFlags.AnchorDefault, defaultAction.boundsPx));
      }
    } else {
      hitboxes.push(
        // Keep page dragging on the title bar only.
        HitboxFns.create(HitboxFlags.Move | HitboxFlags.ContentEditable | HitboxFlags.Click, { x: 0, y: 0, h: NATURAL_BLOCK_SIZE_PX.h * headerHeightBl, w: innerBoundsPx.w })
      );

      if (!parentIsDock) {
        hitboxes.push(HitboxFns.create(HitboxFlags.Resize, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX }));
      }

      if (parentIsDock) {
        hitboxes.push(HitboxFns.create(HitboxFlags.VerticalResize, { x: 0, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX, w: innerBoundsPx.w }));
      }
      let anchorRightOffset = RESIZE_BOX_SIZE_PX;
      if (hasChildChanges) {
        hitboxes.push(HitboxFns.create(HitboxFlags.AnchorChild, { x: innerBoundsPx.w - ANCHOR_BOX_SIZE_PX - anchorRightOffset, y: innerBoundsPx.h - ANCHOR_BOX_SIZE_PX - RESIZE_BOX_SIZE_PX, w: ANCHOR_BOX_SIZE_PX, h: ANCHOR_BOX_SIZE_PX }));
        anchorRightOffset += ANCHOR_BOX_SIZE_PX;
      }
      if (hasDefaultChanges) {
        hitboxes.push(HitboxFns.create(HitboxFlags.AnchorDefault, { x: innerBoundsPx.w - ANCHOR_BOX_SIZE_PX - anchorRightOffset, y: innerBoundsPx.h - ANCHOR_BOX_SIZE_PX - RESIZE_BOX_SIZE_PX, w: ANCHOR_BOX_SIZE_PX, h: ANCHOR_BOX_SIZE_PX }));
      }
    }

    const result = {
      boundsPx,
      blockSizePx,
      viewportBoundsPx,
      hitboxes,
    };

    return result;
  },

  calcGeometry_InComposite: (
    measurable: PageMeasurable, blockSizePx: Dimensions,
    compositeWidthBl: number, leftMarginBl: number,
    topPx: number, smallScreenMode: boolean): ItemGeometry => {

    let cloned = PageFns.asPageMeasurable(ItemFns.cloneMeasurableFields(measurable));
    if (cloned.spatialWidthGr > compositeWidthBl * GRID_SIZE) {
      cloned.spatialWidthGr = compositeWidthBl * GRID_SIZE;
    }
    const sizeBl = PageFns.calcSpatialDimensionsBl(cloned);
    const boundsPx = {
      x: leftMarginBl * blockSizePx.w + CONTAINER_IN_COMPOSITE_PADDING_PX,
      y: topPx,
      // The padding is a fixed number of px, so exceeds the width of a narrow page in a small document page (a preview).
      w: Math.max(0, (cloned.spatialWidthGr / GRID_SIZE) * blockSizePx.w - (CONTAINER_IN_COMPOSITE_PADDING_PX * 2) - 2),
      h: sizeBl.h * blockSizePx.h
    };
    let innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    const moveAreaRightPx = (leftMarginBl + compositeWidthBl) * blockSizePx.w;
    const popupClickBoundsPx =
    {
      x: innerBoundsPx.w / 3.0, y: innerBoundsPx.h / 3.0,
      w: innerBoundsPx.w / 3.0, h: innerBoundsPx.h / 3.0
    };
    const moveAreaBoundsPx = {
      x: moveAreaRightPx
        - boundsPx.x
        - COMPOSITE_MOVE_OUT_AREA_SIZE_PX
        - COMPOSITE_MOVE_OUT_AREA_MARGIN_PX
        - CONTAINER_IN_COMPOSITE_PADDING_PX
        - 2,
      y: innerBoundsPx.y + COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
      w: COMPOSITE_MOVE_OUT_AREA_SIZE_PX,
      h: innerBoundsPx.h - (COMPOSITE_MOVE_OUT_AREA_MARGIN_PX * 2)
    };
    const moveBoundsPx = compositeMoveOutHitboxBoundsPx(moveAreaBoundsPx);
    if (!pageUsesEmbeddedInteractiveMode(measurable)) {
      const result = ({
        boundsPx,
        blockSizePx,
        viewportBoundsPx: boundsPx,
        hitboxes: [
          HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
          HitboxFns.create(HitboxFlags.Move | HitboxFlags.ShowPointer, moveBoundsPx, { compositeMoveOut: true, allowOutsideBounds: true }),
          HitboxFns.create(
            HitboxFlags.Attach,
            calcSpatialAttachmentHitboxBoundsPx(innerBoundsPx, blockSizePx.w, blockSizePx.h, measurable.computed_attachments.length),
          ),
          HitboxFns.create(HitboxFlags.AttachComposite, {
            x: 0,
            y: innerBoundsPx.h - ATTACH_AREA_SIZE_PX,
            w: innerBoundsPx.w,
            h: ATTACH_AREA_SIZE_PX,
          }),
          HitboxFns.create(HitboxFlags.Resize, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX })
        ]
      });

      if (!smallScreenMode) {
        result.hitboxes.push(HitboxFns.create(HitboxFlags.ShowPointer, popupClickBoundsPx));
        result.hitboxes.push(HitboxFns.create(HitboxFlags.OpenPopup, popupClickBoundsPx));
      }

      return result;
    }

    let headerHeightBl = pageHeaderHeightBl(measurable, false);
    let viewportBoundsPx = cloneBoundingBox(boundsPx)!;
    boundsPx.h = boundsPx.h + headerHeightBl * blockSizePx.h;
    viewportBoundsPx.y = viewportBoundsPx.y + headerHeightBl * blockSizePx.h;
    innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);

    return {
      boundsPx,
      blockSizePx,
      viewportBoundsPx,
      hitboxes: [
        HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
        HitboxFns.create(HitboxFlags.Move | HitboxFlags.ShowPointer, moveBoundsPx, { compositeMoveOut: true, allowOutsideBounds: true }),
        HitboxFns.create(
          HitboxFlags.Attach,
          calcSpatialAttachmentHitboxBoundsPx(innerBoundsPx, blockSizePx.w, blockSizePx.h, measurable.computed_attachments.length),
        ),
        HitboxFns.create(HitboxFlags.AttachComposite, {
          x: 0,
          y: innerBoundsPx.h - ATTACH_AREA_SIZE_PX,
          w: innerBoundsPx.w,
          h: ATTACH_AREA_SIZE_PX,
        }),
        HitboxFns.create(HitboxFlags.Resize, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX })
      ]
    };
  },

  calcGeometry_Attachment: (page: PageMeasurable, parentBoundsPx: BoundingBox, parentInnerSizeBl: Dimensions, index: number, isSelected: boolean): ItemGeometry => {
    return calcGeometryOfAttachmentItemImpl(page, parentBoundsPx, parentInnerSizeBl, index, isSelected, true);
  },

  calcGeometry_ListItem: (_page: PageMeasurable, blockSizePx: Dimensions, row: number, col: number, widthBl: number, parentIsPopup: boolean, padTop: boolean, expandable: boolean, inTable: boolean): ItemGeometry => {
    const scale = blockSizePx.h / LINE_HEIGHT_PX;
    const innerBoundsPx = {
      x: 0.0,
      y: 0.0,
      w: blockSizePx.w * widthBl,
      h: blockSizePx.h
    };
    const boundsPx = {
      x: blockSizePx.w * col,
      y: blockSizePx.h * row + (padTop ? LIST_PAGE_TOP_PADDING_PX * scale : 0),
      w: blockSizePx.w * widthBl,
      h: blockSizePx.h
    };
    const clickAreaBoundsPx = {
      x: blockSizePx.w,
      y: 0.0,
      w: blockSizePx.w * (widthBl - 1),
      h: blockSizePx.h
    };
    const popupClickAreaBoundsPx = { x: 0.0, y: 0.0, w: blockSizePx.w, h: blockSizePx.h };
    const expandAreaBoundsPx = {
      x: boundsPx.w - blockSizePx.w,
      y: 0.0,
      w: blockSizePx.w,
      h: blockSizePx.h
    };
    const hitboxes = [
      HitboxFns.create(HitboxFlags.Click, clickAreaBoundsPx),
      HitboxFns.create(HitboxFlags.ShowPointer, clickAreaBoundsPx),
      HitboxFns.create(HitboxFlags.OpenPopup, popupClickAreaBoundsPx),
      HitboxFns.create(HitboxFlags.Move, innerBoundsPx)
    ];
    if (expandable) {
      hitboxes.push(HitboxFns.create(HitboxFlags.Expand, expandAreaBoundsPx));
    }
    return ({
      boundsPx,
      blockSizePx,
      viewportBoundsPx: null,
      hitboxes
    });
  },

  asPageMeasurable: (item: ItemTypeMixin): PageMeasurable => {
    if (item.itemType == ItemType.Page) { return item as PageMeasurable; }
    panic("not page measurable.");
  },

  handleClick: (visualElement: VisualElement, hitboxFlags: HitboxFlags, store: StoreContextModel, hitboxMeta: HitboxMeta | null = null): void => {
    if (isTableView(visualElement) && hitboxMeta?.colNum != null && (hitboxFlags & HitboxFlags.ContentEditable)) {
      const itemPath = VeFns.veToPath(visualElement);
      if (!itemCanEdit(visualElement.displayItem) || !itemCanEdit(VeFns.treeItem(visualElement))) {
        store.history.setFocus(itemPath);
        arrangeNow(store, "table-page-header-focus-only");
        return;
      }
      store.overlay.setTextEditInfo(store.history, {
        itemPath,
        itemType: ItemType.Page,
        colNum: hitboxMeta.colNum,
        startBl: hitboxMeta.startBl!,
        endBl: hitboxMeta.endBl!,
      });
      const editingPath = `${itemPath}:col${hitboxMeta.colNum}`;
      const el = document.getElementById(editingPath);
      if (el == null) {
        store.overlay.setTextEditInfo(store.history, null);
        store.history.setFocus(itemPath);
        arrangeNow(store, "table-page-edit-target-missing");
        return;
      }
      el.focus();
      const closestIdx = closestCaretPositionToClientPx(el, CursorEventState.getLatestClientPx());
      arrangeNow(store, "table-page-enter-column-edit");
      const freshEl = document.getElementById(editingPath);
      if (freshEl) { setCaretPosition(freshEl, closestIdx); }
      return;
    }
    const isRenderedEmbeddedInteractive = !!(visualElement.flags & VisualElementFlags.EmbeddedInteractiveRoot);
    const user = store.user.getUserMaybe();
    if (user != null && visualElement.displayItem.id == user.promptsPageId &&
        visualElement.actualLinkItemMaybe == null && (visualElement.flags & VisualElementFlags.LineItem) &&
        visualElement.parentPath != null && VeFns.veidFromPath(visualElement.parentPath).itemId == user.queriesPageId) {
      switchToPage(store, VeFns.actualVeidFromVe(visualElement), true, false, false);
      return;
    }
    if (handleListPageLineItemClickMaybe(visualElement, store)) { return; }
    if (isRenderedEmbeddedInteractive && (hitboxFlags & HitboxFlags.ContentEditable)) {
      PageFns.handleEditTitleClick(visualElement, store, undefined, true);
    } else if (isRenderedEmbeddedInteractive) {
      // As for a root list page, a background click on an embedded list page gives it keyboard focus (without a
      // focus ring, since it is incidental to the click).
      if (asPageItem(visualElement.displayItem).arrangeAlgorithm == ArrangeAlgorithm.List &&
        !(visualElement.flags & VisualElementFlags.DockItem)) {
        store.history.setFocus(VeFns.veToPath(visualElement), true);
        PageFns.setDefaultListPageSelectedItemMaybe(store, VeFns.actualVeidFromVe(visualElement));
        arrangeNow(store, "embedded-list-page-background-focus");
      }
      return;
    } else {
      if (!isVeTranslucentPage(visualElement) && maybeEditDocumentPageRowFromClick(visualElement, store)) {
        return;
      }

      const isInDocumentPageClickContext = isInsideDocumentPageClickContext(visualElement);
      if (isInDocumentPageClickContext && !documentPageChildClickIsInsideVisibleBounds(visualElement, store)) {
        return;
      }

      const previousFocusPath = store.history.getFocusPathMaybe();
      const previousCurrentVeid = store.history.currentPageVeid();
      const focusPath = VeFns.veToPath(visualElement);
      store.history.setFocus(focusPath);

      if (hitboxMeta?.focusOnly) {
        arrangeNow(store, "page-focus-only");
        return;
      }

      if (isInDocumentPageClickContext) {
        const clickedVeid = VeFns.actualVeidFromVe(visualElement);
        const currentVeid = store.history.currentPageVeid();
        if (clickedVeid.itemId !== currentVeid?.itemId || clickedVeid.linkIdMaybe !== currentVeid?.linkIdMaybe) {
          switchToPage(store, clickedVeid, true, false, false);
        } else {
          arrangeNow(store, "page-document-child-focus");
        }
        return;
      }

      // Pages rendered in attachment columns of tables should open as root when clicked.
      // These cells don't reliably travel through the title-link path, so handle them here.
      if ((visualElement.flags & VisualElementFlags.InsideTable) &&
        (visualElement.flags & VisualElementFlags.Attachment)) {
        const clickedVeid = VeFns.actualVeidFromVe(visualElement);
        const currentVeid = store.history.currentPageVeid();
        if (clickedVeid.itemId !== currentVeid?.itemId || clickedVeid.linkIdMaybe !== currentVeid?.linkIdMaybe) {
          switchToPage(store, clickedVeid, true, false, false);
        }
        return;
      }

      // For pages rendered inside tables, a plain click on the row body should stop at focus.
      // This applies both to the first-column child and attachment columns, where title-link
      // clicks remain the explicit affordance for opening the page as root.
      if (visualElement.flags & VisualElementFlags.InsideTable) {
        arrangeNow(store, "page-line-item-focus");
        return;
      }

      // Find the outermost list page in the current hierarchy (e.g. if in a popup).
      // If it's different from the current page, switch to it.
      PageFns.switchToOutermostListPageMaybe(visualElement, store, previousFocusPath, previousCurrentVeid);
    }
  },

  handleLinkClick: (visualElement: VisualElement, store: StoreContextModel): void => {
    // For pages rendered inside tables, title-link clicks are the explicit affordance
    // for opening the clicked page as the new root, including attachment columns.
    if (visualElement.flags & VisualElementFlags.InsideTable) {
      const clickedVeid = VeFns.actualVeidFromVe(visualElement);
      const currentVeid = store.history.currentPageVeid();
      if (clickedVeid.itemId !== currentVeid?.itemId || clickedVeid.linkIdMaybe !== currentVeid?.linkIdMaybe) {
        switchToPage(store, clickedVeid, true, false, false);
      }
      return;
    }

    if (handleListPageLineItemClickMaybe(visualElement, store)) { return; }
    const previousFocusPath = store.history.getFocusPathMaybe();
    const previousCurrentVeid = store.history.currentPageVeid();
    const focusPath = VeFns.veToPath(visualElement);
    store.history.setFocus(focusPath);
    PageFns.switchToOutermostListPageMaybe(visualElement, store, previousFocusPath, previousCurrentVeid);
  },

  handleEditTitleClick: (visualElement: VisualElement, store: StoreContextModel, clientPxMaybe?: { x: number, y: number }, headerTitle?: boolean): void => {
    let itemPath = VeFns.veToPath(visualElement);
    const handledByList = handleListPageLineItemClickMaybe(visualElement, store);
    if (!itemCanEdit(visualElement.displayItem)) {
      if (!handledByList) {
        store.history.setFocus(itemPath);
        arrangeNow(store, "page-title-focus-only");
      }
      return;
    }
    const pageHeaderTitle = !!headerTitle && PageFns.showDocumentTitleInDocument(asPageItem(visualElement.displayItem));
    // Setting this moves the ":title" element id to the header title if that is the one being edited.
    store.overlay.setTextEditInfo(store.history, { itemPath, itemType: ItemType.Page, pageHeaderTitle });
    const editingPath = itemPath + ":title";
    const el = document.getElementById(editingPath)!;
    el.focus();
    const closestIdx = closestCaretPositionToClientPx(el, clientPxMaybe ?? CursorEventState.getLatestClientPx());
    arrangeNow(store, "page-enter-title-edit-mode");
    const freshEl = document.getElementById(editingPath)!;
    if (freshEl) {
      freshEl.focus();
      setCaretPosition(freshEl, closestIdx);
    }
  },

  handleOpenPopupClick: (visualElement: VisualElement, store: StoreContextModel, isFromAttachment?: boolean): void => {
    const parentVe = VesCache.current.readNode(visualElement.parentPath!)!;

    // Calculate source position for attachment popups in the current page coordinate system.
    let sourcePositionGr: { x: number, y: number } | null = null;
    if (isFromAttachment && visualElement.boundsPx) {
      const attachmentBoundsPx = VeFns.veBoundsRelativeToDesktopPx(store, visualElement);
      const attachmentCenterPx = {
        x: attachmentBoundsPx.x + attachmentBoundsPx.w / 2,
        y: attachmentBoundsPx.y + attachmentBoundsPx.h / 2
      };

      sourcePositionGr = VeFns.desktopPxToCurrentPageGr(store, attachmentCenterPx);

      if (sourcePositionGr == null) {
        // Fallback to the nearest page ancestor if the current-page VE is temporarily unavailable.
        let pageVe: VisualElement | null = parentVe;
        while (pageVe && !isPage(pageVe.displayItem)) {
          if (!pageVe.parentPath) { break; }
          pageVe = VesCache.current.readNode(pageVe.parentPath)!;
        }
        if (pageVe && isPage(pageVe.displayItem)) {
          sourcePositionGr = VeFns.desktopPxToPageGr(store, pageVe, attachmentCenterPx);
        }
      }
    }

    // line item in list page.
    const parentItem = parentVe.displayItem;
    if ((visualElement.flags & VisualElementFlags.LineItem) &&
      !(parentVe.flags & VisualElementFlags.DockItem) &&
      isPage(parentItem) && asPageItem(parentItem).arrangeAlgorithm == ArrangeAlgorithm.List) {
      const hitboxType = MouseActionState.get()?.hitboxTypeOnMouseDown ?? 0;
      if ((hitboxType & HitboxFlags.Click) && !(hitboxType & HitboxFlags.OpenPopup)) {
        handleListPageLineItemClickMaybe(visualElement, store);
        return;
      }
      const popupSpec = {
        actualVeid: VeFns.actualVeidFromVe(visualElement),
        vePath: VeFns.veToPath(visualElement),
        isFromAttachment,
        sourcePositionGr
      };
      if (isInsidePopupHierarchy(visualElement)) {
        store.history.pushPopup(popupSpec);
      } else {
        store.history.replacePopup(popupSpec);
      }
      requestArrange(store, "page-popup-open");
      return;
    }

    // inside a popup.
    if (isInsidePopupHierarchy(visualElement)) {
      store.history.pushPopup({
        actualVeid: VeFns.actualVeidFromVe(visualElement),
        vePath: VeFns.veToPath(visualElement),
        isFromAttachment,
        sourcePositionGr
      });
      requestArrange(store, "page-popup-open");
      return;
    }

    // not inside popup.
    store.history.replacePopup({
      actualVeid: VeFns.actualVeidFromVe(visualElement),
      vePath: VeFns.veToPath(visualElement),
      isFromAttachment,
      sourcePositionGr
    });
    requestArrange(store, "page-popup-open");
  },

  handleAnchorChildClick: (visualElement: VisualElement, store: StoreContextModel): void => {
    const popupPage = asPageItem(visualElement.displayItem);
    const parentId = visualElement.parentPath ? VeFns.itemIdFromPath(visualElement.parentPath) : popupPage.parentId;
    const parentPage = itemState.get(parentId);
    const isCellPopup = parentPage && isPage(parentPage) && asPageItem(parentPage).arrangeAlgorithm != ArrangeAlgorithm.SpatialStretch;

    if (isCellPopup) {
      if (popupPage.pendingCellPopupPositionNorm != null) {
        popupPage.cellPopupPositionNorm = popupPage.pendingCellPopupPositionNorm!;
        popupPage.pendingCellPopupPositionNorm = null;
      }
      if (popupPage.pendingCellPopupWidthNorm != null) {
        popupPage.cellPopupWidthNorm = popupPage.pendingCellPopupWidthNorm;
        popupPage.pendingCellPopupWidthNorm = null;
      }
    } else {
      if (popupPage.pendingPopupPositionGr != null) {
        popupPage.popupPositionGr = popupPage.pendingPopupPositionGr!;
        popupPage.pendingPopupPositionGr = null;
      }
      if (popupPage.pendingPopupWidthGr != null) {
        popupPage.popupWidthGr = popupPage.pendingPopupWidthGr;
        popupPage.pendingPopupWidthGr = null;
      }
    }
    serverOrRemote.updateItem(popupPage);
    requestArrange(store, "page-popup-anchor-child");
  },

  handleAnchorDefaultClick: (visualElement: VisualElement, store: StoreContextModel): void => {
    const popupPage = asPageItem(visualElement.displayItem);
    const parentId = visualElement.parentPath ? VeFns.itemIdFromPath(visualElement.parentPath) : popupPage.parentId;
    const parentPage = itemState.get(parentId);
    if (!parentPage || !isPage(parentPage)) { return; }
    const parentPageItem = asPageItem(parentPage);

    const isCellPopup = parentPageItem.arrangeAlgorithm != ArrangeAlgorithm.SpatialStretch;

    if (isCellPopup) {
      const currentPos = popupPage.pendingCellPopupPositionNorm ?? popupPage.cellPopupPositionNorm ?? parentPageItem.defaultCellPopupPositionNorm;
      const currentWidth = popupPage.pendingCellPopupWidthNorm ?? popupPage.cellPopupWidthNorm ?? parentPageItem.defaultCellPopupWidthNorm;

      parentPageItem.defaultCellPopupPositionNorm = { x: currentPos.x, y: currentPos.y };
      parentPageItem.defaultCellPopupWidthNorm = currentWidth;

      const changedPageIds = new Set<string>();
      if (clearCellPopupPositioning(popupPage)) {
        changedPageIds.add(popupPage.id);
      }

      for (const childId of parentPageItem.computed_children) {
        const child = itemState.get(childId);
        if (child == null) { continue; }
        const childPage = pageItemForPopupDefaultReset(child);
        if (childPage == null) { continue; }
        if (clearCellPopupPositioning(childPage)) {
          changedPageIds.add(childPage.id);
        }
      }

      for (const pageId of changedPageIds) {
        serverOrRemote.updateItem(itemState.get(pageId)!);
      }
    } else {
      const currentPos = popupPage.pendingPopupPositionGr ?? popupPage.popupPositionGr ?? parentPageItem.defaultPopupPositionGr;
      const currentWidth = popupPage.pendingPopupWidthGr ?? popupPage.popupWidthGr ?? parentPageItem.defaultPopupWidthGr;

      parentPageItem.defaultPopupPositionGr = { x: currentPos.x, y: currentPos.y };
      parentPageItem.defaultPopupWidthGr = currentWidth;

      const changedPageIds = new Set<string>();
      if (clearSpatialPopupPositioning(popupPage)) {
        changedPageIds.add(popupPage.id);
      }

      for (const childId of parentPageItem.computed_children) {
        const child = itemState.get(childId);
        if (child == null) { continue; }
        const childPage = pageItemForPopupDefaultReset(child);
        if (childPage == null) { continue; }
        if (clearSpatialPopupPositioning(childPage)) {
          changedPageIds.add(childPage.id);
        }
      }

      for (const pageId of changedPageIds) {
        serverOrRemote.updateItem(itemState.get(pageId)!);
      }
    }

    serverOrRemote.updateItem(parentPageItem);
    requestArrange(store, "page-popup-anchor-default");
  },

  handleShiftLeftClick: (visualElement: VisualElement, store: StoreContextModel): void => {
    const parentVeid = VeFns.actualVeidFromPath(visualElement.parentPath!);
    const selectedVeid = store.perItem.getSelectedListPageItem(parentVeid);
    if (isEmptyVeid(selectedVeid)) { return; }

    // Check if we're in a popup context by traversing up the parent chain
    let currentPath = visualElement.parentPath;
    let isInPopup = false;
    while (currentPath) {
      const parentVe = VesCache.current.readNode(currentPath);
      if (parentVe) {
        if (parentVe.flags & VisualElementFlags.Popup) {
          isInPopup = true;
          break;
        }
      }
      currentPath = VeFns.parentPath(currentPath);
    }

    if (isInPopup) {
      // Push to history so user can go back to current popup state
      store.history.pushPopup({ actualVeid: selectedVeid, vePath: VeFns.veToPath(visualElement) });
      requestArrange(store, "page-shift-left-popup");
    } else {
      // Switch to the page as the main application page
      switchToPage(store, selectedVeid, true, false, false);
    }
  },

  cloneMeasurableFields: (page: PageMeasurable): PageMeasurable => {
    return ({
      itemType: page.itemType,
      id: page.id,
      spatialPositionGr: page.spatialPositionGr,
      spatialWidthGr: page.spatialWidthGr,
      naturalAspect: page.naturalAspect,
      innerSpatialWidthGr: page.innerSpatialWidthGr,
      listWidthGr: page.listWidthGr,
      arrangeAlgorithm: page.arrangeAlgorithm,
      gridNumberOfColumns: page.gridNumberOfColumns,
      gridCellAspect: page.gridCellAspect,
      docWidthBl: page.docWidthBl,
      justifiedRowAspect: page.justifiedRowAspect,
      calendarDayRowHeightBl: CALENDAR_DAY_ROW_HEIGHT_BL,
      childrenLoaded: page.childrenLoaded,
      computed_children: page.computed_children,
      computed_attachments: page.computed_attachments,
      flags: page.flags,
      tableColumns: page.tableColumns,
      numberOfVisibleColumns: page.numberOfVisibleColumns,
    });
  },

  debugSummary: (pageItem: PageItem) => {
    return "[page] " + pageItem.title;
  },

  getPopupPositionGr: (pageItem: PageItem): Vector => {
    if (pageItem.pendingPopupPositionGr != null) {
      return pageItem.pendingPopupPositionGr;
    }
    if (pageItem.popupPositionGr != null) {
      return pageItem.popupPositionGr;
    }
    return pageItem.defaultPopupPositionGr;
  },

  getPopupWidthGr: (pageItem: PageItem): number => {
    if (pageItem.pendingPopupWidthGr != null) {
      return pageItem.pendingPopupWidthGr;
    }
    if (pageItem.popupWidthGr != null) {
      return pageItem.popupWidthGr;
    }
    return pageItem.defaultPopupWidthGr;
  },

  getPopupPositionGrForParent: (parentPage: PageItem, childPage: PageItem): Vector => {
    if (childPage.pendingPopupPositionGr != null) {
      return childPage.pendingPopupPositionGr;
    }
    if (childPage.popupPositionGr != null) {
      return childPage.popupPositionGr;
    }
    return parentPage.defaultPopupPositionGr;
  },

  getPopupWidthGrForParent: (parentPage: PageItem, childPage: PageItem): number => {
    if (childPage.pendingPopupWidthGr != null) {
      return childPage.pendingPopupWidthGr;
    }
    if (childPage.popupWidthGr != null) {
      return childPage.popupWidthGr;
    }
    return parentPage.defaultPopupWidthGr;
  },

  childPopupPositioningHasChanged: (parentPage: PageItem | null, childPage?: PageItem | null): boolean => {
    if (parentPage == null) { return false; }
    if (childPage == null) { return false; }
    if (childPage.pendingPopupPositionGr != null) {
      const anchorPos = childPage.popupPositionGr ?? parentPage.defaultPopupPositionGr;
      if (childPage.pendingPopupPositionGr!.x != anchorPos.x ||
        childPage.pendingPopupPositionGr!.y != anchorPos.y) {
        return true;
      }
    }
    if (childPage.pendingPopupWidthGr != null) {
      const anchorWidth = childPage.popupWidthGr ?? parentPage.defaultPopupWidthGr;
      if (childPage.pendingPopupWidthGr != anchorWidth) {
        return true;
      }
    }
    return false;
  },

  defaultPopupPositioningHasChanged: (parentPage: PageItem | null, childPage?: PageItem | null): boolean => {
    if (parentPage == null) { return false; }
    if (childPage == null) { return false; }
    const currentPos = childPage.pendingPopupPositionGr ?? childPage.popupPositionGr ?? parentPage.defaultPopupPositionGr;
    const currentWidth = childPage.pendingPopupWidthGr ?? childPage.popupWidthGr ?? parentPage.defaultPopupWidthGr;
    if (currentPos.x != parentPage.defaultPopupPositionGr.x ||
      currentPos.y != parentPage.defaultPopupPositionGr.y) {
      return true;
    }
    if (currentWidth != parentPage.defaultPopupWidthGr) {
      return true;
    }
    return false;
  },

  getCellPopupPositionNormForParent: (parentPage: PageItem, childPage: PageItem): Vector => {
    if (childPage.pendingCellPopupPositionNorm != null) {
      return childPage.pendingCellPopupPositionNorm;
    }
    if (childPage.cellPopupPositionNorm != null) {
      return childPage.cellPopupPositionNorm;
    }
    return parentPage.defaultCellPopupPositionNorm;
  },

  getCellPopupWidthNormForParent: (parentPage: PageItem, childPage: PageItem): number => {
    if (childPage.pendingCellPopupWidthNorm != null) {
      return childPage.pendingCellPopupWidthNorm;
    }
    if (childPage.cellPopupWidthNorm != null) {
      return childPage.cellPopupWidthNorm;
    }
    return parentPage.defaultCellPopupWidthNorm;
  },

  childCellPopupPositioningHasChanged: (parentPage: PageItem | null, childPage?: PageItem | null): boolean => {
    if (parentPage == null) { return false; }
    if (childPage == null) { return false; }
    if (childPage.pendingCellPopupPositionNorm != null) {
      const anchorPos = childPage.cellPopupPositionNorm ?? parentPage.defaultCellPopupPositionNorm;
      if (childPage.pendingCellPopupPositionNorm!.x != anchorPos.x ||
        childPage.pendingCellPopupPositionNorm!.y != anchorPos.y) {
        return true;
      }
    }
    if (childPage.pendingCellPopupWidthNorm != null) {
      const anchorWidth = childPage.cellPopupWidthNorm ?? parentPage.defaultCellPopupWidthNorm;
      if (childPage.pendingCellPopupWidthNorm != anchorWidth) {
        return true;
      }
    }
    return false;
  },

  defaultCellPopupPositioningHasChanged: (parentPage: PageItem | null, childPage?: PageItem | null): boolean => {
    if (parentPage == null) { return false; }
    if (childPage == null) { return false; }
    const currentPos = childPage.pendingCellPopupPositionNorm ?? childPage.cellPopupPositionNorm ?? parentPage.defaultCellPopupPositionNorm;
    const currentWidth = childPage.pendingCellPopupWidthNorm ?? childPage.cellPopupWidthNorm ?? parentPage.defaultCellPopupWidthNorm;
    if (currentPos.x != parentPage.defaultCellPopupPositionNorm.x ||
      currentPos.y != parentPage.defaultCellPopupPositionNorm.y) {
      return true;
    }
    if (currentWidth != parentPage.defaultCellPopupWidthNorm) {
      return true;
    }
    return false;
  },

  getFingerprint: (pageItem: PageItem): string => {
    return pageItem.backgroundColorIndex + "~~~!@#~~~" + pageItem.title + "~~!@#~~~" + pageItem.arrangeAlgorithm + "~~!@#~~~" + pageItem.flags + "~~!@#~~~" + pageItem.permissionFlags + bindingFingerprint(pageItem);
  },

  resolveListPageSelectedItem: (
    store: StoreContextModel,
    page: PageItem,
    selectedVeid: Veid,
    excludedChildIdMaybe: Uid | null = null,
    excludedChildOriginalOrderingMaybe: Uint8Array | null = null,
    visibleRowsMaybe: Array<ListPageVisibleRow> | null = null,
  ): Veid => {
    if (page.arrangeAlgorithm != ArrangeAlgorithm.List || selectedVeid.itemId == "") {
      return selectedVeid;
    }

    const rows = visibleRowsMaybe ?? getDirectListPageVisibleRows(store, page);
    let selectedIdx = -1;
    for (let idx = 0; idx < rows.length; ++idx) {
      if (VeFns.compareVeids(rows[idx].veid, selectedVeid) == 0) {
        selectedIdx = idx;
        break;
      }
    }

    if (selectedIdx == -1) {
      const ancestorVeid = findNearestVisibleListPageAncestorVeid(selectedVeid, visibleRowsMaybe);
      if (!isEmptyVeid(ancestorVeid)) {
        return ancestorVeid;
      }
      return findFirstSelectableListPageChildVeid(page, excludedChildIdMaybe, rows);
    }

    const selectedRow = rows[selectedIdx];
    if (!listPageRowIsExcluded(selectedRow, excludedChildIdMaybe)) {
      if (isRenderableListPageSelectedVeid(selectedRow.veid)) {
        return selectedRow.veid;
      }
      return findFirstSelectableListPageChildVeid(page, excludedChildIdMaybe, rows);
    }

    if (excludedChildOriginalOrderingMaybe != null) {
      const orderedVeid = findSelectableListPageChildVeidFromOrdering(
        page,
        excludedChildOriginalOrderingMaybe,
        excludedChildIdMaybe,
        rows,
        selectedRow.parentContainerId,
      );
      if (!isEmptyVeid(orderedVeid)) {
        return orderedVeid;
      }
    }

    const prevVeid = findSelectableListPageChildVeidFromIndex(page, selectedIdx - 1, -1, excludedChildIdMaybe, rows);
    if (!isEmptyVeid(prevVeid)) {
      return prevVeid;
    }

    return findSelectableListPageChildVeidFromIndex(page, selectedIdx + 1, 1, excludedChildIdMaybe, rows);
  },

  getListPageVisibleRows: getListPageVisibleRowsImpl,

  /**
   * The rows of band of a list page that list page insertion indexes count. Row bounds are relative to the band.
   */
  listPageInsertionRowVes: (listPageVe: VisualElement, band: ListPageRowBand = "middle"): Array<VisualElement> =>
    VesCache.render.getLineChildren(VeFns.veToPath(listPageVe))()
      .map(ve => ve.get())
      .filter(ve => (ve.listPageRowBand ?? "middle") == band),

  /**
   * Resolve a list page insertion index (a position among the line item rows of band, which include the rows of
   * expanded containers) to the container and child index to insert at. As for tables, the position directly below an
   * expanded container is the first position in it, and the position below the last row is after that row in its
   * container. insertIndex indexes the container's computed_children with ignoreIds removed, except at the page
   * itself in a pinned band, where it indexes the page's children pinned to that band: they are in the order the user
   * put them, whatever the page is sorted by.
   */
  listPageInsertionTarget: (
    listPageVe: VisualElement,
    moveOverIndex: number,
    ignoreIds: ReadonlyArray<Uid>,
    band: ListPageRowBand = "middle",
  ): { parentContainer: ContainerItem, insertIndex: number } => {
    const page = asPageItem(listPageVe.displayItem);
    const rowVes = PageFns.listPageInsertionRowVes(listPageVe, band);
    const pageSiblingIds = () => band == "middle"
      ? page.computed_children.filter(id => !ignoreIds.includes(id))
      : PageFns.listPagePinnedChildIds(page, band, ignoreIds);
    const targetAtRow = (rowVe: VisualElement, offset: number) => {
      const treeItem = VeFns.treeItem(rowVe);
      const parentContainer = asContainerItem(itemState.get(treeItem.parentId)!);
      const siblingIds = parentContainer.id == page.id
        ? pageSiblingIds()
        : parentContainer.computed_children.filter(id => !ignoreIds.includes(id));
      return { parentContainer, insertIndex: siblingIds.indexOf(treeItem.id) + offset };
    };
    // Whether a position among a container's children has no meaning, because they are sorted. Not orderChildrenBy
    // alone: an expanded spatial page (new pages default to value[ASC]) shows its children in ordering order.
    const isSorted = (container: ContainerItem) =>
      !itemState.childrenAreInOrderingOrder(container.id) && (container.id != page.id || band == "middle");
    if (moveOverIndex < rowVes.length) {
      const target = targetAtRow(rowVes[Math.max(0, moveOverIndex)], 0);
      // The position directly below the last row of an expanded container is also the position after that row in its
      // container. Where the row below is in a sorted container, a position there has no meaning, so prefer the
      // expanded container.
      const prevRowVe = moveOverIndex > 0 ? rowVes[moveOverIndex - 1] : null;
      if (prevRowVe != null && isSorted(target.parentContainer) &&
        VeFns.treeItem(prevRowVe).parentId != target.parentContainer.id &&
        prevRowVe.displayItem.id != target.parentContainer.id) {
        return targetAtRow(prevRowVe, 1);
      }
      return target;
    }
    const lastRowVe = rowVes[rowVes.length - 1];
    if (lastRowVe != null && VeFns.treeItem(lastRowVe).parentId != page.id) {
      return targetAtRow(lastRowVe, 1);
    }
    return { parentContainer: page, insertIndex: pageSiblingIds().length };
  },

  /** The children of page pinned to band, in the order the user put them, without ignoreIds. */
  listPagePinnedChildIds: (page: PageItem, band: "top" | "bottom", ignoreIds: ReadonlyArray<Uid> = []): Array<Uid> =>
    page.computed_children
      .filter(id => !ignoreIds.includes(id) && itemState.get(id)?.pinnedTo == band)
      .sort((a, b) => compareOrderings(itemState.get(a)!.ordering, itemState.get(b)!.ordering)),

  /**
   * Whether children can be pinned to the top or bottom of list page page by dropping them there. Not in the Queries
   * page, whose pins the server manages, the dock or the trash.
   */
  listPageAcceptsPins: (store: StoreContextModel, page: Item): boolean => {
    if (!isPage(page) || asPageItem(page).arrangeAlgorithm != ArrangeAlgorithm.List) { return false; }
    if (page.clientOnly === true || !itemCanEditChildren(page)) { return false; }
    const user = store.user.getUserMaybe();
    return user != null && page.id != user.queriesPageId && page.id != user.trashPageId && page.id != user.dockPageId;
  },

  /**
   * The band of list page pageVe an item moved to desktopPosPx would be dropped in. While an item is moved, an empty
   * band is a strip to drop it on (see page_list.ts), so is included.
   */
  listPageMoveOverBand: (store: StoreContextModel, pageVe: VisualElement, desktopPosPx: Vector): ListPageRowBand => {
    if (!pageVe.viewportBoundsPx || !PageFns.listPageAcceptsPins(store, pageVe.displayItem)) { return "middle"; }
    const yPx = desktopPosPx.y - VeFns.veViewportBoundsRelativeToDesktopPx(store, pageVe).y;
    if (yPx < pageVe.listPagePinnedTopHeightPx) { return "top"; }
    if (yPx >= pageVe.viewportBoundsPx.h - pageVe.listPagePinnedBottomHeightPx) { return "bottom"; }
    return "middle";
  },

  moveListPageSelectionOffChild: (
    store: StoreContextModel,
    page: PageItem,
    pageVeids: Veid[],
    childVeid: Veid,
    childId: Uid,
    childOriginalOrderingMaybe: Uint8Array | null = null,
    includeFirstPageVeid: boolean = false,
    selectChildWhenOnlyChild: boolean = false,
  ): void => {
    if (page.arrangeAlgorithm != ArrangeAlgorithm.List) { return; }
    const targetPageVeids: Veid[] = [];
    for (const pageVeid of pageVeids) {
      const selectedVeid = store.perItem.getSelectedListPageItem(pageVeid);
      if (selectChildWhenOnlyChild && isEmptyVeid(selectedVeid) && page.computed_children.length == 1 && page.computed_children[0] == childId) {
        store.perItem.setSelectedListPageItem(pageVeid, childVeid);
      } else if (VeFns.compareVeids(selectedVeid, childVeid) == 0) {
        addUniqueVeid(targetPageVeids, pageVeid);
      }
    }
    if (includeFirstPageVeid && pageVeids.length > 0) {
      addUniqueVeid(targetPageVeids, pageVeids[0]);
    }
    if (targetPageVeids.length == 0) { return; }

    const nextSelectedVeid = PageFns.resolveListPageSelectedItem(store, page, childVeid, childId, childOriginalOrderingMaybe);
    for (const pageVeid of targetPageVeids) {
      store.perItem.setSelectedListPageItem(pageVeid, nextSelectedVeid);
    }
  },

  /**
   * Scroll list page pageVe to show its row rowVe after a jump to it: not at all if the row and the rows either side of
   * it (where there are any) are fully visible, otherwise so the row is in the middle. The row's band (the list, or a
   * pinned band, which scrolls when it is full) is scrolled. This reads the arranged rows, so must be called after
   * arranging.
   */
  revealListPageRow: (store: StoreContextModel, pageVe: VisualElement, rowVe: VisualElement): void => {
    scrollListPageRowBand(store, pageVe, rowVe, (scrollPx, viewportHeightPx, contextTopPx, contextBottomPx) => {
      if (contextTopPx >= scrollPx && contextBottomPx <= scrollPx + viewportHeightPx) { return scrollPx; }
      return rowVe.boundsPx.y - (viewportHeightPx - rowVe.boundsPx.h) / 2;
    });
  },

  /**
   * Scroll list page pageVe as little as shows its row rowVe and the rows either side of it (where there are any), as
   * the selection moves a row at a time. Centering it, as after a jump, would move the list half a page each time the
   * selection reached its edge. This reads the arranged rows, so must be called after arranging.
   */
  scrollListPageRowIntoView: (store: StoreContextModel, pageVe: VisualElement, rowVe: VisualElement): void => {
    scrollListPageRowBand(store, pageVe, rowVe, (scrollPx, viewportHeightPx, contextTopPx, contextBottomPx) => {
      if (contextTopPx < scrollPx) { return contextTopPx; }
      if (contextBottomPx > scrollPx + viewportHeightPx) { return contextBottomPx - viewportHeightPx; }
      return scrollPx;
    });
  },

  /**
   * Scroll page pageVe vertically to show its child childVe, as after a jump to it: not at all if it is fully visible,
   * otherwise so it is in the middle. This reads the arranged children, so must be called after arranging.
   */
  revealChild: (store: StoreContextModel, pageVe: VisualElement, childVe: VisualElement): void => {
    if (!pageVe.viewportBoundsPx || !pageVe.childAreaBoundsPx) { return; }
    const viewportHeightPx = pageVe.viewportBoundsPx.h;
    const maxScrollPx = pageVe.childAreaBoundsPx.h - viewportHeightPx;
    if (maxScrollPx <= 0) { return; }
    const scrollVeid = pageScrollVeid(store, pageVe);
    const scrollPx = store.perItem.getPageScrollYProp(scrollVeid) * maxScrollPx;
    const { y, h } = childVe.boundsPx;
    if (y >= scrollPx && y + h <= scrollPx + viewportHeightPx) { return; }
    const nextPx = Math.max(0, Math.min(maxScrollPx, y - (viewportHeightPx - h) / 2));
    store.perItem.setPageScrollYProp(scrollVeid, nextPx / maxScrollPx);
  },

  /**
   * Scroll page pageVe (in either direction it scrolls) as little as shows its child childVe, or its top left if it does
   * not fit, as keyboard navigation moves to it. Centering it, as revealChild does, would move the page half a screen
   * each time navigation reached its edge. This reads the arranged children, so must be called after arranging.
   */
  scrollChildIntoView: (store: StoreContextModel, pageVe: VisualElement, childVe: VisualElement): void => {
    if (!pageVe.viewportBoundsPx || !pageVe.childAreaBoundsPx) { return; }
    const nextScrollProp = (scrollProp: number, viewportPx: number, contentPx: number, startPx: number, sizePx: number): number | null => {
      const maxScrollPx = contentPx - viewportPx;
      if (maxScrollPx <= 0) { return null; }
      const scrollPx = scrollProp * maxScrollPx;
      let nextPx = scrollPx;
      if (startPx + sizePx > nextPx + viewportPx) { nextPx = startPx + sizePx - viewportPx; }
      if (startPx < nextPx) { nextPx = startPx; }
      nextPx = Math.max(0, Math.min(maxScrollPx, nextPx));
      return nextPx == scrollPx ? null : nextPx / maxScrollPx;
    };
    const scrollVeid = pageScrollVeid(store, pageVe);
    const { x, y, w, h } = childVe.boundsPx;
    const nextX = nextScrollProp(store.perItem.getPageScrollXProp(scrollVeid), pageVe.viewportBoundsPx.w, pageVe.childAreaBoundsPx.w, x, w);
    if (nextX != null) { store.perItem.setPageScrollXProp(scrollVeid, nextX); }
    const nextY = nextScrollProp(store.perItem.getPageScrollYProp(scrollVeid), pageVe.viewportBoundsPx.h, pageVe.childAreaBoundsPx.h, y, h);
    if (nextY != null) { store.perItem.setPageScrollYProp(scrollVeid, nextY); }
  },

  setDefaultListPageSelectedItemMaybe: (store: StoreContextModel, itemVeid: Veid): void => {
    if (!isEmptyVeid(store.perItem.getSelectedListPageItem(itemVeid))) { return; }
    const item = itemState.get(itemVeid.itemId)!;
    if (isPage(item)) {
      const page = asPageItem(item);
      if (page.arrangeAlgorithm == ArrangeAlgorithm.List) {
        const veid = findFirstSelectableListPageChildVeid(page, null, getDirectListPageVisibleRows(store, page));
        if (!isEmptyVeid(veid)) {
          store.perItem.setSelectedListPageItem(itemVeid, veid);
        }
      }
    }
  }
};


export function isPage(item: ItemTypeMixin | null): boolean {
  if (item == null) { return false; }
  return item.itemType == ItemType.Page;
}

export function asPageItem(item: ItemTypeMixin): PageItem {
  if (item.itemType == ItemType.Page) { return item as PageItem; }
  const item_any: any = item;
  const id = item_any["id"] ? item_any["id"] : "[unknown]";
  panic(`item (id: ${id}) is a '${item.itemType}', not a page.`);
}

const umbrellaPage = () => {
  const result = PageFns.create(EMPTY_UID, EMPTY_UID, RelationshipToParent.NoParent, "", newOrdering());
  result.id = UMBRELLA_PAGE_UID;
  return result;
}

const soloItemHolderPage = () => {
  const result = PageFns.create(EMPTY_UID, EMPTY_UID, RelationshipToParent.NoParent, "", newOrdering());
  result.arrangeAlgorithm = ArrangeAlgorithm.SingleCell;
  result.gridNumberOfColumns = 1;
  result.id = SOLO_ITEM_HOLDER_PAGE_UID;

  result.computed_children = [];
  result.computed_attachments = [];
  result.childrenLoaded = true;
  result.pendingPopupPositionGr = null;
  result.pendingPopupWidthGr = null;
  result.pendingCellPopupPositionNorm = null;
  result.pendingCellPopupWidthNorm = null;

  return result;
}

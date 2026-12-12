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

import { GRID_SIZE } from "../constants";
import { Item, ItemType } from "../items/base/item";
import type { EmptyCell } from "../items/base/table-row";
import { itemCanEditChildren } from "../items/base/capabilities-item";
import { itemCanAcceptManualChildren } from "../items/base/flags-item";
import { PositionalItem } from "../items/base/positional-item";
import { ContainerItem } from "../items/base/container-item";
import { asXSizableItem, isXSizableItem } from "../items/base/x-sizeable-item";
import { LinkFns, asLinkItem, isLink } from "../items/link-item";
import { NoteFns } from "../items/note-item";
import { PageFns, asPageItem, isPage, ArrangeAlgorithm, applyAutoPageAspectToNewPage } from "../items/page-item";
import { PasswordFns } from "../items/password-item";
import { DividerFns } from "../items/divider-item";
import { WorkFns } from "../items/work-item";
import { calculateCalendarDateTime } from "../util/calendar-layout";
import { PlaceholderFns, isPlaceholder } from "../items/placeholder-item";
import { RatingFns } from "../items/rating-item";
import { TableFns, isTable } from "../items/table-item";
import { TextFns, isClipboardTextCreateItem } from "../items/text-item";
import { arrangeNow } from "../layout/arrange";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { VesCache } from "../layout/ves-cache";
import { ListPageRowBand, VeFns, VisualElement, VisualElementFlags, isTableView, isVeTranslucentPage } from "../layout/visual-element";
import { stackedInsertionIndexFromDesktopPx } from "../layout/stacked-insertion";
import { gridInsertionIndexFromDesktopPx } from "../layout/grid-insertion";
import { justifiedInsertionFromDesktopPx } from "../layout/justified-insertion";
import { catalogInsertionIndexFromDesktopPx } from "../layout/catalog-display";
import { server, serverOrRemote } from "../server";
import { itemState } from "../store/ItemState";
import { asAttachmentsItem, isAttachmentsItem } from "../items/base/attachments-item";
import { StoreContextModel } from "../store/StoreProvider";
import { setCaretPosition } from "../util/caret";
import { BoundingBox, isInside, Vector } from "../util/geometry";
import { panic } from "../util/lang";
import { newOrderingAtBeginning, newOrderingAtEnd, newOrderingBetween } from "../util/ordering";
import { restoreContentEditablePlaceholderIfEmpty } from "../util/string";
import { SOLO_ITEM_HOLDER_PAGE_UID, Uid } from "../util/uid";
import { HitInfo, HitInfoFns } from "./hit";
import { prepareNewTextItemForClipboardCreate } from "./text_clipboard_create";
import { openWorkItemEditor } from "../components/toolbar/workItemPopupSize";


function createNewItem(
  store: StoreContextModel,
  type: string,
  parentId: Uid,
  ordering: Uint8Array,
  relationship: string,
): PositionalItem {
  let newItem = null;
  if (type == "rating") {
    newItem = RatingFns.create(store.user.getUser().userId, parentId, relationship, 3, ordering)
  } else if (type == "table") {
    newItem = TableFns.create(store.user.getUser().userId, parentId, relationship, "", ordering);
  } else if (type == "note") {
    newItem = NoteFns.create(store.user.getUser().userId, parentId, relationship, "", ordering);
  } else if (type == "page") {
    newItem = PageFns.create(store.user.getUser().userId, parentId, relationship, "", ordering);
    applyAutoPageAspectToNewPage(store, newItem);
  } else if (type == "link")  {
    newItem = LinkFns.create(store.user.getUser().userId, parentId, relationship, "", ordering);
  } else if (type == "password")  {
    newItem = PasswordFns.create(store.user.getUser().userId, parentId, relationship, "", ordering);
  } else if (type == "divider")  {
    newItem = DividerFns.create(store.user.getUser().userId, parentId, relationship, ordering);
  } else if (type == "work")  {
    newItem = WorkFns.create(store.user.getUser().userId, parentId, relationship, ordering);
  } else if (type == "text")  {
    newItem = TextFns.create(store.user.getUser().userId, parentId, relationship, "", ordering);
    prepareNewTextItemForClipboardCreate(newItem);
  } else {
    panic("AddItem.createNewItem: unexpected item type.");
  }
  return newItem;
}

/** Whether a new item of type is edited (its title) once created. */
function createsWithTitleEdit(type: string): boolean {
  return type == ItemType.Page ||
    type == ItemType.Note ||
    type == ItemType.Password ||
    type == ItemType.Table ||
    type == ItemType.Text;
}

/**
 * A new item for position insertIndex among the children of parent. Where they are sorted the position means nothing,
 * so an item that is edited once created is held there until the edit ends (see itemState.holdSortPosition), rather
 * than going where its empty title sorts it. Not added yet.
 */
function createNewItemAtChildrenPosition(
  store: StoreContextModel,
  type: string,
  parent: ContainerItem,
  insertIndex: number,
): PositionalItem {
  const newItem = createNewItem(
    store,
    type,
    parent.id,
    itemState.newOrderingAtChildrenPosition(parent.id, insertIndex, null),
    RelationshipToParent.Child);
  if (!itemState.childrenAreInOrderingOrder(parent.id) && createsWithTitleEdit(type)) {
    itemState.holdSortPosition(newItem.id, parent.computed_children[insertIndex - 1] ?? null);
  }
  return newItem;
}

function addNewItemForCreation(store: StoreContextModel, newItem: PositionalItem): void {
  itemState.add(newItem);
  if (!isClipboardTextCreateItem(newItem)) {
    server.addItem(newItem, null);
  }
}

function itemAllowsNewChild(item: Item | null): boolean {
  return item != null && item.clientOnly !== true && itemCanEditChildren(item) && itemCanAcceptManualChildren(item);
}

export function parentChainAllowsNewChild(parentId: Uid): boolean {
  let current = itemState.get(parentId);
  while (current != null) {
    if (isPage(current)) {
      return itemAllowsNewChild(current);
    }
    current = current.parentId != null ? itemState.get(current.parentId) : null;
  }
  return false;
}

export function canCreateItemsOnCurrentPage(store: StoreContextModel): boolean {
  const currentPageVeid = store.history.currentPageVeid();
  if (currentPageVeid == null) { return false; }
  if (currentPageVeid.itemId == SOLO_ITEM_HOLDER_PAGE_UID) { return false; }
  return itemAllowsNewChild(itemState.get(currentPageVeid.itemId));
}

function findContainingPageVe(candidate: VisualElement | null): VisualElement | null {
  let current = candidate;
  while (current) {
    if (isPage(current.displayItem)) {
      return current;
    }
    if (!current.parentPath) {
      return null;
    }
    current = VesCache.current.readNode(current.parentPath) ?? null;
  }
  return null;
}

/**
 * Translucent pages are previews that can only be opened, so items are not created in them. Nested calendars are
 * exempt: they map the position to a day, and the new item is editable there.
 */
function isCreateBlockingTranslucentPage(ve: VisualElement): boolean {
  if (!isVeTranslucentPage(ve)) { return false; }
  const arrangeAlgorithm = ve.linkItemMaybe?.overrideArrangeAlgorithm ?? asPageItem(ve.displayItem).arrangeAlgorithm;
  return arrangeAlgorithm != ArrangeAlgorithm.Calendar;
}

function outermostCreateBlockingTranslucentPageMaybe(ve: VisualElement): VisualElement | null {
  let result: VisualElement | null = null;
  let current: VisualElement | null = ve;
  while (current) {
    if (isCreateBlockingTranslucentPage(current)) { result = current; }
    current = current.parentPath ? VesCache.current.readNode(current.parentPath) ?? null : null;
  }
  return result;
}

function resolvePageCreateContext(store: StoreContextModel, hitInfo: HitInfo): VisualElement | null {
  const currentPagePath = store.history.currentPagePath();
  return findContainingPageVe(hitInfo.overPositionableVe) ??
    findContainingPageVe(HitInfoFns.getHitVe(hitInfo)) ??
    (currentPagePath ? VesCache.current.readNode(currentPagePath) ?? null : null);
}

// pageVe.viewportBoundsPx is relative to the parent, not the desktop, and excludes scroll, so using it directly only
// works for an unscrolled top-level page. desktopPxToPageGr resolves the page's desktop position and scroll.
function calculatePagePositionGr(store: StoreContextModel, pageVe: VisualElement, desktopPosPx: Vector): Vector {
  if (!pageVe.childAreaBoundsPx || pageVe.childAreaBoundsPx.w <= 0 || pageVe.childAreaBoundsPx.h <= 0) {
    return { x: 0.0, y: 0.0 };
  }
  const posGr = VeFns.desktopPxToPageGr(store, pageVe, desktopPosPx);
  if (posGr == null) {
    return { x: 0.0, y: 0.0 };
  }
  return {
    x: Math.round(posGr.x / (GRID_SIZE / 2.0)) * (GRID_SIZE / 2.0),
    y: Math.round(posGr.y / (GRID_SIZE / 2.0)) * (GRID_SIZE / 2.0),
  };
}

function focusedListPageCreateTarget(store: StoreContextModel, desktopPosPx: Vector): VisualElement | null {
  const focusPath = store.history.getFocusPathMaybe();
  const focusVe = focusPath ? VesCache.current.readNode(focusPath) : null;
  if (!focusVe || !isPage(focusVe.displayItem) || !(focusVe.flags & VisualElementFlags.ShowChildren) ||
      isCreateBlockingTranslucentPage(focusVe)) {
    return null;
  }

  const page = asPageItem(focusVe.displayItem);
  if (page.arrangeAlgorithm != ArrangeAlgorithm.List) {
    return null;
  }

  const listBoundsPx = listBoundsRelativeToDesktopPx(store, focusVe);
  return listBoundsPx != null && isInside(desktopPosPx, listBoundsPx) ? focusVe : null;
}

/**
 * The bounds of the list (not the selected item beside it) of list page pageVe, relative to the desktop. These include
 * the pinned bands, which are outside listViewportBoundsPx.
 */
function listBoundsRelativeToDesktopPx(store: StoreContextModel, pageVe: VisualElement): BoundingBox | null {
  if (!pageVe.viewportBoundsPx || !pageVe.listViewportBoundsPx) { return null; }
  const viewportBoundsPx = VeFns.veViewportBoundsRelativeToDesktopPx(store, pageVe);
  return {
    x: viewportBoundsPx.x + pageVe.listViewportBoundsPx.x - pageVe.viewportBoundsPx.x,
    y: viewportBoundsPx.y + pageVe.listViewportBoundsPx.y - pageVe.viewportBoundsPx.y - pageVe.listPagePinnedTopHeightPx,
    w: pageVe.listViewportBoundsPx.w,
    h: pageVe.listViewportBoundsPx.h + pageVe.listPagePinnedTopHeightPx + pageVe.listPagePinnedBottomHeightPx,
  };
}

/**
 * Where in list page pageVe an item created at desktopPosPx goes: as for a drop there, between the rows nearest it,
 * and in a pinned band if it is over one. Null if desktopPosPx is not over the list.
 */
function listPageCreateTarget(
  store: StoreContextModel,
  pageVe: VisualElement,
  desktopPosPx: Vector,
): { parentContainer: ContainerItem, insertIndex: number, band: ListPageRowBand } | null {
  const listBoundsPx = listBoundsRelativeToDesktopPx(store, pageVe);
  if (listBoundsPx == null || !isInside(desktopPosPx, listBoundsPx)) { return null; }
  const band = PageFns.listPageMoveOverBand(store, pageVe, desktopPosPx);
  const moveOverIndex = stackedInsertionIndexFromDesktopPx(store, PageFns.listPageInsertionRowVes(pageVe, band), desktopPosPx);
  return { ...PageFns.listPageInsertionTarget(pageVe, moveOverIndex, [], band), band };
}

/**
 * Where among the children of grid, justified, catalog or document page pageVe an item created at desktopPosPx goes: as
 * for a drop there, at the cell under it (grid), before the item right of it (justified), at the row boundary nearest it
 * (catalog), or before the first item whose vertical midpoint is below it (document). Null for other arrangements.
 */
function cellPageCreateIndexMaybe(
  store: StoreContextModel,
  pageVe: VisualElement,
  arrangeAlgorithm: string,
  desktopPosPx: Vector,
): number | null {
  if (!pageVe.viewportBoundsPx || !pageVe.childAreaBoundsPx) { return null; }
  // The drop position helpers index the displayed children. These are in the order of computed_children, but not
  // necessarily all of them.
  const displayedIds = VesCache.render.getNonMovingChildren(VeFns.veToPath(pageVe))()
    .map(childVe => VeFns.treeItem(childVe.get()).id);
  let displayedIndex;
  if (arrangeAlgorithm == ArrangeAlgorithm.Grid && pageVe.cellSizePx) {
    displayedIndex = gridInsertionIndexFromDesktopPx(store, pageVe, displayedIds.length, desktopPosPx);
  } else if (arrangeAlgorithm == ArrangeAlgorithm.Justified) {
    displayedIndex = justifiedInsertionFromDesktopPx(store, pageVe, desktopPosPx).index;
  } else if (arrangeAlgorithm == ArrangeAlgorithm.Catalog) {
    displayedIndex = catalogInsertionIndexFromDesktopPx(store, pageVe, displayedIds.length, desktopPosPx);
  } else if (arrangeAlgorithm == ArrangeAlgorithm.Document) {
    const displayedVes = VesCache.render.getNonMovingChildren(VeFns.veToPath(pageVe))().map(childVe => childVe.get());
    displayedIndex = stackedInsertionIndexFromDesktopPx(store, displayedVes, desktopPosPx);
  } else {
    return null;
  }
  const children = asPageItem(pageVe.displayItem).computed_children;
  const insertIndex = displayedIndex < displayedIds.length ? children.indexOf(displayedIds[displayedIndex]) : -1;
  return insertIndex >= 0 ? insertIndex : children.length;
}

function findPlaceholderDescendantAtDesktopPos(
  store: StoreContextModel,
  visualElement: VisualElement,
  desktopPosPx: Vector,
  visitedPaths: Set<string>,
): VisualElement | null {
  const vePath = VeFns.veToPath(visualElement);
  if (visitedPaths.has(vePath)) {
    return null;
  }
  visitedPaths.add(vePath);

  if (isPlaceholder(visualElement.displayItem) &&
      isInside(desktopPosPx, VeFns.veBoundsRelativeToDesktopPx(store, visualElement))) {
    return visualElement;
  }

  const attachments = VesCache.current.readAttachments(vePath);
  for (let i = attachments.length - 1; i >= 0; --i) {
    const placeholder = findPlaceholderDescendantAtDesktopPos(store, attachments[i], desktopPosPx, visitedPaths);
    if (placeholder != null) {
      return placeholder;
    }
  }

  const children = VesCache.current.readStructuralChildren(vePath);
  for (let i = children.length - 1; i >= 0; --i) {
    const placeholder = findPlaceholderDescendantAtDesktopPos(store, children[i], desktopPosPx, visitedPaths);
    if (placeholder != null) {
      return placeholder;
    }
  }

  return null;
}

function findPlaceholderAtDesktopPos(store: StoreContextModel, hitInfo: HitInfo, desktopPosPx: Vector): VisualElement | null {
  const overVe = hitInfo.overVes?.get() ?? null;
  const rootVe = hitInfo.rootVes.get();
  const candidates: Array<VisualElement | null> = [
    overVe,
    hitInfo.subSubRootVe,
    hitInfo.subRootVe,
    hitInfo.overPositionableVe,
  ];
  if (overVe == null || overVe == rootVe || isTable(overVe.displayItem)) {
    candidates.push(rootVe);
  }
  const visitedPaths = new Set<string>();
  for (const candidate of candidates) {
    if (candidate == null) { continue; }
    const placeholder = findPlaceholderDescendantAtDesktopPos(store, candidate, desktopPosPx, visitedPaths);
    if (placeholder != null) {
      return placeholder;
    }
  }
  return null;
}

function positionNewItemInPage(
  store: StoreContextModel,
  newItem: PositionalItem,
  pageVe: VisualElement,
  desktopPosPx: Vector,
  positionGrMaybe: Vector | null = null,
): void {
  const pageItem = asPageItem(pageVe.displayItem);
  const isCalendarView = pageItem.arrangeAlgorithm === ArrangeAlgorithm.Calendar;

  if (isCalendarView) {
    newItem.spatialPositionGr = { x: 0.0, y: 0.0 };
    newItem.dateTime = calculateCalendarDateTime(desktopPosPx, pageVe, store);
    return;
  }

  const positionGr = positionGrMaybe ?? calculatePagePositionGr(store, pageVe, desktopPosPx);
  newItem.spatialPositionGr = positionGr;

  if (isXSizableItem(newItem)) {
    let maxWidthBl = Math.floor((pageItem.innerSpatialWidthGr - newItem.spatialPositionGr.x - GRID_SIZE / 2.0) / GRID_SIZE);
    if (maxWidthBl < 2) { maxWidthBl = 2; }
    if (maxWidthBl * GRID_SIZE < asXSizableItem(newItem).spatialWidthGr) {
      asXSizableItem(newItem).spatialWidthGr = maxWidthBl * GRID_SIZE;
    }
  }
}

function createItemInPage(
  store: StoreContextModel,
  type: string,
  pageVe: VisualElement,
  desktopPosPx: Vector,
  arrangeReason: string,
  positionGrMaybe: Vector | null = null,
): { newItem: PositionalItem, newItemPath: string } | null {
  if (!itemAllowsNewChild(pageVe.displayItem)) {
    store.overlay.contextMenuInfo.set(null);
    return null;
  }

  const pageArrangeAlgorithm = pageVe.linkItemMaybe?.overrideArrangeAlgorithm || asPageItem(pageVe.displayItem).arrangeAlgorithm;
  const listTarget = pageArrangeAlgorithm == ArrangeAlgorithm.List
    ? listPageCreateTarget(store, pageVe, desktopPosPx)
    : null;
  const cellInsertIndex = cellPageCreateIndexMaybe(store, pageVe, pageArrangeAlgorithm, desktopPosPx);

  let newItem: PositionalItem;
  if (cellInsertIndex != null) {
    newItem = createNewItemAtChildrenPosition(store, type, asPageItem(pageVe.displayItem), cellInsertIndex);
    positionNewItemInPage(store, newItem, pageVe, desktopPosPx, positionGrMaybe);
  } else if (listTarget == null) {
    newItem = createNewItem(
      store,
      type,
      pageVe.displayItem.id,
      itemState.newOrderingAtEndOfChildren(pageVe.displayItem.id),
      RelationshipToParent.Child);
    positionNewItemInPage(store, newItem, pageVe, desktopPosPx, positionGrMaybe);
  } else if (listTarget.parentContainer.id != pageVe.displayItem.id) {
    // In a container expanded in the list.
    if (!parentChainAllowsNewChild(listTarget.parentContainer.id)) {
      store.overlay.contextMenuInfo.set(null);
      return null;
    }
    newItem = createNewItemAtChildrenPosition(store, type, listTarget.parentContainer, listTarget.insertIndex);
  } else if (listTarget.band != "middle") {
    // As for a drop there, an item created in a pinned band is pinned, in the order the user put them.
    const orderings = PageFns.listPagePinnedChildIds(asPageItem(pageVe.displayItem), listTarget.band)
      .map(id => itemState.get(id)!.ordering);
    const idx = Math.max(0, Math.min(listTarget.insertIndex, orderings.length));
    const ordering = idx == 0
      ? newOrderingAtBeginning(orderings)
      : idx == orderings.length
        ? newOrderingAtEnd(orderings)
        : newOrderingBetween(orderings[idx - 1], orderings[idx]);
    newItem = createNewItem(store, type, pageVe.displayItem.id, ordering, RelationshipToParent.Child);
    newItem.pinnedTo = listTarget.band;
    positionNewItemInPage(store, newItem, pageVe, desktopPosPx, positionGrMaybe);
  } else {
    newItem = createNewItemAtChildrenPosition(store, type, listTarget.parentContainer, listTarget.insertIndex);
    positionNewItemInPage(store, newItem, pageVe, desktopPosPx, positionGrMaybe);
  }

  addNewItemForCreation(store, newItem);

  store.overlay.contextMenuInfo.set(null);
  arrangeNow(store, arrangeReason);

  return {
    newItem,
    newItemPath: VeFns.addVeidToPath({ itemId: newItem.id, linkIdMaybe: null }, VeFns.veToPath(pageVe)),
  };
}

function focusNewItemTitleForEditing(el: HTMLElement): void {
  restoreContentEditablePlaceholderIfEmpty(el);
  el.focus();
  setCaretPosition(el, 0);
}

/** Create a note at the empty destination resolved after committing the previous edit. */
export function createNoteInTableCellAndEdit(store: StoreContextModel, rowVe: VisualElement, destination: EmptyCell): boolean {
  // Until fields can be persisted, never turn a missing named value into an unnamed one.
  if (destination.kind == "field") { return false; }
  if (!isAttachmentsItem(rowVe.displayItem)) { return false; }
  const row = asAttachmentsItem(rowVe.displayItem);
  if (!parentChainAllowsNewChild(row.id)) { return false; }

  let ordering: Uint8Array;
  if (destination.kind == "replace") {
    const existing = itemState.get(destination.id);
    if (existing == null || existing.parentId != row.id || !isPlaceholder(existing)) { return false; }
    ordering = existing.ordering;
    itemState.delete(existing.id);
    server.deleteItem(existing.id);
  } else {
    for (let i = 0; i < destination.gaps; ++i) {
      const placeholderItem = PlaceholderFns.create(row.ownerId, row.id, RelationshipToParent.Attachment, itemState.newOrderingAtEndOfAttachments(row.id));
      itemState.add(placeholderItem);
      server.addItem(placeholderItem, null);
    }
    ordering = itemState.newOrderingAtEndOfAttachments(row.id);
  }

  const newItem = createNewItem(store, ItemType.Note, row.id, ordering, RelationshipToParent.Attachment);
  addNewItemForCreation(store, newItem);
  arrangeNow(store, "create-in-table-cell");
  focusNewItemForEditing(store, ItemType.Note, newItem, VeFns.addVeidToPath({ itemId: newItem.id, linkIdMaybe: null }, VeFns.veToPath(rowVe)));
  return true;
}

/**
 * Scroll so the row of a new item is visible. This is not necessarily the row it was inserted at: in a container
 * ordered by title, its empty title puts it first (or last).
 */
export function scrollTableToIncludeNewItemRow(store: StoreContextModel, tableVe: VisualElement, newItem: Item, insertRow: number): void {
  const rowIdx = TableFns.tableVisibleRows(store, tableVe).findIndex(row => row.item.id == newItem.id);
  const scrollYPos = store.perItem.getTableScrollYPos(VeFns.veidFromVe(tableVe));
  const nextScrollYPos = TableFns.scrollYPosToIncludeRow(store, tableVe, rowIdx >= 0 ? rowIdx : insertRow);
  if (nextScrollYPos != scrollYPos) {
    store.perItem.setTableScrollYPos(VeFns.veidFromVe(tableVe), nextScrollYPos);
  }
}

type RenderedNewItemCandidate = {
  itemPath: string,
  visualElement: VisualElement | null,
  titleElement: HTMLElement | null,
};

function titleElementsForPath(itemPath: string): Array<HTMLElement> {
  const titleId = itemPath + ":title";
  const result: Array<HTMLElement> = [];
  const byId = document.getElementById(titleId);
  if (byId instanceof HTMLElement) {
    result.push(byId);
  }

  const escapedTitleId = titleId.replace(/\\/g, "\\\\").replace(/"/g, "\\\"");
  const matchingElements = document.querySelectorAll(`[id="${escapedTitleId}"]`);
  for (let i = 0; i < matchingElements.length; ++i) {
    const el = matchingElements[i];
    if (!(el instanceof HTMLElement)) { continue; }
    if (result.indexOf(el) >= 0) { continue; }
    result.push(el);
  }

  return result;
}

function titleElementForPath(itemPath: string, requireEditable: boolean): HTMLElement | null {
  const elements = titleElementsForPath(itemPath);
  for (let i = 0; i < elements.length; ++i) {
    if (elements[i].isContentEditable) {
      return elements[i];
    }
  }
  if (requireEditable) {
    return null;
  }
  for (let i = 0; i < elements.length; ++i) {
    if (!elements[i].isContentEditable) {
      return elements[i];
    }
  }
  return null;
}

function candidateScore(candidate: RenderedNewItemCandidate, preferredPath: string): number {
  let score = 0;
  if (candidate.titleElement?.isContentEditable) { score += 1000; }
  if ((candidate.visualElement?.flags ?? 0) & VisualElementFlags.LineItem) { score += 100; }
  if ((candidate.visualElement?.flags ?? 0) & VisualElementFlags.InsideTable) { score += 50; }
  if (candidate.titleElement != null) { score += 10; }
  if (candidate.itemPath == preferredPath) { score += 1; }
  return score;
}

function addRenderedCandidate(
  candidates: Array<RenderedNewItemCandidate>,
  itemPath: string,
  visualElement: VisualElement | null,
): void {
  const existing = candidates.find(candidate => candidate.itemPath == itemPath);
  if (existing != null) {
    if (existing.visualElement == null) {
      existing.visualElement = visualElement;
    }
    return;
  }

  candidates.push({
    itemPath,
    visualElement,
    titleElement: titleElementForPath(itemPath, false),
  });
}

function findRenderedCandidatesForItem(
  newItem: PositionalItem,
  preferredPath: string,
): Array<RenderedNewItemCandidate> {
  const candidates: Array<RenderedNewItemCandidate> = [];
  addRenderedCandidate(candidates, preferredPath, VesCache.current.readNode(preferredPath) ?? null);

  const matchingVes = VesCache.render.find({ itemId: newItem.id, linkIdMaybe: null });
  for (let i = 0; i < matchingVes.length; ++i) {
    const candidateVe = matchingVes[i].get();
    addRenderedCandidate(candidates, VeFns.veToPath(candidateVe), candidateVe);
  }

  return candidates.sort((a, b) => candidateScore(b, preferredPath) - candidateScore(a, preferredPath));
}

function findEditableTitleElement(itemPath: string): HTMLElement | null {
  return titleElementForPath(itemPath, true);
}

function makeTitleElementEditableForNewItem(el: HTMLElement, type: string): void {
  if (!el.isContentEditable) {
    el.contentEditable = "true";
  }
  el.spellcheck = type != ItemType.Password;
}

function focusNewItemForEditing(
  store: StoreContextModel,
  type: string,
  newItem: PositionalItem,
  newItemPath: string,
  attempt: number = 0,
): void {
  const renderedCandidates = findRenderedCandidatesForItem(newItem, newItemPath);
  const renderedPath = renderedCandidates[0]?.itemPath ?? null;
  const editableCandidate = renderedCandidates.find(candidate => candidate.titleElement?.isContentEditable);
  if (editableCandidate != null) {
    store.overlay.setTextEditInfo(store.history, { itemPath: editableCandidate.itemPath, itemType: type });
    focusNewItemTitleForEditing(editableCandidate.titleElement!);
    return;
  }

  if (renderedPath != null) {
    store.overlay.setTextEditInfo(store.history, { itemPath: renderedPath, itemType: type });
    const titleElement = findEditableTitleElement(renderedPath) ?? titleElementForPath(renderedPath, false);
    if (titleElement != null) {
      makeTitleElementEditableForNewItem(titleElement, type);
      focusNewItemTitleForEditing(titleElement);
      return;
    }
  }

  if (attempt < 3) {
    requestAnimationFrame(() => {
      arrangeNow(store, "create-retry-find-new-editor");
      focusNewItemForEditing(store, type, newItem, newItemPath, attempt + 1);
    });
    return;
  }

  if (renderedPath != null) {
    console.warn("could not edit newly created item because no editable title element was rendered", {
      type,
      newItemPath,
      renderedPath,
      renderedPaths: renderedCandidates.map(candidate => ({
        itemPath: candidate.itemPath,
        flags: candidate.visualElement?.flags ?? null,
        hasTitleElement: candidate.titleElement != null,
        titleElementIsEditable: candidate.titleElement?.isContentEditable ?? false,
      })),
    });
    // Edit state was set above in anticipation. Left on, it makes the global key handler ignore every shortcut.
    store.overlay.setTextEditInfo(store.history, null, true);
    itemState.releaseSortPositionHold(newItem.id);
    return;
  }

  console.warn("could not edit newly created item because its title element was not found", { type, newItemPath });
  store.overlay.setTextEditInfo(store.history, null, true);
  itemState.releaseSortPositionHold(newItem.id);
}

export const newItemInContext = (store: StoreContextModel, type: string, hitInfo: HitInfo, desktopPosPx: Vector) => {
  if (!canCreateItemsOnCurrentPage(store)) {
    store.overlay.contextMenuInfo.set(null);
    return;
  }

  let overElementVe = findPlaceholderAtDesktopPos(store, hitInfo, desktopPosPx) ?? HitInfoFns.getHitVe(hitInfo);
  const tableViewVe = HitInfoFns.getTableContainerVe(hitInfo);
  if (!isPlaceholder(overElementVe.displayItem) && tableViewVe != null &&
    TableFns.isInsideViewport(store, tableViewVe, desktopPosPx)) {
    overElementVe = tableViewVe;
  }
  const focusedListPageVe = focusedListPageCreateTarget(store, desktopPosPx);
  const translucentPageVe = outermostCreateBlockingTranslucentPageMaybe(overElementVe);

  let newItem;
  let newItemPath;

  if (translucentPageVe != null) {
    // As over an opaque page, create in the containing page at the cursor.
    const containingPageVe = translucentPageVe.parentPath
      ? findContainingPageVe(VesCache.current.readNode(translucentPageVe.parentPath) ?? null)
      : null;
    if (!containingPageVe) {
      store.overlay.contextMenuInfo.set(null);
      return;
    }
    const created = createItemInPage(store, type, containingPageVe, desktopPosPx, "create-beside-translucent-page");
    if (created == null) { return; }
    ({ newItem, newItemPath } = created);
  }

  else if (type != ItemType.Text && isPlaceholder(overElementVe.displayItem)) {
    if (!parentChainAllowsNewChild(overElementVe.displayItem.parentId)) {
      store.overlay.contextMenuInfo.set(null);
      return;
    }

    newItem = createNewItem(
      store,
      type,
      overElementVe.displayItem.parentId,
      overElementVe.displayItem.ordering,
      overElementVe.displayItem.relationshipToParent);

    itemState.delete(overElementVe.displayItem.id);
    server.deleteItem(overElementVe.displayItem.id);
    addNewItemForCreation(store, newItem);

    store.overlay.contextMenuInfo.set(null);
    arrangeNow(store, "create-from-placeholder");

    newItemPath = VeFns.addVeidToPath({ itemId: newItem.id, linkIdMaybe: null}, overElementVe.parentPath! );
  }

  else if (isPage(overElementVe.displayItem) && (overElementVe.flags & VisualElementFlags.ShowChildren) && !isTableView(overElementVe)) {
    const targetPageVe = focusedListPageVe ?? overElementVe;
    const created = createItemInPage(
      store,
      type,
      targetPageVe,
      desktopPosPx,
      focusedListPageVe ? "create-in-focused-list-page" : "create-in-page",
      focusedListPageVe ? null : hitInfo.overPositionGr,
    );
    if (created == null) { return; }
    ({ newItem, newItemPath } = created);
  }

  else if (isTableView(overElementVe)) {

    if (TableFns.isInsideViewport(store, overElementVe, desktopPosPx) ||
      overElementVe.tableBodyViewportBoundsPx != null) {
      const { insertRow, attachmentPos } = TableFns.tableModifiableColRow(store, overElementVe, desktopPosPx);
      const rowInfo = TableFns.tableVisibleRowAt(store, overElementVe, insertRow);
      const displayedChild = TableFns.tableAttachmentTargetAtRow(store, overElementVe, insertRow);

      if (attachmentPos == -1 || displayedChild == null) {
        const insertionTarget = TableFns.tableInsertionTarget(store, overElementVe, insertRow);
        if (!parentChainAllowsNewChild(insertionTarget.parentContainer.id)) {
          store.overlay.contextMenuInfo.set(null);
          return;
        }

        newItem = createNewItemAtChildrenPosition(store, type, insertionTarget.parentContainer, insertionTarget.insertIndex);
        addNewItemForCreation(store, newItem);
        store.overlay.contextMenuInfo.set(null);
        scrollTableToIncludeNewItemRow(store, overElementVe, newItem, insertRow);
        arrangeNow(store, "create-in-table-end");
        newItemPath = VeFns.addVeidToPath({ itemId: newItem.id, linkIdMaybe: null}, VeFns.veToPath(overElementVe));

      } else {
        if (!parentChainAllowsNewChild(displayedChild.id)) {
          store.overlay.contextMenuInfo.set(null);
          return;
        }

        const numPlaceholdersToCreate = type == ItemType.Text
          ? 0
          : attachmentPos > displayedChild.computed_attachments.length ? attachmentPos - displayedChild.computed_attachments.length : 0;
        for (let i=0; i<numPlaceholdersToCreate; ++i) {
          const placeholderItem = PlaceholderFns.create(displayedChild.ownerId, displayedChild.id, RelationshipToParent.Attachment, itemState.newOrderingAtEndOfAttachments(displayedChild.id));
          itemState.add(placeholderItem);
          server.addItem(placeholderItem, null);
        }

        newItem = createNewItem(
          store,
          type,
          displayedChild.id,
          itemState.newOrderingAtEndOfAttachments(displayedChild.id),
          RelationshipToParent.Attachment);

        addNewItemForCreation(store, newItem);

        store.overlay.contextMenuInfo.set(null);
        arrangeNow(store, "create-in-table-attachment");

        newItemPath = VeFns.addVeidToPath({ itemId: newItem.id, linkIdMaybe: null}, rowInfo?.path ?? VeFns.veToPath(overElementVe));
      }
    }

    else {
      // Outside a table item's child area, create in the containing page.
      const parentVe = VesCache.current.readNode(overElementVe.parentPath!)!;
      const created = createItemInPage(
        store,
        type,
        parentVe,
        desktopPosPx,
        "create-in-page-from-table",
      );
      if (created == null) { return; }
      ({ newItem, newItemPath } = created);
    }
  }

  else if (type != ItemType.Text && isLink(overElementVe.displayItem)) {
    const link = asLinkItem(overElementVe.displayItem);

    const currentPageId = store.history.currentPageVeid()!.itemId;
    if (!parentChainAllowsNewChild(currentPageId)) {
      store.overlay.contextMenuInfo.set(null);
      return;
    }

    const currentPage = itemState.get(currentPageId)!;
    newItem = createNewItem(
      store,
      type,
      currentPageId,
      itemState.newOrderingAtEndOfChildren(currentPageId),
      RelationshipToParent.Child);

    const isCalendarView = isPage(currentPage) && asPageItem(currentPage).arrangeAlgorithm === ArrangeAlgorithm.Calendar;

    if (isCalendarView) {
      newItem.spatialPositionGr = { x: 0.0, y: 0.0 };
      // For link creation in calendar view, try to find the page VE to calculate calendar date
      try {
        const currentPageVes = VesCache.render.findSingle(store.history.currentPageVeid()!);
        if (currentPageVes) {
          newItem.dateTime = calculateCalendarDateTime(desktopPosPx, currentPageVes.get(), store);
        }
      } catch (e) {
        // If we can't find the visual element or calculate calendar date, use current time
        console.warn("Could not calculate calendar date for link creation, using current time");
      }
    } else {
      newItem.spatialPositionGr = { x: 0.0, y: 0.0 };
    }

    addNewItemForCreation(store, newItem);

    link.linkTo = newItem.id;
    serverOrRemote.updateItem(link);

    store.overlay.contextMenuInfo.set(null);
    arrangeNow(store, "create-from-link");

    newItemPath = VeFns.addVeidToPath({ itemId: newItem.id, linkIdMaybe: overElementVe.linkItemMaybe!.id}, overElementVe.parentPath!);
  }

  else {
    const containingPageVe = focusedListPageVe ?? resolvePageCreateContext(store, hitInfo);
    if (!containingPageVe) {
      console.warn("cannot create item in context here", { type, hitInfo: HitInfoFns.toDebugString(hitInfo) });
      return;
    }

    const created = createItemInPage(
      store,
      type,
      containingPageVe,
      desktopPosPx,
      "create-in-containing-page",
    );
    if (created == null) { return; }
    ({ newItem, newItemPath } = created);
  }

  if (createsWithTitleEdit(type)) {
    focusNewItemForEditing(store, type, newItem, newItemPath);
  } else if (type == ItemType.Link) {
    store.history.setFocus(newItemPath);
  } else if (type == ItemType.Divider) {
    store.history.setFocus(newItemPath);
  } else if (type == ItemType.Work) {
    // Nothing to type in place: what a work item does is set in its dialog, so that opens straight away. It is
    // placed under the toolbar's Edit button, which shows once the new focus has been drawn.
    store.history.setFocus(newItemPath);
    setTimeout(() => openWorkItemEditor(store), 0);
  } else if (type == ItemType.Rating) {
    // noop.
  } else {
    // noop.
  }
}


/**
 * A new recipe attached to `holderVe`'s item, a table or a page, with its dialog opened: by convention a recipe goes on
 * what it's applied to, where the column menu and the recipe's dialog find it. It reads the item each work item using
 * it is attached to, as most recipes for a table's rows or a page's items do; the dialog changes that.
 */
export function newRecipeAttachedTo(store: StoreContextModel, holderVe: VisualElement): void {
  const holder = holderVe.displayItem;
  if (!parentChainAllowsNewChild(holder.id) || !itemCanEditChildren(holder)) { return; }
  const recipe = WorkFns.create(
    store.user.getUser().userId, holder.id, RelationshipToParent.Attachment, itemState.newOrderingAtEndOfAttachments(holder.id));
  recipe.workRecipe = true;
  recipe.workInputs = [{ attached: true }];
  itemState.add(recipe);
  server.addItem(recipe, null);
  arrangeNow(store, "create-recipe");
  store.history.setFocus(VeFns.addVeidToPath({ itemId: recipe.id, linkIdMaybe: null }, VeFns.veToPath(holderVe)));
  arrangeNow(store, "create-recipe-focus");
  setTimeout(() => openWorkItemEditor(store), 0);
}

/** A new recipe from the context menu: on the table under the cursor, or else on the page the menu was opened on. */
export function newRecipeInContext(store: StoreContextModel, hitInfo: HitInfo): void {
  store.overlay.contextMenuInfo.set(null);
  if (!canCreateItemsOnCurrentPage(store)) { return; }
  const holderVe = HitInfoFns.getTableContainerVe(hitInfo) ?? resolvePageCreateContext(store, hitInfo);
  if (holderVe != null) { newRecipeAttachedTo(store, holderVe); }
}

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
import { asAttachmentsItem, isAttachmentsItem } from "../items/base/attachments-item";
import { ItemFns } from "../items/base/item-polymorphism";
import { GroupFns } from "../items/base/group-item";
import { PositionalItem, asPositionalItem, isPositionalItem } from "../items/base/positional-item";
import { asCompositeItem, isComposite } from "../items/composite-item";
import { LinkFns, asLinkItem, isLink } from "../items/link-item";
import { ArrangeAlgorithm, PageFns, PageItem, asPageItem, isPage } from "../items/page-item";
import { asWorkItem, isWork } from "../items/work-item";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { VeFns, Veid, VisualElement } from "../layout/visual-element";
import { Item } from "../items/base/item";
import { ContainerItem } from "../items/base/container-item";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { MouseActionState } from "./state";
import { Dimensions, Vector, vectorSubtract } from "../util/geometry";
import { panic } from "../util/lang";
import { newOrderingAtBeginning, newOrderingAtEnd, newOrderingBetween } from "../util/ordering";

export interface GroupMoveItem {
  veid: Veid,
  startPosGr: Vector,
  parentId: string,
}

// Composite members and calendar entries can be selected together, but a drag there moves only the grabbed item.
export function canDragSelectionFrom(parent: Item): boolean {
  return !isComposite(parent) && !(isPage(parent) && asPageItem(parent).arrangeAlgorithm == ArrangeAlgorithm.Calendar);
}

type GroupMoveEntry = {
  entry: GroupMoveItem,
  item: PositionalItem,
}

function veidsMatch(a: Veid, b: Veid): boolean {
  return a.itemId === b.itemId && a.linkIdMaybe === b.linkIdMaybe;
}

export function movingHitIgnoreIds(
  activeVisualElement: VisualElement,
  group: Array<GroupMoveItem> | null | undefined,
): Array<string> {
  const ignoreIds: Array<string> = [];
  const addIgnoreId = (id: string | null | undefined) => {
    if (id != null && !ignoreIds.includes(id)) {
      ignoreIds.push(id);
    }
  };
  // An item is hit as what it shows: a link as its target, a work item as its answer (and a link to one as both).
  const addShownIgnoreIds = (item: Item | null | undefined) => {
    if (item != null && isWork(item)) { addIgnoreId(asWorkItem(item).computed_answerId); }
  };
  const addItemAndLinkedTargetIgnoreIds = (itemId: string | null | undefined) => {
    addIgnoreId(itemId);
    if (itemId == null) { return; }
    const item = itemState.get(itemId);
    addShownIgnoreIds(item);
    if (item != null && isLink(item)) {
      const targetId = LinkFns.getLinkToId(asLinkItem(item));
      addIgnoreId(targetId);
      addShownIgnoreIds(itemState.get(targetId));
    }
  };
  const addAttachmentIgnoreIds = (itemId: string | null | undefined) => {
    if (itemId == null) { return; }
    const item = itemState.get(itemId);
    if (item == null || !isAttachmentsItem(item)) { return; }
    for (let attachmentId of asAttachmentsItem(item).computed_attachments) {
      addItemAndLinkedTargetIgnoreIds(attachmentId);
    }
  };
  const addCompositeChildrenIgnoreIds = (itemId: string | null | undefined) => {
    if (itemId == null) { return; }
    const item = itemState.get(itemId);
    if (item == null || !isComposite(item)) { return; }
    const compositeItem = asCompositeItem(item);
    for (let childId of compositeItem.computed_children) {
      addItemAndLinkedTargetIgnoreIds(childId);
    }
  };

  addIgnoreId(activeVisualElement.displayItem.id);
  addIgnoreId(activeVisualElement.linkItemMaybe?.id);
  addIgnoreId(activeVisualElement.actualLinkItemMaybe?.id);
  addAttachmentIgnoreIds(activeVisualElement.displayItem.id);
  addAttachmentIgnoreIds(activeVisualElement.linkItemMaybe?.id);
  addAttachmentIgnoreIds(activeVisualElement.actualLinkItemMaybe?.id);
  addCompositeChildrenIgnoreIds(activeVisualElement.displayItem.id);

  for (const entry of group ?? []) {
    addIgnoreId(entry.veid.itemId);
    addIgnoreId(entry.veid.linkIdMaybe);
    addAttachmentIgnoreIds(entry.veid.itemId);
    addAttachmentIgnoreIds(entry.veid.linkIdMaybe);
    addCompositeChildrenIgnoreIds(entry.veid.itemId);
  }

  return ignoreIds;
}

export function calculateMoveToPagePositionGr(
  store: StoreContextModel,
  moveToVe: VisualElement,
  desktopPx: Vector,
  activeItem: PositionalItem,
  relationshipToParent: string,
  clickOffsetProp: Vector | null,
): { activePosGr: Vector, startPosBl: Vector, moveToPageInnerSizeBl: Dimensions } {
  if (!isPage(moveToVe.displayItem)) {
    panic(`calculateMoveToPagePositionGr: target is not a page (${moveToVe.displayItem.itemType}).`);
  }

  const moveToPage = asPageItem(moveToVe.displayItem);
  const moveToPageInnerSizeBl = PageFns.calcInnerSpatialDimensionsBl(moveToPage);
  const mousePointGr = VeFns.desktopPxToPageGr(store, moveToVe, desktopPx);
  const mousePointBl = (() => {
    if (mousePointGr != null) {
      return {
        x: Math.round((mousePointGr.x / GRID_SIZE) * 2.0) / 2.0,
        y: Math.round((mousePointGr.y / GRID_SIZE) * 2.0) / 2.0,
      };
    }

    const pagePx = VeFns.desktopPxToTopLevelPagePx(store, desktopPx);
    const moveToPageAbsoluteBoundsPx = VeFns.veBoundsRelativeToDesktopPx(store, moveToVe);
    return {
      x: Math.round((pagePx.x - moveToPageAbsoluteBoundsPx.x) / moveToPageAbsoluteBoundsPx.w * moveToPageInnerSizeBl.w * 2.0) / 2.0,
      y: Math.round((pagePx.y - moveToPageAbsoluteBoundsPx.y) / moveToPageAbsoluteBoundsPx.h * moveToPageInnerSizeBl.h * 2.0) / 2.0,
    };
  })();

  const activeItemDimensionsBl = ItemFns.calcSpatialDimensionsBl(activeItem);
  const clickOffsetInActiveItemBl = relationshipToParent == RelationshipToParent.Child && clickOffsetProp != null
    ? {
      x: Math.round(activeItemDimensionsBl.w * clickOffsetProp.x * 2.0) / 2.0,
      y: Math.round(activeItemDimensionsBl.h * clickOffsetProp.y * 2.0) / 2.0,
    }
    : { x: 0, y: 0 };

  const startPosBl = vectorSubtract(mousePointBl, clickOffsetInActiveItemBl);
  return {
    activePosGr: { x: startPosBl.x * GRID_SIZE, y: startPosBl.y * GRID_SIZE },
    startPosBl,
    moveToPageInnerSizeBl,
  };
}

export function getGroupMoveEntriesInParent(
  group: Array<GroupMoveItem> | null | undefined,
  sourceParentId: string,
): Array<GroupMoveEntry> {
  if (!group || group.length == 0) { return []; }

  const result: Array<GroupMoveEntry> = [];
  for (const entry of group) {
    const itemId = entry.veid.linkIdMaybe ? entry.veid.linkIdMaybe : entry.veid.itemId;
    const itemMaybe = itemState.get(itemId);
    if (!itemMaybe || !isPositionalItem(itemMaybe)) { continue; }
    const item = asPositionalItem(itemMaybe);
    if (item.parentId != sourceParentId) { continue; }
    result.push({ entry, item });
  }
  return result;
}

/** Reading order of the items of a group move: top to bottom then left to right, where the drag started. */
export function compareGroupMoveItems(a: GroupMoveItem, b: GroupMoveItem): number {
  return a.startPosGr.y - b.startPosGr.y || a.startPosGr.x - b.startPosGr.x;
}

/**
 * All items moving with activeItem, in the order they go into an ordered page (list, dock, grid, justified, catalog,
 * document): their reading order, where the drag started. Just activeItem when it isn't part of a group move.
 */
export function orderedGroupMoveItems(activeItem: Item): Array<Item> {
  const entries = getGroupMoveEntriesInParent(MouseActionState.getGroupMoveItems(), activeItem.parentId);
  if (!entries.some(({ item }) => item.id == activeItem.id)) {
    return [activeItem];
  }
  return entries
    .sort((a, b) => compareGroupMoveItems(a.entry, b.entry))
    .map(({ item }) => item);
}

/** The most items of a group move drawn stacked or piled under the cursor over an ordered page. A badge counts the rest. */
export const GROUP_MOVE_STACK_MAX_ITEMS = 5;

/**
 * The run of orderedItems (from orderedGroupMoveItems) drawn under the cursor over an ordered page: at most
 * GROUP_MOVE_STACK_MAX_ITEMS, with the active item as near the middle as the ends allow, so it stays under the cursor
 * with its neighbours either side of it.
 */
export function groupMoveStackWindow(orderedItems: Array<Item>, activeItemId: string): {
  items: Array<Item>,
  activeIndex: number,
  hiddenCount: number,
} {
  const activeIndex = Math.max(0, orderedItems.findIndex(item => item.id == activeItemId));
  const count = Math.min(orderedItems.length, GROUP_MOVE_STACK_MAX_ITEMS);
  const start = Math.max(0, Math.min(activeIndex - Math.floor(count / 2), orderedItems.length - count));
  return {
    items: orderedItems.slice(start, start + count),
    activeIndex: activeIndex - start,
    hiddenCount: orderedItems.length - count,
  };
}

/**
 * Start positions for a group move selected from rows (of a list page, table or table page), where the items' own
 * spatial positions say nothing about how they are laid out: stacked top to bottom in the order of items, as they are
 * dropped into a spatial page. orderedGroupMoveItems then sorts the group back into that order.
 */
export function stackedGroupMoveStartPositionsGr(items: Array<PositionalItem>): Array<Vector> {
  let yGr = 0;
  return items.map(item => {
    const posGr = { x: 0, y: yGr };
    yGr += ItemFns.calcSpatialDimensionsBl(item).h * GRID_SIZE;
    return posGr;
  });
}

/**
 * Give items, in order, orderings that put them together at indexAmongOthers among the children of parent that are
 * not in items, moving any that aren't children of parent into it.
 */
export function placeItemsAtChildrenPosition(
  parent: ContainerItem,
  items: Array<PositionalItem>,
  indexAmongOthers: number,
): void {
  const ids = items.map(item => item.id);
  const orderings = parent.computed_children
    .filter(id => !ids.includes(id))
    .map(id => itemState.get(id)!.ordering);
  let orderingIndex = Math.max(0, Math.min(indexAmongOthers, orderings.length));
  for (const item of items) {
    const ordering = orderingIndex == 0
      ? newOrderingAtBeginning(orderings)
      : orderingIndex == orderings.length
        ? newOrderingAtEnd(orderings)
        : newOrderingBetween(orderings[orderingIndex - 1], orderings[orderingIndex]);
    orderings.splice(orderingIndex++, 0, ordering);
    if (item.parentId != parent.id) {
      itemState.moveToNewParent(item, parent.id, RelationshipToParent.Child, ordering);
    } else {
      item.ordering = ordering;
    }
  }
  itemState.sortChildren(parent.id);
}

/**
 * Pin items to band of list page page, at indexAmongOthers among the other children pinned there. Their orderings are
 * placed among those children only. In a page sorted by title, the children next to the band in computed_children
 * may be unpinned, with orderings that have nothing to do with the band's.
 */
export function placeItemsInListPageBand(
  page: PageItem,
  items: Array<PositionalItem>,
  band: "top" | "bottom",
  indexAmongOthers: number,
): void {
  const ids = items.map(item => item.id);
  const orderings = PageFns.listPagePinnedChildIds(page, band, ids).map(id => itemState.get(id)!.ordering);
  let orderingIndex = Math.max(0, Math.min(indexAmongOthers, orderings.length));
  for (const item of items) {
    const ordering = orderingIndex == 0
      ? newOrderingAtBeginning(orderings)
      : orderingIndex == orderings.length
        ? newOrderingAtEnd(orderings)
        : newOrderingBetween(orderings[orderingIndex - 1], orderings[orderingIndex]);
    orderings.splice(orderingIndex++, 0, ordering);
    if (item.parentId != page.id || item.relationshipToParent != RelationshipToParent.Child) {
      itemState.moveToNewParent(item, page.id, RelationshipToParent.Child, ordering);
    } else {
      item.ordering = ordering;
    }
    item.pinnedTo = band;
  }
  itemState.sortChildren(page.id);
}

export function moveGroupToChildParentPreservingOffsets(
  group: Array<GroupMoveItem> | null | undefined,
  activeVeid: Veid,
  sourceParentId: string,
  targetParentId: string,
  placement: Vector | "top-left",
): Array<string> {
  const groupEntries = getGroupMoveEntriesInParent(group, sourceParentId);
  if (groupEntries.length == 0) { return []; }

  const activeEntry = groupEntries.find(({ entry }) => veidsMatch(entry.veid, activeVeid))?.entry;
  if (!activeEntry) { return []; }

  // For a blind drop the group's top left goes at the origin, regardless of which item was grabbed.
  const deltaFromStart = placement == "top-left"
    ? {
      x: -Math.min(...groupEntries.map(({ entry }) => entry.startPosGr.x)),
      y: -Math.min(...groupEntries.map(({ entry }) => entry.startPosGr.y)),
    }
    : vectorSubtract(placement, activeEntry.startPosGr);

  const wholeGroupIds = GroupFns.wholeGroupIds(sourceParentId, groupEntries.map(({ item }) => item.id));
  const movedIds: Array<string> = [];
  for (const { entry, item } of groupEntries) {
    item.spatialPositionGr = {
      x: entry.startPosGr.x + deltaFromStart.x,
      y: entry.startPosGr.y + deltaFromStart.y,
    };
    const keepGroupId = item.groupId != null && wholeGroupIds.has(item.groupId);
    itemState.moveToNewParent(item, targetParentId, RelationshipToParent.Child, undefined, keepGroupId);
    movedIds.push(item.id);
  }
  return movedIds;
}

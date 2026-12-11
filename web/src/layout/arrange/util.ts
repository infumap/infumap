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

import { Item } from "../../items/base/item";
import { asXSizableItem, isXSizableItem } from "../../items/base/x-sizeable-item";
import { MouseAction, MouseActionState } from "../../input/state";
import { LinkFns, LinkItem, asLinkItem, isLink, StandInItem } from "../../items/link-item";
import { asWorkItem, isWork, workAnswerMaybe } from "../../items/work-item";
import { StoreContextModel } from "../../store/StoreProvider";
import { itemState } from "../../store/ItemState";
import { EMPTY_UID } from "../../util/uid";
import { initiateLoadItemMaybe, initiateLoadItemFromRemoteMaybe, retryLinkIfVisible, RemoteLoadStatus, itemLoadFromRemoteStatus, linkIdToRemoteInfo, itemLoadLastSessionId } from "../load";
import { RemoteSessions } from "../../store/RemoteSessions";
import { ItemGeometry } from "../item-geometry";
import { BoundingBox } from "../../util/geometry";
import { HitboxFlags, HitboxFns } from "../hitbox";
import { VeFns, VisualElement } from "../visual-element";
import { isQuerySearchResultLink } from "../../items/search-item";
import { LINK_TRIANGLE_SIZE_PX, MIN_DETAILED_CHILD_SCALE } from "../../constants";
import { NoteFlags } from "../../items/base/flags-item";
import { asNoteItem, isNote } from "../../items/note-item";
import { PageItem } from "../../items/page-item";
import { getTextStyleForNote } from "../text";


/**
 * Whether a child of a non-interactive page, drawn at the given scale (relative to natural size), should be drawn in
 * detail (with text) rather than as an outline. Larger text (e.g. headings) remains detailed at smaller scales.
 */
export function previewChildIsDetailed(displayItem: Item, scale: number): boolean {
  return isNote(displayItem)
    ? previewTextIsDetailed(getTextStyleForNote(asNoteItem(displayItem).flags).fontSize, scale)
    : scale >= MIN_DETAILED_CHILD_SCALE;
}

/**
 * Whether text of the given (natural) font size, in a non-interactive page drawn at the given scale, is large enough
 * to be drawn rather than outlined. The same cutoff as previewChildIsDetailed, for text that isn't a child item (e.g.
 * a document page title).
 */
export function previewTextIsDetailed(fontSizePx: number, scale: number): boolean {
  return scale * fontSizePx / getTextStyleForNote(NoteFlags.None).fontSize >= MIN_DETAILED_CHILD_SCALE;
}


export interface VePropertiesForItem {
  displayItem: Item,
  linkItemMaybe: StandInItem | null,
  spatialWidthGr: number,
};


/**
 * Given an item, calculate the visual element display item (what is visually depicted), linkItemMaybe and spatialWidthGr.
 *
 * A work item with an answer is drawn as its answer, as a link is drawn as its target: the answer is the display item,
 * and the work item is the visual element's linkItemMaybe, its stand-in. Why the work item itself, and not a link made
 * for it on the client (as search results have):
 * - What the user moves, resizes, selects, deletes, focuses (and gets the toolbar of) and navigates by keyboard is the
 *   visual element's tree item, which is linkItemMaybe. Those must act on the work item, and a client-only link would
 *   have its own id, place and size, to be mapped back to the work item at every one of them, or written to nowhere.
 * - Opening one opens the answer (a popup, or navigating into a page answer, later) as for a link's target, through the
 *   same veid, {answer, work item}, and the triangle leads back to the work item, by its own id.
 * - Links' size fields are what a table answer needs, so a work item has them too (spatialHeightGr), and code that
 *   reads a stand-in's place and size reads the work item's. What only a link has (its target, its settings) is
 *   behind isLink, so StandInItem leaves it out and the compiler finds each use.
 * A link to a work item is drawn as the answer too, through the link, which is then the stand-in.
 */
export function getVePropertiesForItem(store: StoreContextModel, item: Item): VePropertiesForItem {
  let displayItem = item;
  let linkItemMaybe: StandInItem | null = null;
  let spatialWidthGr = isXSizableItem(displayItem)
    ? asXSizableItem(displayItem).spatialWidthGr
    : 0;
  if (isWork(item)) {
    const answer = workAnswerMaybe(asWorkItem(item));
    if (answer == null) { return { displayItem, linkItemMaybe, spatialWidthGr }; }
    return { displayItem: answer, linkItemMaybe: asWorkItem(item), spatialWidthGr };
  }
  if (!isLink(item)) {
    return { displayItem, linkItemMaybe, spatialWidthGr };
  }

  const link: LinkItem = asLinkItem(item);
  linkItemMaybe = link;
  const linkToId = LinkFns.getLinkToId(link);
  const activeLinkIdMaybe = MouseActionState.getActiveLinkIdMaybe();
  const activeLinkedDisplayItemMaybe = MouseActionState.getActiveLinkedDisplayItemMaybe();
  const displayItemMaybe = itemState.get(linkToId)!;
  if (displayItemMaybe != null) {
    displayItem = displayItemMaybe!;
    // A link to a work item is drawn as the work item is: as its answer, if it has one.
    if (isWork(displayItem)) { displayItem = workAnswerMaybe(asWorkItem(displayItem)) ?? displayItem; }
    if (isXSizableItem(displayItem)) {
      spatialWidthGr = linkItemMaybe.spatialWidthGr;
    }
  } else if (!MouseActionState.empty() && activeLinkIdMaybe === linkItemMaybe.id && activeLinkedDisplayItemMaybe) {
    displayItem = activeLinkedDisplayItemMaybe;
    if (isXSizableItem(displayItem)) {
      spatialWidthGr = linkItemMaybe.spatialWidthGr;
    }
  } else {
    if (link.linkTo != EMPTY_UID && link.linkTo != '') {
      if (!link.linkTo.startsWith("http")) {
        const parentIdToSort = item.parentId;
        initiateLoadItemMaybe(store, link.linkTo, parentIdToSort);
      } else {
        const lastIdx = link.linkTo.lastIndexOf('/');
        if (lastIdx != -1) {
          const baseUrl = link.linkTo.substring(0, lastIdx);
          // baseUrl may not be the base URL of the infumap instance because identifiers
          // in the form {user}/{id} are allowed. however, the server responds to all
          // urls that end in /command (restricted to the user, if specified, else not).
          const id = link.linkTo.substring(lastIdx + 1);
          const parentIdToSort = item.parentId;
          const remoteInfo = linkIdToRemoteInfo[linkItemMaybe.id];
          if (remoteInfo) {
            const status = itemLoadFromRemoteStatus[remoteInfo.itemId];
            if (status === RemoteLoadStatus.AuthRequired || status === RemoteLoadStatus.Failed) {
              const session = RemoteSessions.get(baseUrl);
              if (session) {
                let sessionId: string | null = null;
                try {
                  const sessionData = JSON.parse(session.sessionDataString);
                  sessionId = sessionData.sessionId;
                } catch (_e) { }

                if (sessionId && itemLoadLastSessionId[remoteInfo.itemId] === sessionId) {
                  return { displayItem, linkItemMaybe, spatialWidthGr };
                }

                initiateLoadItemFromRemoteMaybe(store, remoteInfo.itemId, remoteInfo.baseUrl, linkItemMaybe.id, parentIdToSort, true);
                return { displayItem, linkItemMaybe, spatialWidthGr };
              } else {
                return { displayItem, linkItemMaybe, spatialWidthGr };
              }
            }
          }
          const currentStatus = itemLoadFromRemoteStatus[id];
          if (currentStatus === undefined) {
            initiateLoadItemFromRemoteMaybe(store, id, baseUrl, linkItemMaybe.id, parentIdToSort);
          }
        }
      }
    }
  }

  return { displayItem, linkItemMaybe, spatialWidthGr };
}

/**
 * The item `item` is drawn through, when it is drawn as another: a link, or a work item with an answer (see
 * getVePropertiesForItem). For an arrangement's actualLinkItemMaybe.
 */
export function standInMaybe(item: Item): StandInItem | null {
  if (isLink(item)) { return asLinkItem(item); }
  if (isWork(item) && workAnswerMaybe(asWorkItem(item)) != null) { return asWorkItem(item); }
  return null;
}

export function getMovingTreeItemInParentMaybe(parentId: string): Item | null {
  if (MouseActionState.empty() || !MouseActionState.isAction(MouseAction.Moving)) {
    return null;
  }

  const activeElementPath = MouseActionState.getActiveElementPath();
  const movingItem = activeElementPath != null
    ? VeFns.treeItemFromPath(activeElementPath)
    : (() => {
      const activeVisualElement = MouseActionState.getActiveVisualElement();
      return activeVisualElement ? VeFns.treeItem(activeVisualElement) : null;
    })();

  if (movingItem == null || movingItem.parentId != parentId) {
    return null;
  }

  return movingItem;
}

/**
 * The ids of the items being moved: the active item and the rest of a group. When the drag made copies or links, these
 * are what moves, and the originals stay where they are.
 */
function movingItemIds(): Set<string> {
  const ids = new Set<string>();
  const activeElementPath = MouseActionState.getActiveElementPath();
  const activeItem = activeElementPath == null ? null : VeFns.treeItemFromPath(activeElementPath);
  if (activeItem != null) { ids.add(activeItem.id); }
  for (const entry of MouseActionState.getGroupMoveItems() ?? []) {
    ids.add(entry.veid.linkIdMaybe ?? entry.veid.itemId);
  }
  return ids;
}

/**
 * The slots of container containerId (children, or for a list page or table rows) that are kept empty during a move:
 * those of the items being dragged from it, whether they are still in it or have been carried into another page on the
 * way to the drop.
 *
 * Laying out the page without them, as was done before, closed the gap at once, so nothing showed where the items came
 * from. That matters most when the drop doesn't move them, as when they are dropped on the chat panel to attach them.
 */
export function moveSourceGapIds(containerId: string): Set<string> {
  if (MouseActionState.empty() || !MouseActionState.isAction(MouseAction.Moving)) { return new Set(); }
  const slots = MouseActionState.getMoveSourceSlots();
  if (slots == null || slots.containerId != containerId) { return new Set(); }
  const moving = movingItemIds();
  return new Set(slots.ids.filter(id => moving.has(id)));
}

/**
 * The slots kept empty in container containerId, in order, as the ids of the items they are for, among its children
 * not being moved, which are given by childIds. For measuring the container as it is laid out during a move.
 */
export function childIdsWithMoveSourceGaps(containerId: string, childIds: Array<string>): Array<string> {
  if (moveSourceGapIds(containerId).size == 0) { return childIds; }
  return withMoveSourceGaps(containerId, childIds, id => id).map(slot => slot.item ?? slot.gapId!);
}

/** The slot indices of the moveSourceOutlines of an ordered page that has them (grid, catalog), in order. */
export function moveSourceSlotIndices(pageVe: VisualElement): Array<number> {
  return pageVe.moveSourceOutlines
    .map(outline => outline.slotIndex)
    .filter((slotIndex): slotIndex is number => slotIndex != null)
    .sort((a, b) => a - b);
}

/**
 * The insertion index among the children not being moved of slot slotIndex of a grid or catalog page (a cell, or a row
 * boundary), given the slots kept empty for the items being moved (gapSlotIndices, in order). A drop on one of those
 * slots puts the items back.
 */
export function insertionIndexFromSlotIndex(slotIndex: number, gapSlotIndices: Array<number>): number {
  return slotIndex - gapSlotIndices.filter(gapSlotIndex => gapSlotIndex < slotIndex).length;
}

export type MoveSourceSlot<T> = { item: T, gapId: null } | { item: null, gapId: string };

/**
 * laidOut, the children or rows of container containerId not being moved, in order, with the gaps of moveSourceGapIds
 * back where they were when the move started.
 */
export function withMoveSourceGaps<T>(
  containerId: string,
  laidOut: Array<T>,
  idOf: (t: T) => string,
): Array<MoveSourceSlot<T>> {
  const gapIds = moveSourceGapIds(containerId);
  if (gapIds.size == 0) { return laidOut.map(item => ({ item, gapId: null })); }
  const byId = new Map(laidOut.map(item => [idOf(item), item]));
  const used = new Set<T>();
  const result: Array<MoveSourceSlot<T>> = [];
  for (const id of MouseActionState.getMoveSourceSlots()!.ids) {
    if (gapIds.has(id)) {
      result.push({ item: null, gapId: id });
      continue;
    }
    const item = byId.get(id);
    if (item != null && !used.has(item)) {
      result.push({ item, gapId: null });
      used.add(item);
    }
  }
  // Anything added to the page since the move started goes after.
  for (const item of laidOut) {
    if (!used.has(item)) { result.push({ item, gapId: null }); }
  }
  return result;
}

/**
 * The children a grid, justified or catalog page is sized for during a move, in order: those not moving (movingIds),
 * and those that were its children when the move started, even if they have since left. Sizing the page for just the
 * children it lays out would change its height as items are lifted out and, since scroll position is proportional to
 * height, shift everything in it under the cursor. Items moving in from elsewhere don't count until they are dropped.
 */
export function childIdsSizingPageDuringMove(page: PageItem, movingIds: Set<string>): Array<string> {
  const moveIsActive = !MouseActionState.empty() && MouseActionState.isAction(MouseAction.Moving);
  const startChildIds = moveIsActive
    ? (MouseActionState.getMoveRollback() ?? []).filter(entry => entry.parentId == page.id).map(entry => entry.id)
    : [];
  const startChildIdSet = new Set(startChildIds);
  const childIdSet = new Set(page.computed_children);
  return [
    ...page.computed_children.filter(id => !movingIds.has(id) || startChildIdSet.has(id)),
    ...startChildIds.filter(id => !childIdSet.has(id)),
  ];
}

export function addContiguousStackedGapHitboxes(
  childGeometries: Array<ItemGeometry>,
  bandWidthPx: number,
  focusOnly: boolean = true,
  inertRow: (index: number) => boolean = () => false,
): void {
  // Adjacent bands must claim their shared edges; strict rectangle containment
  // otherwise leaves a seam that falls through to page-background selection.
  for (let i = 0; i < childGeometries.length; ++i) {
    const geometry = childGeometries[i];
    const inert = inertRow(i);
    const prevGeometry = i > 0 ? childGeometries[i - 1] : null;
    const nextGeometry = i + 1 < childGeometries.length ? childGeometries[i + 1] : null;

    const bandTopPx = prevGeometry == null
      ? geometry.boundsPx.y
      : (prevGeometry.boundsPx.y + prevGeometry.boundsPx.h + geometry.boundsPx.y) / 2;
    const bandBottomPx = nextGeometry == null
      ? geometry.boundsPx.y + geometry.boundsPx.h
      : (geometry.boundsPx.y + geometry.boundsPx.h + nextGeometry.boundsPx.y) / 2;

    const gapAboveHeightPx = geometry.boundsPx.y - bandTopPx;
    if (gapAboveHeightPx > 0) {
      geometry.hitboxes.unshift(HitboxFns.create(HitboxFlags.Click, {
        x: -geometry.boundsPx.x,
        y: bandTopPx - geometry.boundsPx.y,
        w: bandWidthPx,
        h: gapAboveHeightPx,
      }, { focusOnly, inert, allowOutsideBounds: true, includeEdges: true }));
    }

    const gapBelowHeightPx = bandBottomPx - (geometry.boundsPx.y + geometry.boundsPx.h);
    if (gapBelowHeightPx > 0) {
      geometry.hitboxes.unshift(HitboxFns.create(HitboxFlags.Click, {
        x: -geometry.boundsPx.x,
        y: geometry.boundsPx.h,
        w: bandWidthPx,
        h: gapBelowHeightPx,
      }, { focusOnly, inert, allowOutsideBounds: true, includeEdges: true }));
    }
  }
}

export function addContiguousStackedRowMarginHitboxes(
  childGeometries: Array<ItemGeometry>,
  bandWidthPx: number,
  focusOnly: boolean = true,
  inertRow: (index: number) => boolean = () => false,
): void {
  for (let i = 0; i < childGeometries.length; ++i) {
    const geometry = childGeometries[i];
    const inert = inertRow(i);

    if (geometry.boundsPx.x > 0) {
      geometry.hitboxes.unshift(HitboxFns.create(HitboxFlags.Click, {
        x: -geometry.boundsPx.x,
        y: 0,
        w: geometry.boundsPx.x,
        h: geometry.boundsPx.h,
      }, { focusOnly, inert, allowOutsideBounds: true, includeEdges: true }));
    }

    const rightMarginWidthPx = bandWidthPx - (geometry.boundsPx.x + geometry.boundsPx.w);
    if (rightMarginWidthPx > 0) {
      geometry.hitboxes.unshift(HitboxFns.create(HitboxFlags.Click, {
        x: geometry.boundsPx.w,
        y: 0,
        w: rightMarginWidthPx,
        h: geometry.boundsPx.h,
      }, { focusOnly, inert, allowOutsideBounds: true, includeEdges: true }));
    }
  }
}

/**
 * Adds the link triangle hitbox to the geometry of an item rendered via a link in a cell based arrangement.
 * Search result links are not real items, so their triangle is not interactive.
 */
export function addLinkTriangleHitboxMaybe(geometry: ItemGeometry, actualLinkItemMaybe: StandInItem | null): void {
  if (actualLinkItemMaybe == null || isQuerySearchResultLink(actualLinkItemMaybe)) { return; }
  geometry.hitboxes.push(HitboxFns.create(HitboxFlags.TriangleLinkSettings, {
    x: 0, y: 0, w: LINK_TRIANGLE_SIZE_PX + 2, h: LINK_TRIANGLE_SIZE_PX + 2,
  }));
}


/**
 * Scales geometry laid out relative to the origin of an area by the given factor, and positions it in that area.
 */
export function scaleGeometry(geometry: ItemGeometry, areaBoundsPx: BoundingBox, scale: number): ItemGeometry {
  const scaleBoundsPx = (b: BoundingBox): BoundingBox => ({
    x: areaBoundsPx.x + b.x * scale,
    y: areaBoundsPx.y + b.y * scale,
    w: b.w * scale,
    h: b.h * scale,
  });
  return {
    ...geometry,
    boundsPx: scaleBoundsPx(geometry.boundsPx),
    viewportBoundsPx: geometry.viewportBoundsPx == null ? null : scaleBoundsPx(geometry.viewportBoundsPx),
    blockSizePx: { w: geometry.blockSizePx.w * scale, h: geometry.blockSizePx.h * scale },
    attachmentBlockSizePx: geometry.attachmentBlockSizePx == null ? undefined : geometry.attachmentBlockSizePx * scale,
    attachmentAnchorRightPx: geometry.attachmentAnchorRightPx == null ? undefined : geometry.attachmentAnchorRightPx * scale,
    // Hitbox bounds are relative to the item's bounds.
    hitboxes: geometry.hitboxes.map(hitbox => ({
      ...hitbox,
      boundsPx: { x: hitbox.boundsPx.x * scale, y: hitbox.boundsPx.y * scale, w: hitbox.boundsPx.w * scale, h: hitbox.boundsPx.h * scale },
    })),
  };
}

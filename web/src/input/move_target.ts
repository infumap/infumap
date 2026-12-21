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

import { isContainer } from "../items/base/container-item";
import { ArrangeAlgorithm, asPageItem, isPage } from "../items/page-item";
import { HitboxFlags } from "../layout/hitbox";
import { isAnswerOrInAnswer } from "../items/work-item";
import { isQuerySearchResultsPage } from "../items/search-results";
import { VesCache } from "../layout/ves-cache";
import { VisualElement, VisualElementFlags, VisualElementPath, VeFns } from "../layout/visual-element";
import { wouldCreateRelationshipCycle } from "../store/ItemState";
import { panic } from "../util/lang";
import { Uid } from "../util/uid";
import { HitInfo, HitInfoFns } from "./hit";
import { getGroupMoveEntriesInParent, type GroupMoveItem } from "./move_group";


export type InternalMoveTargetValidity =
  | "valid"
  | "transient-ui"
  | "unsupported";

export interface ResolvedInternalMoveTarget {
  onRowIcon: boolean,
  hoverContainerVe: VisualElement,
  hoverContainerPath: VisualElementPath,
  positioningPageVe: VisualElement,
  positioningPagePath: VisualElementPath,
  resolvedParentId: Uid | null,
  displayedInTransientUi: boolean,
  backedByPersistentContainer: boolean,
  validity: InternalMoveTargetValidity,
}

export function moveTargetWouldCreateRelationshipCycle(
  hitInfo: HitInfo,
  target: ResolvedInternalMoveTarget,
  activeVe: VisualElement,
  group: Array<GroupMoveItem> | null | undefined,
): boolean {
  // Use the items actually being moved, not the displayed targets of links.
  const activeItem = VeFns.treeItem(activeVe);
  const groupEntries = getGroupMoveEntriesInParent(group, activeItem.parentId);
  const movingIds = groupEntries.some(({ item }) => item.id == activeItem.id)
    ? groupEntries.map(({ item }) => item.id)
    : [activeItem.id];
  const parentIds = new Set<Uid>([
    target.hoverContainerVe.displayItem.id,
    target.positioningPageVe.displayItem.id,
    // An ignored item can still be the popup root. Reject the whole surface,
    // including its header and children, rather than falling through it.
    hitInfo.rootVes.get().displayItem.id,
  ]);
  if (hitInfo.subRootVe) { parentIds.add(hitInfo.subRootVe.displayItem.id); }
  if (hitInfo.subSubRootVe) { parentIds.add(hitInfo.subSubRootVe.displayItem.id); }
  if (hitInfo.overVes &&
    (hitInfo.hitboxType & (HitboxFlags.Attach | HitboxFlags.AttachComposite | HitboxFlags.OpenPopup))) {
    parentIds.add(hitInfo.overVes.get().displayItem.id);
  }
  return movingIds.some(itemId =>
    [...parentIds].some(parentId => wouldCreateRelationshipCycle(itemId, parentId)));
}

export function resolveMoveTargetPageVe(moveToVe: VisualElement): VisualElement {
  let candidate: VisualElement | null = moveToVe;
  while (candidate) {
    if (isPage(candidate.displayItem)) { return candidate; }
    if (!candidate.parentPath) { break; }
    candidate = VesCache.current.readNode(candidate.parentPath) ?? null;
  }
  panic(`unexpected move target type: ${moveToVe.displayItem.itemType}`);
}

export function isDisplayedInTransientSearchUi(ve: VisualElement | null): boolean {
  let current = ve;
  while (current) {
    if (isQuerySearchResultsPage(current.displayItem)) {
      return true;
    }
    if (!current.parentPath) {
      return false;
    }
    current = VesCache.current.readNode(current.parentPath) ?? null;
  }
  return false;
}

function ignoreSetFrom(ignoreItems: Array<Uid> | Set<Uid>): Set<Uid> {
  return Array.isArray(ignoreItems) ? new Set(ignoreItems) : ignoreItems;
}

function isIgnored(ve: VisualElement, ignored: Set<Uid>): boolean {
  return ignored.has(ve.displayItem.id) || (ve.linkItemMaybe != null && ignored.has(ve.linkItemMaybe.id));
}

/** A row icon targets the container itself, even when there are no visible children to insert between.
 * Calendar entries are also line items, but dropping there chooses a date. */
export function rowContainerIconTarget(
  hitInfo: HitInfo,
  ignoreItems: Array<Uid> | Set<Uid> = [],
): VisualElement | null {
  if (!(hitInfo.hitboxType & HitboxFlags.OpenPopup) || (hitInfo.hitboxType & HitboxFlags.Attach)) { return null; }
  const ve = hitInfo.overVes?.get();
  if (!ve || !(ve.flags & VisualElementFlags.LineItem) || !isContainer(ve.displayItem)) { return null; }
  if (isIgnored(ve, ignoreSetFrom(ignoreItems)) || (!hitInfo.intoAnswers && isAnswerOrInAnswer(ve.displayItem))) {
    return null;
  }
  if (ve.flags & VisualElementFlags.InsideTable) { return ve; }
  const parent = ve.parentPath && VesCache.current.readNode(ve.parentPath);
  if (!parent || !isPage(parent.displayItem)) { return null; }
  const layout = parent.linkItemMaybe?.overrideArrangeAlgorithm ?? asPageItem(parent.displayItem).arrangeAlgorithm;
  return layout == ArrangeAlgorithm.List ? ve : null;
}

export function resolveInternalMoveTarget(
  hitInfo: HitInfo,
  ignoreItems: Array<Uid> | Set<Uid> = [],
): ResolvedInternalMoveTarget {
  const iconTarget = rowContainerIconTarget(hitInfo, ignoreItems);
  const hoverContainerVe = iconTarget ?? HitInfoFns.getOverContainerVe(hitInfo, ignoreItems);
  const positioningPageVe = resolveMoveTargetPageVe(iconTarget ?? hitInfo.overPositionableVe ?? hoverContainerVe);
  const displayedInTransientUi = isDisplayedInTransientSearchUi(hoverContainerVe);
  const backedByPersistentContainer =
    displayedInTransientUi &&
    isContainer(hoverContainerVe.displayItem) &&
    !isQuerySearchResultsPage(hoverContainerVe.displayItem);
  const resolvedParentId =
    isContainer(hoverContainerVe.displayItem) &&
      !isQuerySearchResultsPage(hoverContainerVe.displayItem)
      ? hoverContainerVe.displayItem.id
      : null;

  return {
    onRowIcon: iconTarget != null,
    hoverContainerVe,
    hoverContainerPath: VeFns.veToPath(hoverContainerVe),
    positioningPageVe,
    positioningPagePath: VeFns.veToPath(positioningPageVe),
    resolvedParentId,
    displayedInTransientUi,
    backedByPersistentContainer,
    validity:
      resolvedParentId != null
        ? "valid"
        : displayedInTransientUi
          ? "transient-ui"
          : "unsupported",
  };
}

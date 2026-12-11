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

import { isAnswerOrInAnswer } from "../items/work-item";
import { itemCanEdit, itemCanEditChildren, itemCanMove } from "../items/base/capabilities-item";
import { asContainerItem, isContainer } from "../items/base/container-item";
import { itemCanAcceptManualChildren } from "../items/base/flags-item";
import type { Item } from "../items/base/item";
import { GroupFns } from "../items/base/group-item";
import { isDivider } from "../items/divider-item";
import { asNoteItem, isNote, type NoteItem } from "../items/note-item";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { VeFns, type VisualElement } from "../layout/visual-element";
import { itemState } from "../store/ItemState";
import type { StoreContextModel } from "../store/StoreProvider";

/** Owned by the signed in user, saved on this server, and editable: the server accepts new children and changes. */
/** Whether this client may change the item: its own, stored here, editable, and not an answer or in one (read-only). */
export function locallyEditable(store: StoreContextModel, item: Item | null, allowsEdit = itemCanEdit): item is Item {
  return item != null && item.origin == null && item.clientOnly !== true &&
    item.ownerId == store.user.getUserMaybe()?.userId && allowsEdit(item) && !isAnswerOrInAnswer(item);
}

export function structuralTextContainerIsEditable(store: StoreContextModel, containerVe: VisualElement): boolean {
  const container = itemState.get(containerVe.displayItem.id);
  return locallyEditable(store, container, itemCanEditChildren) && isContainer(container) &&
    itemCanEditChildren(containerVe.displayItem) && containerVe.actualLinkItemMaybe == null &&
    itemCanAcceptManualChildren(container);
}

/**
 * A child of the container that structural text edits may remove or change: owned, saved here, not a link, not grouped,
 * and a direct child of this container in the model as well as the layout.
 */
function structuralBlockItem(
  store: StoreContextModel,
  blockVe: VisualElement | null | undefined,
  containerVe: VisualElement,
): Item | null {
  if (blockVe == null || !structuralTextContainerIsEditable(store, containerVe)) { return null; }
  const item = itemState.get(blockVe.displayItem.id);
  if (!locallyEditable(store, item) || !itemCanMove(item) ||
      !itemCanEdit(blockVe.displayItem) || !itemCanMove(blockVe.displayItem) ||
      blockVe.actualLinkItemMaybe != null || VeFns.treeItem(blockVe).id != item.id ||
      VeFns.parentPath(VeFns.veToPath(blockVe)) != VeFns.veToPath(containerVe) ||
      item.parentId != containerVe.displayItem.id || item.relationshipToParent != RelationshipToParent.Child ||
      GroupFns.effectiveGroupId(item) != null) {
    return null;
  }
  const container = asContainerItem(itemState.get(containerVe.displayItem.id)!);
  return container.computed_children.includes(item.id) ? item : null;
}

/** Structural text edits may only consume real, owned notes in this container.
 * Editing the text of other items remains independent of this restriction.
 */
export function structuralTextNote(
  store: StoreContextModel,
  noteVe: VisualElement | null | undefined,
  containerVe: VisualElement,
): NoteItem | null {
  const item = structuralBlockItem(store, noteVe, containerVe);
  if (item == null || !isNote(item)) { return null; }
  const note = asNoteItem(item);
  return note.computed_attachments.length == 0 ? note : null;
}

/** A divider in this container that Backspace or Delete beside it may remove, as a text editor removes a rule. */
export function structuralDivider(
  store: StoreContextModel,
  dividerVe: VisualElement | null | undefined,
  containerVe: VisualElement,
): Item | null {
  const item = structuralBlockItem(store, dividerVe, containerVe);
  return item != null && isDivider(item) ? item : null;
}

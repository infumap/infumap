/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { itemCanEdit } from "../items/base/capabilities-item";
import { ItemFns } from "../items/base/item-polymorphism";
import { NoteFns } from "../items/note-item";
import { isLink } from "../items/link-item";
import { answerHolderMaybe, asWorkItem, WorkItem } from "../items/work-item";
import { detachWorkItemResult } from "../items/work-actions";
import { arrangeNow } from "../layout/arrange";
import { VesCache } from "../layout/ves-cache";
import { VeFns, VisualElement, VisualElementPath } from "../layout/visual-element";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { DetachOfferGesture } from "../store/StoreProvider_Overlay";
import { Vector } from "../util/geometry";
import { VisualElementSignal } from "../util/signals";
import { documentNoteBodyClick } from "./document_note_hit";
import { HitInfo, HitInfoFns } from "./hit";
import { CursorEventState } from "./state";


/*
 * Answers are read-only (isAnswerOrInAnswer): only a run of the work item, or replacing the work item with its answer
 * (Detach), changes one. A gesture that would change one is offered Detach instead of doing nothing, and once the
 * work item is replaced, the gesture is carried on with what replaced it, as if it had been made on that. So the user
 * says yes once, and isn't then left to do it again.
 *
 * Carrying on can't hold on to visual elements or paths from before: Detach gives the answer the work item's id, so
 * the answer's visual element is replaced by one with a different veid ({work, null} for {answer, work}), and what's
 * in it is drawn under that. A gesture made at a point is made again at that point; one made on the focused item is
 * made again on the replacement (replacementPathMaybe).
 */


/** The visual element of the answer `ve` is, or is in, if it's either. */
export function answerVeMaybe(ve: VisualElement): VisualElement | null {
  let current: VisualElement | null = ve;
  // Bounded, as a guard against a cycle.
  for (let depth = 0; current != null && depth < 1000; depth++) {
    if (answerHolderMaybe(current.displayItem) != null) { return current; }
    current = current.parentPath ? VesCache.current.readNode(current.parentPath) ?? null : null;
  }
  return null;
}

/**
 * Offers to replace the answer's work item with it. If it is, `carryOn` is called once the replacement is arranged;
 * if it's declined, or the server refuses (it says why), `onCancel` is. `beforeDetach` is called once it's accepted,
 * before anything changes: what's drawn for the answer is still drawn until the replacement is arranged, and mustn't
 * then rely on the answer, which Detach removes.
 */
export function offerDetach(
  store: StoreContextModel,
  answerVe: VisualElement,
  gesture: DetachOfferGesture,
  carryOn: () => void,
  onCancel: () => void = () => {},
  beforeDetach: () => void = () => {},
): void {
  const work = answerHolderMaybe(answerVe.displayItem);
  if (work == null) { onCancel(); return; }
  const previous = store.overlay.detachOfferInfo.get();
  if (previous != null) { previous.cancel(); }

  let settled = false;
  const settle = (): boolean => {
    if (settled) { return false; }
    settled = true;
    store.overlay.detachOfferInfo.set(null);
    return true;
  };
  store.overlay.detachOfferInfo.set({
    workId: work.id,
    gesture,
    answerBoundsPx: VeFns.veBoundsRelativeToDesktopPx(store, answerVe),
    accept: () => {
      if (!settle()) { return; }
      beforeDetach();
      void detachThen(store, work, carryOn, onCancel);
    },
    cancel: () => { if (settle()) { onCancel(); } },
  });
}

async function detachThen(store: StoreContextModel, work: WorkItem, carryOn: () => void, onCancel: () => void): Promise<void> {
  // The work item as it is now: container sync may have replaced the object the offer was made with.
  const current = itemState.get(work.id);
  if (current == null || !(await detachWorkItemResult(store, asWorkItem(current)))) {
    onCancel();
    return;
  }
  arrangeNow(store, "detach-offer-accepted");
  carryOn();
}

/**
 * The path of what replaces the answer drawn at `answerVe` after Detach: the answer, with the work item's id, drawn
 * through the same link if it was drawn through one. In a composite, a composite answer's notes go in its place, and
 * the first takes the work item's id, so this is that note's. Null if it isn't drawn there (a popup of the answer
 * shows the work item, which Detach deletes).
 */
export function replacementPathMaybe(answerVe: VisualElement, workId: string): VisualElementPath | null {
  if (answerVe.parentPath == null) { return null; }
  const linkIdMaybe = answerVe.linkItemMaybe != null && isLink(answerVe.linkItemMaybe) ? answerVe.linkItemMaybe.id : null;
  const path = VeFns.addVeidToPath({ itemId: workId, linkIdMaybe }, answerVe.parentPath);
  return VesCache.current.readNode(path) != null ? path : null;
}

/**
 * A gesture at a point that would change the answer there, as a click or a long hold that edits: offered Detach, then
 * made again at that point, with the pointer put back there (the offer was clicked elsewhere, and a caret is placed
 * from the pointer).
 */
export function offerDetachToEditAt(
  store: StoreContextModel,
  answerVe: VisualElement,
  clientPx: Vector,
  edit: (hitVes: VisualElementSignal, hit: HitInfo) => void,
): void {
  offerDetach(store, answerVe, "edit", () => {
    CursorEventState.setFromClientPx(clientPx.x, clientPx.y);
    const hit = HitInfoFns.hit(store, CursorEventState.getLatestDesktopPx(store), [], false);
    edit(HitInfoFns.getHitVes(hit), hit);
  });
}

/**
 * A click that would edit the answer at a point: as a click on what replaces it there. A note in a document page is
 * edited from the press on it, not the click (mouse_down.ts), so that's what's made again there.
 */
export function offerDetachToClickAt(store: StoreContextModel, answerVe: VisualElement, clientPx: Vector): void {
  offerDetachToEditAt(store, answerVe, clientPx, (hitVes, hit) => {
    const hitVe = hitVes.get();
    if (itemCanEdit(VeFns.treeItem(hitVe)) && documentNoteBodyClick(hitVe, hit)) {
      NoteFns.handleClick(hitVe, store, true);
      return;
    }
    ItemFns.handleClick(hitVes, hit.overElementMeta, hit.hitboxType, store);
  });
}

/** An edit of the focused answer (F2): as one of what replaces it, focused. */
export function offerDetachToEditFocused(
  store: StoreContextModel,
  answerVe: VisualElement,
  edit: (replacementVe: VisualElement) => void,
): void {
  const work = answerHolderMaybe(answerVe.displayItem);
  if (work == null) { return; }
  offerDetach(store, answerVe, "edit", () => {
    const path = replacementPathMaybe(answerVe, work.id);
    if (path == null) { return; }
    store.history.setFocus(path);
    arrangeNow(store, "detach-offer-focus-replacement");
    const ve = VesCache.current.readNode(path);
    if (ve != null) { edit(ve); }
  });
}

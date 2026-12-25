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

import { isComposite } from "../../items/composite-item";
import { ArrangeAlgorithm, asPageItem, isPage } from "../../items/page-item";
import { searchResultPopup } from "../../items/search-results";
import { isQueryItem } from "../../items/query-item";
import { isTable } from "../../items/table-item";
import { isVirtualTextDocumentPage } from "../../items/text-document";
import { isText } from "../../items/text-item";
import { isContainer } from "../../items/base/container-item";
import { HitboxFlags, HitboxFns, HitboxMeta } from "../../layout/hitbox";
import { getDockScrollYPx } from "../../layout/arrange/dock";
import { VesCache } from "../../layout/ves-cache";
import { VisualElement, VisualElementFlags, VeFns, isTableView, listPageBandScrollYPx } from "../../layout/visual-element";
import { StoreContextModel } from "../../store/StoreProvider";
import { Vector, getBoundingBoxTopLeft, isInside, vectorAdd, vectorSubtract } from "../../util/geometry";
import { assert, panic } from "../../util/lang";
import { VisualElementSignal } from "../../util/signals";
import { Uid } from "../../util/uid";
import { readOnlyDocumentNoteBodyClick } from "../document_note_hit";
import { HitboxScanOptions, HitInfo, RootInfo } from "./types";
import { HitBuilder, finalize } from "./builder";
import { answerHolderMaybe, isAnswerOrInAnswer } from "../../items/work-item";
import { HitHandlers } from "./handlers";
import { findAttachmentHit, findTableRowAttachmentHit, isIgnored, isInsideBoundsOrAllowedHitbox, scanHitboxes, toChildBoundsLocalFromViewport, toInnerAttachmentLocalInComposite } from "./utils";

export type { HitInfo } from "./types";

export const HitInfoFns = {
  getHitVe: (hitInfo: HitInfo): VisualElement => {
    if (hitInfo.overVes) { return hitInfo.overVes.get(); }
    return hitInfo.rootVes.get();
  },
  getHitVes: (hitInfo: HitInfo): VisualElementSignal => {
    if (hitInfo.overVes) { return hitInfo.overVes; }
    return hitInfo.rootVes;
  },
  getOverContainerVe: (hitInfo: HitInfo, ignoreItems: Array<Uid> | Set<Uid> = []): VisualElement => {
    return overContainerVe(hitInfo, ignoreItems);
  },
  getContainerImmediatelyUnderOverVe: (hitInfo: HitInfo): VisualElement => {
    if (hitInfo.subSubRootVe) { return outsideAnswers(hitInfo.subSubRootVe); }
    if (hitInfo.subRootVe) { return outsideAnswers(hitInfo.subRootVe); }
    return outsideAnswers(hitInfo.rootVes.get());
  },
  getCompositeContainerVe: (hitInfo: HitInfo): VisualElement | null => compositeContainerVe(hitInfo),
  getTableContainerVe: (hitInfo: HitInfo): VisualElement | null => tableContainerVe(hitInfo),
  isOverTableInComposite: (hitInfo: HitInfo): boolean => {
    return (HitInfoFns.getTableContainerVe(hitInfo) != null) && (HitInfoFns.getCompositeContainerVe(hitInfo) != null);
  },
  toDebugString: (hitInfo: HitInfo): string => {
    let result = "";
    if (hitInfo.overVes == null) {
      result += "overVes: null\n";
    } else {
      const overVe = hitInfo.overVes.get();
      result += `overVes: [${overVe.displayItem.id}] [x: ${overVe.boundsPx.x}, y: ${overVe.boundsPx.y}, w: ${overVe.boundsPx.w}, h: ${overVe.boundsPx.h}]\n`;
    }
    result += `rootVe: (${hitInfo.rootVes.get().displayItem.id})\n`;
    const subRootVe = hitInfo.subRootVe;
    result += `subRootVe: ${subRootVe ? subRootVe.displayItem.id : "null"}\n`;
    const subSubRootVe = hitInfo.subSubRootVe;
    result += `subSubRootVe: ${subSubRootVe ? subSubRootVe.displayItem.id : "null"}\n`;
    const parentRootVe = hitInfo.parentRootVe;
    result += `parentRootVe: ${parentRootVe ? parentRootVe.displayItem.id : "null"}\n`;
    result += "hitboxType: " + HitboxFns.hitboxFlagsToString(hitInfo.hitboxType) + "\n";
    result += "compositeHitboxType: " + HitboxFns.hitboxFlagsToString(hitInfo.compositeHitboxTypeMaybe) + "\n";
    if (!hitInfo.overElementMeta) { result += "overElementMeta: null\n"; }
    result += "debugCreatedAt: " + hitInfo.debugCreatedAt + "\n";
    return result;
  },
  // Pointer interactions ignore regions whose only purpose is accepting a drop.
  // Composite / document move-out handles are hidden while text editing, so they are not hit by default then.
  hit: (store: StoreContextModel, posOnDesktopPx: Vector, ignoreItems: Array<Uid>, canHitEmbeddedInteractive: boolean, allowOutsideBoundsHitboxes: boolean = true, allowCopyMove: boolean = false, excludeCompositeMoveOut: boolean = store.overlay.textEditInfo() != null): HitInfo => {
    const ignoreSet = new Set<Uid>(ignoreItems);
    return getHitInfo(store, posOnDesktopPx, ignoreSet, canHitEmbeddedInteractive, allowOutsideBoundsHitboxes, allowCopyMove, false, excludeCompositeMoveOut);
  },
  /**
   * `intoAnswers`: for an item being moved, which can be dropped into an answer once its work item is replaced by it
   * (see HitInfo.intoAnswers). Files dropped from outside aren't offered that.
   */
  hitForDrop: (store: StoreContextModel, posOnDesktopPx: Vector, ignoreItems: Array<Uid>, canHitEmbeddedInteractive: boolean, allowOutsideBoundsHitboxes: boolean = true, intoAnswers: boolean = false): HitInfo => {
    const ignoreSet = new Set<Uid>(ignoreItems);
    return getHitInfo(store, posOnDesktopPx, ignoreSet, canHitEmbeddedInteractive, allowOutsideBoundsHitboxes, false, true, false, intoAnswers);
  },
  /**
   * Whether the position is over an attachment of a page whose title is shown in the toolbar. These are rendered
   * above the toolbar, so take precedence over it.
   */
  isOverTopTitledPageAttachment: (store: StoreContextModel, posOnDesktopPx: Vector): boolean => {
    return hitTopTitledPageAttachmentMaybe(store, posOnDesktopPx, new Set<Uid>(), {}) != null;
  },
};

/**
 * Each candidate is taken out of any answer it's in (see outsideAnswers) before it's checked against ignoreItems, so
 * a hit on an answer inside an item being moved isn't the moved item itself as the drop target. A hit that may go into
 * answers (HitInfo.intoAnswers) keeps the candidate, but not when what holds its answer is ignored.
 */
function overContainerVe(hitInfo: HitInfo, ignoreItems: Array<Uid> | Set<Uid>): VisualElement {
  const ignoredSet: Set<Uid> = Array.isArray(ignoreItems) ? new Set(ignoreItems) : ignoreItems;
  const usable = (ve: VisualElement | null | undefined): VisualElement | null => {
    if (ve == null) { return null; }
    const outside = outsideAnswers(ve);
    if (isIgnored(outside.displayItem.id, ignoredSet)) { return null; }
    if (!hitInfo.intoAnswers) { return outside; }
    return isIgnored(ve.displayItem.id, ignoredSet) ? null : ve;
  };
  const leaveAnswers = (ve: VisualElement): VisualElement => hitInfo.intoAnswers ? ve : outsideAnswers(ve);
  if (hitInfo.overVes) {
    // Prefer the nearest container ancestor of the directly-over element
    // so drops target containers instead of leaf items (important in dock).
    let candidate = leaveAnswers(hitInfo.overVes.get());
    while (candidate && (!isContainer(candidate.displayItem) || (candidate.flags & VisualElementFlags.LineItem))) {
      if (!candidate.parentPath) { break; }
      const parent = VesCache.current.readNode(candidate.parentPath)!;
      candidate = parent;
    }
    const found = usable(candidate);
    if (found) { return found; }
    if (isTable(hitInfo.subRootVe?.displayItem as any)) {
      if (hitInfo.hitboxType & HitboxFlags.Click) {
        const table = usable(hitInfo.subRootVe);
        if (table) { return table; }
      }
    }
    const over = usable(hitInfo.overVes.get());
    if (over) { return over; }
  }
  return usable(hitInfo.subSubRootVe) ?? usable(hitInfo.subRootVe) ?? leaveAnswers(hitInfo.rootVes.get());
}

/**
 * The candidates for the composite or table a hit is in, nearest first, leaving out answers, which take nothing in,
 * unless the hit may go into them (HitInfo.intoAnswers).
 */
function containerCandidates(hitInfo: HitInfo, includeRoot: boolean): Array<VisualElement> {
  const candidates = [hitInfo.overVes?.get(), hitInfo.subSubRootVe, hitInfo.subRootVe, includeRoot ? hitInfo.rootVes.get() : null];
  return candidates.filter((ve): ve is VisualElement =>
    ve != null && (hitInfo.intoAnswers === true || !isAnswerOrInAnswer(ve.displayItem)));
}

function compositeContainerVe(hitInfo: HitInfo): VisualElement | null {
  return containerCandidates(hitInfo, false).find(ve => isComposite(ve.displayItem)) ?? null;
}

function tableContainerVe(hitInfo: HitInfo): VisualElement | null {
  return containerCandidates(hitInfo, true).find(ve => isTableView(ve)) ?? null;
}

/**
 * The nearest of ve and the visual elements it's in that isn't an answer or in one. Nothing is put into an answer, so
 * one is never a container to drop or create into: what's over one goes where its work item is.
 */
function outsideAnswers(ve: VisualElement): VisualElement {
  let current = ve;
  while (isAnswerOrInAnswer(current.displayItem) && current.parentPath) {
    const parent = VesCache.current.readNode(current.parentPath);
    if (parent == null) { break; }
    current = parent;
  }
  return current;
}

/**
 * What hitboxes on an answer do: act on its work item, which it stands for, or only view it. A table answer's column
 * menu is kept too: what it changes is offered after Detach (TableColumnContextMenu).
 */
const ANSWER_HITBOX_FLAGS =
  HitboxFlags.Click | HitboxFlags.Move | HitboxFlags.Resize | HitboxFlags.WidthResize | HitboxFlags.VerticalResize |
  HitboxFlags.OpenPopup | HitboxFlags.Expand | HitboxFlags.TriangleLinkSettings | HitboxFlags.ShowPointer |
  HitboxFlags.TableColumnContextMenu | HitboxFlags.TableFieldHeading;

/**
 * A drop hit that may go into answers (HitInfo.intoAnswers) is the hit as if answers were like any other item, but for
 * the answer's own AttachComposite: that would put its work item in a new composite, which the drop code would judge
 * from the answer (a work item's child) rather than from the work item.
 */
function answerDropHit(hit: HitInfo): HitInfo {
  const overVe = hit.overVes?.get();
  const onAnswer = overVe != null && answerHolderMaybe(overVe.displayItem) != null;
  return { ...hit, intoAnswers: true, hitboxType: onAnswer ? hit.hitboxType & ~HitboxFlags.AttachComposite : hit.hitboxType };
}

/**
 * An answer is read-only (see isAnswerOrInAnswer) and drawn in its work item's place, so it's hit as a whole, as the
 * work item: a click selects the work item, a drag moves it, and nothing in the answer can be edited, dragged out or
 * added to. This is the one place that decides it, for every gesture that starts from a hit (mouse, and the keyboard
 * and paste handling, which act on what a click focused), rather than each item component and gesture.
 * - A hit on the answer keeps only the hitboxes that act on the work item or view the answer.
 * - A hit on anything in it is a hit on the answer where nothing is drawn in it: a click, the corner triangle (which
 *   something in the answer may be drawn under), and the move that the answer's own hitboxes give there (all of it on a spatial page, only the grip in a document or composite), with
 *   the hitbox of the composite it's in, if it is, as for any item in one (so a drag there moves the composite).
 */
function answerHitAsAWhole(store: StoreContextModel, posOnDesktopPx: Vector, hit: HitInfo, includeDropTargets: boolean): HitInfo {
  if (hit.overVes == null) { return hit; }
  const overVe = hit.overVes.get();
  if (!isAnswerOrInAnswer(overVe.displayItem)) { return hit; }
  // An opened text result inherits the work item as its parent, but its paragraphs are drawn in a separate
  // document. Keep their body clicks for selection without exposing drag handles or drop targets.
  if (!includeDropTargets && isVirtualTextDocumentPage(overVe.displayItem.parentId) && readOnlyDocumentNoteBodyClick(overVe, hit)) {
    return hit;
  }
  if (answerHolderMaybe(overVe.displayItem) != null) {
    // Keep the selected column when the menu offers to detach the table.
    const keepMeta = hit.overElementMeta?.compositeMoveOut ||
      (hit.hitboxType & (HitboxFlags.TableColumnContextMenu | HitboxFlags.TableFieldHeading));
    // A compact Text attachment has only an OpenAttachment hitbox for reading the document.
    const allowed = isText(overVe.displayItem) ? ANSWER_HITBOX_FLAGS | HitboxFlags.OpenAttachment : ANSWER_HITBOX_FLAGS;
    return { ...hit, hitboxType: hit.hitboxType & allowed, overElementMeta: keepMeta ? hit.overElementMeta : null };
  }
  let answerVes = hit.overVes;
  while (answerHolderMaybe(answerVes.get().displayItem) == null) {
    const parentPath = answerVes.get().parentPath;
    const parentVes = parentPath ? VesCache.current.getNode(parentPath) : undefined;
    // Not drawn as an answer here (shouldn't happen): hit as nothing, rather than as what's in it.
    if (parentVes == null) { return { ...hit, hitboxType: HitboxFlags.None, overElementMeta: null }; }
    answerVes = parentVes;
  }
  const answerVe = answerVes.get();
  const hitboxesAt = (ve: VisualElement) => {
    const boundsPx = VeFns.veBoundsRelativeToDesktopPx(store, ve);
    return scanHitboxes(ve, { x: posOnDesktopPx.x - boundsPx.x, y: posOnDesktopPx.y - boundsPx.y });
  };
  const own = hitboxesAt(answerVe);
  const answerParentVe = answerVe.parentPath ? VesCache.current.readNode(answerVe.parentPath) : null;
  const compositeHitboxType = answerParentVe != null && isComposite(answerParentVe.displayItem)
    ? hitboxesAt(answerParentVe).flags
    : HitboxFlags.None;
  return finalize(
    HitboxFlags.Click | (own.flags & (HitboxFlags.Move | HitboxFlags.TriangleLinkSettings)), compositeHitboxType, hit.parentRootVe, hit.rootVes, answerVes,
    own.meta?.compositeMoveOut ? own.meta : null, { x: 0, y: 0 }, false, "answer-as-a-whole (" + hit.debugCreatedAt + ")");
}

function parentVe(ve: VisualElement): VisualElement {
  return VesCache.current.readNode(ve.parentPath!)!;
}

function isListPageVe(ve: VisualElement): boolean {
  if (!isPage(ve.displayItem)) { return false; }
  return (ve.linkItemMaybe?.overrideArrangeAlgorithm ?? asPageItem(ve.displayItem).arrangeAlgorithm) == ArrangeAlgorithm.List;
}

function isCalendarMiniPageVe(ve: VisualElement): boolean {
  if (!isPage(ve.displayItem)) { return false; }
  const arrangeAlgorithm = ve.linkItemMaybe?.overrideArrangeAlgorithm ?? asPageItem(ve.displayItem).arrangeAlgorithm;
  return arrangeAlgorithm == ArrangeAlgorithm.Calendar &&
    ve.calendarMiniDayLayouts.length > 0 &&
    !!(ve.flags & VisualElementFlags.ShowChildren);
}

function hasPopupAncestor(ve: VisualElement): boolean {
  let parentPath = ve.parentPath;
  while (parentPath != null) {
    const parent = VesCache.current.readNode(parentPath);
    if (!parent) { return false; }
    if (parent.flags & VisualElementFlags.Popup) { return true; }
    parentPath = parent.parentPath;
  }
  return false;
}

function selectedPopupListRootHitboxType(rootVe: VisualElement, hitboxType: HitboxFlags): HitboxFlags {
  if (!(rootVe.flags & VisualElementFlags.ListPageRoot) || !hasPopupAncestor(rootVe)) {
    return hitboxType;
  }

  return (hitboxType & ~(HitboxFlags.OpenPopup | HitboxFlags.ShowPointer)) as HitboxFlags;
}

function pageContentScrollOffsetPx(store: StoreContextModel, pageVe: VisualElement): Vector {
  if (!isPage(pageVe.displayItem) || !pageVe.viewportBoundsPx || !pageVe.childAreaBoundsPx) {
    return { x: 0, y: 0 };
  }
  if (pageVe.tableBodyViewportBoundsPx != null) { return { x: 0, y: 0 }; }

  const pageVeid = (pageVe.flags & VisualElementFlags.Popup)
    ? store.history.currentPopupSpec()?.actualVeid ?? VeFns.actualVeidFromVe(pageVe)
    : VeFns.actualVeidFromVe(pageVe);
  const scrollableWidthPx = Math.max(0, pageVe.childAreaBoundsPx.w - pageVe.viewportBoundsPx.w);
  const scrollableHeightPx = Math.max(0, pageVe.childAreaBoundsPx.h - pageVe.viewportBoundsPx.h);
  return {
    x: scrollableWidthPx * store.perItem.getPageScrollXProp(pageVeid),
    y: scrollableHeightPx * store.perItem.getPageScrollYProp(pageVeid),
  };
}

function documentContentLeftPx(pageVe: VisualElement): number {
  if (!isPage(pageVe.displayItem) ||
    asPageItem(pageVe.displayItem).arrangeAlgorithm != ArrangeAlgorithm.Document ||
    !pageVe.viewportBoundsPx ||
    !pageVe.childAreaBoundsPx) {
    return 0;
  }
  return Math.max((pageVe.viewportBoundsPx.w - pageVe.childAreaBoundsPx.w) / 2, 0);
}

function listPageLineItemHitPosPx(
  store: StoreContextModel,
  rootVe: VisualElement,
  childVe: VisualElement,
  posRelativeToRootVeViewportPx: Vector,
): Vector {
  if (!(childVe.flags & VisualElementFlags.LineItem) ||
    (rootVe.flags & VisualElementFlags.IsDock) ||
    !isListPageVe(rootVe) ||
    !rootVe.listChildAreaBoundsPx ||
    !rootVe.listViewportBoundsPx ||
    !rootVe.viewportBoundsPx) {
    return posRelativeToRootVeViewportPx;
  }

  if (childVe.listPageRowBand == "top") {
    return {
      x: posRelativeToRootVeViewportPx.x,
      y: posRelativeToRootVeViewportPx.y + listPageBandScrollYPx(store, rootVe, "top"),
    };
  }
  if (childVe.listPageRowBand == "bottom") {
    return {
      x: posRelativeToRootVeViewportPx.x,
      y: posRelativeToRootVeViewportPx.y - (rootVe.viewportBoundsPx.h - rootVe.listPagePinnedBottomHeightPx) +
        listPageBandScrollYPx(store, rootVe, "bottom"),
    };
  }

  const pageVeid = rootVe.flags & VisualElementFlags.Popup
    ? store.history.currentPopupSpec()?.actualVeid ?? VeFns.actualVeidFromVe(rootVe)
    : VeFns.actualVeidFromVe(rootVe);
  const scrollYPx =
    Math.max(0, rootVe.listChildAreaBoundsPx.h - rootVe.listViewportBoundsPx.h) *
    store.perItem.getPageScrollYProp(pageVeid);
  return {
    x: posRelativeToRootVeViewportPx.x,
    y: posRelativeToRootVeViewportPx.y - rootVe.listPagePinnedTopHeightPx + scrollYPx,
  };
}

/**
 * Whether a list page line item is scrolled out of its band at the position, so is hidden (by another band, or beyond
 * the page) and must not be hit.
 */
function listPageLineItemIsClippedAt(
  rootVe: VisualElement,
  childVe: VisualElement,
  posRelativeToRootVeViewportPx: Vector,
): boolean {
  if (!(childVe.flags & VisualElementFlags.LineItem) ||
    (rootVe.flags & VisualElementFlags.IsDock) ||
    !isListPageVe(rootVe) ||
    !rootVe.viewportBoundsPx) {
    return false;
  }
  const y = posRelativeToRootVeViewportPx.y;
  const bottomBandTopPx = rootVe.viewportBoundsPx.h - rootVe.listPagePinnedBottomHeightPx;
  if (childVe.listPageRowBand == "top") { return y >= rootVe.listPagePinnedTopHeightPx; }
  if (childVe.listPageRowBand == "bottom") { return y < bottomBandTopPx; }
  return y < rootVe.listPagePinnedTopHeightPx || y >= bottomBandTopPx;
}

function popupListTitleTargetPathMaybe(rootVe: VisualElement, titleLocalPos: Vector): string | null {
  if (!isListPageVe(rootVe) || !rootVe.listViewportBoundsPx) { return null; }
  const headerHeightPx = rootVe.boundsPx.h - (rootVe.viewportBoundsPx?.h ?? rootVe.boundsPx.h);
  if (headerHeightPx <= 0 || titleLocalPos.y < 0 || titleLocalPos.y >= headerHeightPx) { return null; }

  const rootPath = VeFns.veToPath(rootVe);
  let currentLeftPx = 0;
  let currentWidthPx = rootVe.listViewportBoundsPx.w;
  if (titleLocalPos.x >= currentLeftPx && titleLocalPos.x < currentLeftPx + currentWidthPx) {
    return rootPath;
  }

  currentLeftPx += currentWidthPx;
  let currentVes = VesCache.render.getSelected(rootPath)();
  while (currentVes != null) {
    const selectedVe = currentVes.get();
    if (!isPage(selectedVe.displayItem) || !selectedVe.viewportBoundsPx) { return null; }

    const selectedPath = VeFns.veToPath(selectedVe);
    if (isListPageVe(selectedVe)) {
      currentWidthPx = selectedVe.listViewportBoundsPx?.w ?? 0;
      if (currentWidthPx <= 0) { return null; }
      if (titleLocalPos.x >= currentLeftPx && titleLocalPos.x < currentLeftPx + currentWidthPx) {
        return selectedPath;
      }
      currentLeftPx += currentWidthPx;
      currentVes = VesCache.render.getSelected(selectedPath)();
      continue;
    }

    if (titleLocalPos.x >= currentLeftPx && titleLocalPos.x <= rootVe.boundsPx.w) {
      return selectedPath;
    }
    return null;
  }

  return null;
}

function returnIfHitAndNotIgnored(rootInfo: RootInfo, ignoreItems: Set<Uid>): HitInfo | null {
  if (rootInfo.hitMaybe) {
    const overVes = rootInfo.hitMaybe.overVes;
    if (overVes == null) { return rootInfo.hitMaybe; }
    if (!isIgnored(overVes.get().displayItem.id, ignoreItems)) { return rootInfo.hitMaybe; }
  }
  return null;
}

/**
 * Clicks on the (editable) title text of a page popup edit the title, but clicking elsewhere on the title bar
 * makes the popup the root page, which is an important and sometimes otherwise hard to reach action. So the
 * edit area is limited to the text, and never more than this proportion of the title bar.
 */
const POPUP_TITLE_EDIT_MAX_WIDTH_PROP = 0.5;

function popupTitleTextIsUnder(titleElement: HTMLElement, clientPos: Vector, titleBounds: DOMRect): boolean {
  const textElement = titleElement.querySelector<HTMLElement>("[data-infumap-popup-title-text]");
  if (!textElement) { return false; }
  if (clientPos.x - titleBounds.left > titleBounds.width * POPUP_TITLE_EDIT_MAX_WIDTH_PROP) { return false; }
  for (const rect of Array.from(textElement.getClientRects())) {
    if (clientPos.x >= rect.left && clientPos.x <= rect.right &&
      clientPos.y >= rect.top && clientPos.y <= rect.bottom) {
      return true;
    }
  }
  return false;
}

function hitRenderedPopupTitleMaybe(
  store: StoreContextModel,
  posOnDesktopPx: Vector,
  canHitEmbeddedInteractive: boolean,
  hitboxOptions: HitboxScanOptions,
): HitInfo | null {
  if (typeof document === "undefined" || store.history.currentPopupSpec() == null) { return null; }
  const clientPos = { x: posOnDesktopPx.x, y: posOnDesktopPx.y + store.topToolbarHeightPx() };
  const titleElement = document.elementFromPoint(clientPos.x, clientPos.y)
    ?.closest<HTMLElement>("[data-infumap-popup-title-path]");
  const popupPath = titleElement?.getAttribute("data-infumap-popup-title-path");
  if (!titleElement || !popupPath) { return null; }
  const popupVes = VesCache.render.getNode(popupPath);
  if (!popupVes) { return null; }
  const popupVe = popupVes.get();
  const titleBounds = titleElement.getBoundingClientRect();
  if (titleBounds.width <= 0 || titleBounds.height <= 0) { return null; }

  // Chrome belongs to the rendered popup, independent of content scroll and
  // ancestor coordinate conversions. Preserve title dragging and pin actions.
  const titlePos = {
    x: (clientPos.x - titleBounds.left) * popupVe.boundsPx.w / titleBounds.width,
    y: (clientPos.y - titleBounds.top) * (popupVe.boundsPx.h - popupVe.viewportBoundsPx!.h) / titleBounds.height,
  };
  const { flags, meta } = scanHitboxes(popupVe, titlePos, undefined, hitboxOptions);
  const isControlHit = !!(flags & (HitboxFlags.AnchorChild | HitboxFlags.AnchorDefault | HitboxFlags.TriangleLinkSettings));
  const titleTargetPath = isControlHit ? null : popupListTitleTargetPathMaybe(popupVe, titlePos);
  // Only the popup's own title text is editable (not nested list page titles), so this implies the root title.
  const popupTitleEdit = !isControlHit && popupTitleTextIsUnder(titleElement, clientPos, titleBounds);
  let effectiveMeta = meta;
  if (titleTargetPath) { effectiveMeta = { ...(effectiveMeta ?? {}), popupTitleTargetPath: titleTargetPath }; }
  // In search the title opens the page. On touch screens the grid has no separate open-page target.
  if (!isControlHit && (!titleTargetPath || titleTargetPath == popupPath) && isPage(popupVe.displayItem) &&
      searchResultPopup(store)?.result.path.at(-1)?.id == popupVe.displayItem.id) {
    effectiveMeta = { ...effectiveMeta, openActualItem: true };
  } else if (popupTitleEdit) {
    effectiveMeta = { ...effectiveMeta, popupTitleEdit: true };
  }
  return new HitBuilder(parentVe(popupVe), popupVes).over(popupVes)
    .hitboxes(flags, HitboxFlags.None)
    .meta(effectiveMeta)
    .pos(titlePos).allowEmbeddedInteractive(canHitEmbeddedInteractive)
    .createdAt("rendered-popup-title").build();
}


export function getHitInfo(
  store: StoreContextModel,
  posOnDesktopPx: Vector,
  ignoreItems: Set<Uid>,
  canHitEmbeddedInteractive: boolean,
  allowOutsideBoundsHitboxes: boolean = true,
  allowCopyMove: boolean = false,
  includeDropTargets: boolean = false,
  excludeCompositeMoveOut: boolean = false,
  intoAnswers: boolean = false,
): HitInfo {
  const hit = getHitInfoInAnswers(
    store, posOnDesktopPx, ignoreItems, canHitEmbeddedInteractive, allowOutsideBoundsHitboxes, allowCopyMove,
    includeDropTargets, excludeCompositeMoveOut);
  return intoAnswers ? answerDropHit(hit) : answerHitAsAWhole(store, posOnDesktopPx, hit, includeDropTargets);
}

/** The hit, as if answers were like any other item. */
function getHitInfoInAnswers(
  store: StoreContextModel,
  posOnDesktopPx: Vector,
  ignoreItems: Set<Uid>,
  canHitEmbeddedInteractive: boolean,
  allowOutsideBoundsHitboxes: boolean,
  allowCopyMove: boolean,
  includeDropTargets: boolean,
  excludeCompositeMoveOut: boolean,
): HitInfo {
  const hitboxOptions: HitboxScanOptions = { allowCopyMove, includeDropTargets, excludeCompositeMoveOut };
  const umbrellaVe: VisualElement = store.umbrellaVisualElement.get();
  assert(VesCache.render.getChildren(VeFns.veToPath(umbrellaVe))().length == 1, "expecting umbrella visual element to have exactly one child");
  // Rendered above everything else, including the toolbar, which they straddle the bottom edge of.
  const topTitledAttachmentHit = hitTopTitledPageAttachmentMaybe(store, posOnDesktopPx, ignoreItems, hitboxOptions);
  if (topTitledAttachmentHit) { return topTitledAttachmentHit; }
  // Desktop coordinates start below the toolbar. Check before adding scroll
  // offsets, which can otherwise turn toolbar positions into hits on hidden items.
  if (posOnDesktopPx.y < 0) {
    const pageVes = VesCache.render.getChildren(VeFns.veToPath(umbrellaVe))()[0];
    // Relative to the page, which starts right of the dock, as in determineTopLevelRoot.
    const posRelativeToPagePx = { x: posOnDesktopPx.x - store.getCurrentDockWidthPx(), y: posOnDesktopPx.y };
    return new HitBuilder(null, pageVes).over(pageVes)
      .pos(posRelativeToPagePx).createdAt("above-desktop").build();
  }
  let rootInfo = determineTopLevelRoot(store, umbrellaVe, posOnDesktopPx, hitboxOptions);
  const popupTitleHit = hitRenderedPopupTitleMaybe(store, posOnDesktopPx, canHitEmbeddedInteractive, hitboxOptions);
  if (popupTitleHit) {
    if (!isIgnored(popupTitleHit.rootVes.get().displayItem.id, ignoreItems)) { return popupTitleHit; }
    // Ignoring the popup for drag positioning exposes its parent, not children
    // hidden beneath the title.
    return new HitBuilder(rootInfo.parentRootVe, rootInfo.rootVes).over(rootInfo.rootVes)
      .pos(rootInfo.posRelativeToRootVeViewportPx).createdAt("ignored-popup-title").build();
  }
  const hitTop = returnIfHitAndNotIgnored(rootInfo, ignoreItems);
  if (hitTop) { return hitTop; }
  type RootResolver = (info: RootInfo) => RootInfo;
  // Non-page popups go first: hitPagePopupRootMaybe scans the parent root's own hitboxes when it doesn't enter a
  // page popup, and those (e.g. calendar month dividers) would otherwise win over a non-page popup above them.
  const resolvers: Array<RootResolver> = [
    (info) => hitNonPagePopupMaybe(store, info, posOnDesktopPx, canHitEmbeddedInteractive, ignoreItems, allowOutsideBoundsHitboxes, hitboxOptions),
    (info) => hitPagePopupRootMaybe(store, info, posOnDesktopPx, canHitEmbeddedInteractive, ignoreItems, hitboxOptions),
    (info) => hitPageSelectedRootMaybe(store, info, posOnDesktopPx, canHitEmbeddedInteractive, ignoreItems, hitboxOptions),
    (info) => hitCalendarMiniRootMaybe(store, info, ignoreItems, canHitEmbeddedInteractive, hitboxOptions),
    (info) => hitEmbeddedRootMaybe(store, info, ignoreItems, canHitEmbeddedInteractive, hitboxOptions),
  ];

  const visitedRootPaths = new Set<string>();
  while (true) {
    const passStartRootPath = VeFns.veToPath(rootInfo.rootVe);
    if (visitedRootPaths.has(passStartRootPath)) { break; }
    visitedRootPaths.add(passStartRootPath);

    let rootChanged = false;
    for (const resolve of resolvers) {
      const previousRootPath = VeFns.veToPath(rootInfo.rootVe);
      rootInfo = resolve(rootInfo);
      const hit = returnIfHitAndNotIgnored(rootInfo, ignoreItems);
      if (hit) { return hit; }
      if (VeFns.veToPath(rootInfo.rootVe) != previousRootPath) {
        rootChanged = true;
      }
    }

    if (!rootChanged) { break; }
  }

  return getHitInfoUnderRoot(store, posOnDesktopPx, ignoreItems, canHitEmbeddedInteractive, rootInfo, allowOutsideBoundsHitboxes, hitboxOptions);
}


function getHitInfoUnderRoot(
  store: StoreContextModel,
  posOnDesktopPx: Vector,
  ignoreItems: Set<Uid>,
  canHitEmbeddedInteractive: boolean,
  rootInfo: RootInfo,
  allowOutsideBoundsHitboxes: boolean,
  hitboxOptions: HitboxScanOptions,
): HitInfo {
  const { parentRootVe, rootVes, rootVe } = rootInfo;
  let { posRelativeToRootVeViewportPx } = rootInfo;
  const rootPageItem = asPageItem(rootVe.displayItem);

  if (isTableView(rootVe) && rootVe.tableBodyViewportBoundsPx && rootVe.tableRowBlockSizePx) {
    const headerHeightPx = rootVe.tableBodyViewportBoundsPx.y - rootVe.viewportBoundsPx!.y;
    const bodyY = posRelativeToRootVeViewportPx.y - headerHeightPx;
    if (posRelativeToRootVeViewportPx.x >= 0 &&
      posRelativeToRootVeViewportPx.x < rootVe.tableBodyViewportBoundsPx.w &&
      bodyY >= 0 && bodyY < rootVe.tableBodyViewportBoundsPx.h) {
      const rowPos = {
        x: posRelativeToRootVeViewportPx.x,
        y: bodyY + store.perItem.getTableScrollYPos(VeFns.veidFromVe(rootVe)) * rootVe.tableRowBlockSizePx.h,
      };
      const rowVes = VesCache.render.getChildren(VeFns.veToPath(rootVe))();
      for (let i = rowVes.length - 1; i >= 0; --i) {
        const rowVe = rowVes[i].get();
        const attachmentHit = findTableRowAttachmentHit(rowVe, rowPos, ignoreItems, hitboxOptions);
        if (attachmentHit) {
          return new HitBuilder(parentRootVe, rootVes)
            .over(attachmentHit.attachmentVes).hitboxes(attachmentHit.flags, HitboxFlags.None)
            .meta(attachmentHit.meta).pos(rowPos).allowEmbeddedInteractive(false)
            .createdAt("table-page-root-attachment").build();
        }
        if (!isInside(rowPos, rowVe.boundsPx) || isIgnored(rowVe.displayItem.id, ignoreItems)) { continue; }
        const { flags, meta } = scanHitboxes(rowVe, rowPos, getBoundingBoxTopLeft(rowVe.boundsPx), hitboxOptions);
        return new HitBuilder(parentRootVe, rootVes)
          .over(rowVes[i]).hitboxes(flags, HitboxFlags.None).meta(meta).pos(rowPos)
          .allowEmbeddedInteractive(false).createdAt("table-page-root-row").build();
      }
    }
    return new HitBuilder(parentRootVe, rootVes).over(rootVes)
      .hitboxes(HitboxFlags.None, HitboxFlags.None).meta(null).pos(posRelativeToRootVeViewportPx)
      .allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("table-page-root-background").build();
  }

  const posRelativeToRootChildAreaPx = (() => {
    if (rootPageItem.arrangeAlgorithm != ArrangeAlgorithm.Document) {
      return posRelativeToRootVeViewportPx;
    }

    return {
      ...posRelativeToRootVeViewportPx,
      x: posRelativeToRootVeViewportPx.x - documentContentLeftPx(rootVe),
    };
  })();

  const rootVeChildren = VesCache.render.getChildren(VeFns.veToPath(rootVe))();
  for (let i = rootVeChildren.length - 1; i >= 0; --i) {
    const hitMaybe = hitChildMaybe(store, posOnDesktopPx, rootVes, parentRootVe, posRelativeToRootChildAreaPx, rootVeChildren[i], ignoreItems, canHitEmbeddedInteractive, allowOutsideBoundsHitboxes, hitboxOptions);
    if (hitMaybe) { return hitMaybe; }
  }
  const selectedVes = VesCache.render.getSelected(VeFns.veToPath(rootVe))();
  if (selectedVes) {
    const hitMaybe = hitChildMaybe(store, posOnDesktopPx, rootVes, parentRootVe, posRelativeToRootChildAreaPx, selectedVes, ignoreItems, canHitEmbeddedInteractive, allowOutsideBoundsHitboxes, hitboxOptions);
    if (hitMaybe) { return hitMaybe; }
  }
  return new HitBuilder(parentRootVe, rootVes).over(rootVes).hitboxes(HitboxFlags.None, HitboxFlags.None).meta(null).pos(posRelativeToRootVeViewportPx).allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("getHitInfoUnderRoot").build();
}


function hitChildMaybe(
  store: StoreContextModel,
  posOnDesktopPx: Vector,
  rootVes: VisualElementSignal,
  parentRootVe: VisualElement | null,
  posRelativeToRootVeViewportPx: Vector,
  childVes: VisualElementSignal,
  ignoreItems: Set<Uid>,
  canHitEmbeddedInteractive: boolean,
  allowOutsideBoundsHitboxes: boolean,
  hitboxOptions: HitboxScanOptions,
): HitInfo | null {
  const childVe = childVes.get();
  if (childVe.flags & VisualElementFlags.IsDock) { return null; }
  if ((rootVes.get().flags & VisualElementFlags.IsDock) && (childVe.flags & VisualElementFlags.IsTrash)) {
    const dockViewportLocalPosPx = {
      x: posRelativeToRootVeViewportPx.x,
      y: posRelativeToRootVeViewportPx.y - getDockScrollYPx(store, rootVes.get()),
    };
    if (!isInside(dockViewportLocalPosPx, childVe.boundsPx)) { return null; }
    const { flags: hitboxType, meta } = scanHitboxes(childVe, dockViewportLocalPosPx, getBoundingBoxTopLeft(childVe.boundsPx), hitboxOptions);
    if (!isIgnored(childVe.displayItem.id, ignoreItems)) {
      return new HitBuilder(parentRootVe, rootVes).over(childVes).hitboxes(hitboxType, HitboxFlags.None).meta(meta).pos(dockViewportLocalPosPx).allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("hitChildMaybe-dock-trash").build();
    }
    return null;
  }
  if (listPageLineItemIsClippedAt(rootVes.get(), childVe, posRelativeToRootVeViewportPx)) { return null; }
  {
    const posRelativeToRootForChildPx = listPageLineItemHitPosPx(store, rootVes.get(), childVe, posRelativeToRootVeViewportPx);

    if (isComposite(childVe.displayItem)) {
      const childVeChildren = VesCache.render.getChildren(VeFns.veToPath(childVe))();
      for (let i = 0; i < childVeChildren.length; ++i) {
        let ve = childVeChildren[i].get();
        const posRelativeToChildElementPx = toInnerAttachmentLocalInComposite(childVe, ve, posRelativeToRootForChildPx);
        const hit = findAttachmentHit(VesCache.render.getAttachments(VeFns.veToPath(ve))(), posRelativeToChildElementPx, ignoreItems, false, hitboxOptions);
        if (hit) {
          const compositeParentVe = childVe;
          const parentOfComposite = parentVe(compositeParentVe);
          return {
            overVes: hit.attachmentVes,
            rootVes,
            subRootVe: compositeParentVe,
            subSubRootVe: parentOfComposite,
            parentRootVe,
            hitboxType: hit.flags,
            compositeHitboxTypeMaybe: HitboxFlags.None,
            overElementMeta: hit.meta,
            overPositionableVe: parentOfComposite,
            overPositionGr: { x: 0, y: 0 },
            debugCreatedAt: "hitChildMaybe1",
          };
        }
      }
    }
    const posRelativeToChildElementPx = toChildBoundsLocalFromViewport(posRelativeToRootForChildPx, childVe);
    const hit = findAttachmentHit(VesCache.render.getAttachments(VeFns.veToPath(childVe))(), posRelativeToChildElementPx, ignoreItems, true, hitboxOptions);
    if (hit) {
      const parent = parentVe(childVe);
      const grandparent = parentVe(parent);
      const childIsInsideCompositeOrDoc = !!(childVe.flags & VisualElementFlags.InsideCompositeOrDoc);
      return {
        overVes: hit.attachmentVes,
        rootVes,
        subRootVe: parent,
        subSubRootVe: childIsInsideCompositeOrDoc ? childVe : null,
        parentRootVe,
        hitboxType: hit.flags,
        compositeHitboxTypeMaybe: HitboxFlags.None,
        overElementMeta: hit.meta,
        overPositionableVe: childIsInsideCompositeOrDoc ? grandparent : parent,
        overPositionGr: { x: 0, y: 0 },
        debugCreatedAt: "hitChildMaybe1",
      };
    }
  }
  {
    const posRelativeToRootForChildPx = listPageLineItemHitPosPx(store, rootVes.get(), childVe, posRelativeToRootVeViewportPx);
    const searchWorkspaceHit = hitSearchWorkspaceMaybe(
      store,
      posOnDesktopPx,
      rootVes,
      parentRootVe,
      posRelativeToRootForChildPx,
      childVes,
      ignoreItems,
      canHitEmbeddedInteractive,
      allowOutsideBoundsHitboxes,
      hitboxOptions,
    );
    if (searchWorkspaceHit) { return searchWorkspaceHit; }
  }
  {
    const posRelativeToRootForChildPx = listPageLineItemHitPosPx(store, rootVes.get(), childVe, posRelativeToRootVeViewportPx);
    const searchWorkspaceChildPageHit = hitSearchWorkspaceChildPageMaybe(
      store,
      posOnDesktopPx,
      rootVes,
      posRelativeToRootForChildPx,
      childVes,
      ignoreItems,
      canHitEmbeddedInteractive,
      allowOutsideBoundsHitboxes,
      hitboxOptions,
    );
    if (searchWorkspaceChildPageHit) { return searchWorkspaceChildPageHit; }
  }
  const posRelativeToRootForChildPx = listPageLineItemHitPosPx(store, rootVes.get(), childVe, posRelativeToRootVeViewportPx);
  if (allowOutsideBoundsHitboxes && isTable(childVe.displayItem) && (childVe.flags & VisualElementFlags.InsideCompositeOrDoc)) {
    const { flags: hitboxType, meta } = scanHitboxes(childVe, posRelativeToRootForChildPx, getBoundingBoxTopLeft(childVe.boundsPx), hitboxOptions);
    if ((hitboxType & HitboxFlags.Move) && meta?.compositeMoveOut && !isIgnored(childVe.displayItem.id, ignoreItems)) {
      return new HitBuilder(parentRootVe, rootVes)
        .over(childVes)
        .hitboxes(hitboxType, HitboxFlags.None)
        .meta(meta)
        .pos(posRelativeToRootForChildPx)
        .allowEmbeddedInteractive(canHitEmbeddedInteractive)
        .createdAt("hitChildMaybe-table-composite-move-out")
        .build();
    }
  }
  if (!isInsideBoundsOrAllowedHitbox(childVe, posRelativeToRootForChildPx, getBoundingBoxTopLeft(childVe.boundsPx), allowOutsideBoundsHitboxes, hitboxOptions)) { return null; }
  const ctx = { store, rootVes, parentRootVe, posRelativeToRootVeViewportPx: posRelativeToRootForChildPx, ignoreItems, posOnDesktopPx, canHitEmbeddedInteractive, allowOutsideBoundsHitboxes, hitboxOptions };
  for (const handler of HitHandlers) {
    if (handler.canHandle(childVe)) {
      const res = handler.handle(childVe, childVes, ctx as any);
      if (res) { return res; }
    }
  }
  const { flags: hitboxType, meta } = scanHitboxes(childVe, posRelativeToRootForChildPx, getBoundingBoxTopLeft(childVe.boundsPx), hitboxOptions);
  if (!isIgnored(childVe.displayItem.id, ignoreItems)) {
    return new HitBuilder(parentRootVe, rootVes).over(childVes).hitboxes(hitboxType, HitboxFlags.None).meta(meta).pos(posRelativeToRootForChildPx).allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("hitChildMaybe").build();
  }
  return null;
}


function hitSearchWorkspaceMaybe(
  store: StoreContextModel,
  posOnDesktopPx: Vector,
  rootVes: VisualElementSignal,
  parentRootVe: VisualElement | null,
  posRelativeToRootVeViewportPx: Vector,
  childVes: VisualElementSignal,
  ignoreItems: Set<Uid>,
  canHitEmbeddedInteractive: boolean,
  allowOutsideBoundsHitboxes: boolean,
  hitboxOptions: HitboxScanOptions,
): HitInfo | null {
  const childVe = childVes.get();
  if (!isQueryItem(childVe.displayItem)) { return null; }
  if (!isInside(posRelativeToRootVeViewportPx, childVe.boundsPx)) { return null; }

  const posRelativeToSearchBoundsPx = vectorSubtract(
    posRelativeToRootVeViewportPx,
    getBoundingBoxTopLeft(childVe.boundsPx),
  );
  const searchChildren = VesCache.render.getChildren(VeFns.veToPath(childVe))();
  for (let i = searchChildren.length - 1; i >= 0; --i) {
    const hitMaybe = hitChildMaybe(
      store,
      posOnDesktopPx,
      childVes,
      rootVes.get(),
      posRelativeToSearchBoundsPx,
      searchChildren[i],
      ignoreItems,
      canHitEmbeddedInteractive,
      allowOutsideBoundsHitboxes,
      hitboxOptions,
    );
    if (hitMaybe) { return hitMaybe; }
  }

  return null;
}


function hitSearchWorkspaceChildPageMaybe(
  store: StoreContextModel,
  posOnDesktopPx: Vector,
  rootVes: VisualElementSignal,
  posRelativeToRootVeViewportPx: Vector,
  childVes: VisualElementSignal,
  ignoreItems: Set<Uid>,
  canHitEmbeddedInteractive: boolean,
  allowOutsideBoundsHitboxes: boolean,
  hitboxOptions: HitboxScanOptions,
): HitInfo | null {
  const childVe = childVes.get();
  if (!(childVe.flags & VisualElementFlags.QueryWorkspaceRoot)) { return null; }
  if (!childVe.viewportBoundsPx || !childVe.childAreaBoundsPx) { return null; }
  if (!isInside(posRelativeToRootVeViewportPx, childVe.boundsPx)) { return null; }

  const scrollOffsetPx = pageContentScrollOffsetPx(store, childVe);
  const viewportTopInsetPx = childVe.boundsPx.h - childVe.viewportBoundsPx.h;
  const posRelativeToChildBoundsPx = vectorSubtract(
    posRelativeToRootVeViewportPx,
    getBoundingBoxTopLeft(childVe.boundsPx),
  );
  const posRelativeToChildAreaPx = {
    x: posRelativeToChildBoundsPx.x + scrollOffsetPx.x - documentContentLeftPx(childVe),
    y: posRelativeToChildBoundsPx.y + scrollOffsetPx.y - viewportTopInsetPx,
  };

  const childChildren = VesCache.render.getChildren(VeFns.veToPath(childVe))();
  for (let i = childChildren.length - 1; i >= 0; --i) {
    const hitMaybe = hitChildMaybe(
      store,
      posOnDesktopPx,
      childVes,
      rootVes.get(),
      posRelativeToChildAreaPx,
      childChildren[i],
      ignoreItems,
      canHitEmbeddedInteractive,
      allowOutsideBoundsHitboxes,
      hitboxOptions,
    );
    if (hitMaybe) { return hitMaybe; }
  }

  const { flags: hitboxType, meta } = scanHitboxes(childVe, vectorSubtract(posRelativeToRootVeViewportPx, getBoundingBoxTopLeft(childVe.boundsPx)), undefined, hitboxOptions);
  if (hitboxType == HitboxFlags.None || isIgnored(childVe.displayItem.id, ignoreItems)) { return null; }

  return new HitBuilder(rootVes.get(), childVes)
    .over(childVes)
    .hitboxes(hitboxType, HitboxFlags.None)
    .meta(meta)
    .pos(posRelativeToChildBoundsPx)
    .allowEmbeddedInteractive(canHitEmbeddedInteractive)
    .createdAt("search-workspace-child-page")
    .build();
}


function determineTopLevelRoot(
  store: StoreContextModel,
  umbrellaVe: VisualElement,
  posOnDesktopPx: Vector,
  hitboxOptions: HitboxScanOptions,
): RootInfo {
  if (VesCache.render.getChildren(VeFns.veToPath(umbrellaVe))().length != 1) { panic("expected umbrellaVisualElement to have a child"); }
  const dockRootMaybe = determineIfDockRoot(store, umbrellaVe, posOnDesktopPx, hitboxOptions);
  if (dockRootMaybe != null) { return dockRootMaybe; }
  let currentPageVes = VesCache.render.getChildren(VeFns.veToPath(umbrellaVe))()[0];
  let currentPageVe = currentPageVes.get();
  const currentPageVeid = store.history.currentPageVeid()!;
  const posRelativeToTopLevelVePx = currentPageVe.tableBodyViewportBoundsPx != null
    ? posOnDesktopPx
    : vectorAdd(posOnDesktopPx, {
      x: store.perItem.getPageScrollXProp(currentPageVeid) * Math.max(0, currentPageVe.childAreaBoundsPx!.w - currentPageVe.boundsPx.w),
      y: store.perItem.getPageScrollYProp(currentPageVeid) * Math.max(0, currentPageVe.childAreaBoundsPx!.h - currentPageVe.boundsPx.h)
    });
  let posRelativeToRootVeBoundsPx = { ...posRelativeToTopLevelVePx };
  const dockWidthPx = store.getCurrentDockWidthPx();
  posRelativeToRootVeBoundsPx.x = posRelativeToRootVeBoundsPx.x - dockWidthPx;
  let posRelativeToRootVeViewportPx = { ...posRelativeToRootVeBoundsPx };
  return ({
    parentRootVe: null,
    rootVes: currentPageVes,
    rootVe: currentPageVe,
    posRelativeToRootVeBoundsPx,
    posRelativeToRootVeViewportPx,
    hitMaybe: null
  });
}


function hitNonPagePopupMaybe(
  store: StoreContextModel,
  parentRootInfo: RootInfo,
  posOnDesktopPx: Vector,
  canHitEmbeddedInteractive: boolean,
  ignoreItems: Set<Uid>,
  allowOutsideBoundsHitboxes: boolean,
  hitboxOptions: HitboxScanOptions,
): RootInfo {
  let rootVe = parentRootInfo.rootVe;
  if (!VesCache.render.getPopup(VeFns.veToPath(rootVe))()) { return parentRootInfo; }
  if (isPage(VesCache.render.getPopup(VeFns.veToPath(rootVe))()!.get().displayItem)) { return parentRootInfo; }
  let rootVes = parentRootInfo.rootVes;
  let posRelativeToRootVeBoundsPx = parentRootInfo.posRelativeToRootVeBoundsPx;
  posOnDesktopPx = { ...posOnDesktopPx };
  posOnDesktopPx.x = posOnDesktopPx.x + store.getCurrentDockWidthPx();
  const popupRootVesMaybe = VesCache.render.getPopup(VeFns.veToPath(rootVe))()!;
  const popupRootVeMaybe = popupRootVesMaybe.get();
  const popupPosRelativeToTopLevelVePx = (popupRootVeMaybe.flags & VisualElementFlags.Fixed)
    ? { x: posOnDesktopPx.x - store.getCurrentDockWidthPx(), y: posOnDesktopPx.y }
    : posRelativeToRootVeBoundsPx;
  {
    // Attachments straddle the popup's top edge, so check them before the popup bounds test.
    const posRelativeToPopupBoundsPx = vectorSubtract(popupPosRelativeToTopLevelVePx, getBoundingBoxTopLeft(popupRootVeMaybe.boundsPx));
    const attHit = findAttachmentHit(VesCache.render.getAttachments(VeFns.veToPath(popupRootVeMaybe))(), posRelativeToPopupBoundsPx, ignoreItems, true, hitboxOptions);
    if (attHit) {
      const hitMaybe: HitInfo = {
        overVes: attHit.attachmentVes,
        rootVes: popupRootVesMaybe,
        subRootVe: null,
        subSubRootVe: null,
        parentRootVe: parentRootInfo.parentRootVe,
        hitboxType: attHit.flags,
        compositeHitboxTypeMaybe: HitboxFlags.None,
        overElementMeta: attHit.meta,
        overPositionableVe: parentRootInfo.rootVe,
        overPositionGr: { x: 0, y: 0 },
        debugCreatedAt: "hitNonPagePopupMaybe-popup-attachment",
      };
      return ({
        parentRootVe: parentRootInfo.parentRootVe,
        rootVes: popupRootVesMaybe,
        rootVe: popupRootVeMaybe,
        posRelativeToRootVeBoundsPx: posRelativeToPopupBoundsPx,
        posRelativeToRootVeViewportPx: posRelativeToPopupBoundsPx,
        hitMaybe
      });
    }
  }
  if (!isInside(popupPosRelativeToTopLevelVePx, popupRootVeMaybe.boundsPx)) { return parentRootInfo; }
  rootVes = popupRootVesMaybe;
  rootVe = popupRootVeMaybe;
  posRelativeToRootVeBoundsPx = vectorSubtract(popupPosRelativeToTopLevelVePx, { x: rootVe.boundsPx.x, y: rootVe.boundsPx.y });
  let posRelativeToRootVeViewportPx = vectorSubtract(
    popupPosRelativeToTopLevelVePx,
    isPage(popupRootVeMaybe.displayItem) ? getBoundingBoxTopLeft(rootVe.viewportBoundsPx!) : getBoundingBoxTopLeft(rootVe.boundsPx)
  );
  const { flags: hitboxType, meta: hitboxMeta } = scanHitboxes(rootVe, posRelativeToRootVeBoundsPx, undefined, hitboxOptions);
  // The popup covers whatever is under it, so a position inside it that hits nothing more specific still hits the
  // popup, not the parent page.
  const popupHitOrParent = (flags = hitboxType, meta = hitboxMeta): RootInfo => {
    if (isIgnored(rootVe.displayItem.id, ignoreItems)) { return parentRootInfo; }
    return ({ parentRootVe: parentRootInfo.parentRootVe, rootVes, rootVe, posRelativeToRootVeBoundsPx, posRelativeToRootVeViewportPx, hitMaybe: new HitBuilder(parentRootInfo.rootVe, rootVes).over(rootVes).hitboxes(flags, HitboxFlags.None).meta(meta).pos(posRelativeToRootVeBoundsPx).allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("hitNonPagePopupMaybe1").build() });
  };
  // Children can reach the right edge of the popup, so the resize strip takes precedence there.
  if (hitboxType & HitboxFlags.WidthResize) {
    return popupHitOrParent(HitboxFlags.WidthResize, null);
  }
  if (isTable(rootVe.displayItem)) {
    if (hitboxType != HitboxFlags.None && hitboxType != HitboxFlags.Move && !isIgnored(rootVe.displayItem.id, ignoreItems)) {
      return ({
        parentRootVe: parentRootInfo.parentRootVe,
        rootVes,
        rootVe,
        posRelativeToRootVeBoundsPx,
        posRelativeToRootVeViewportPx,
        hitMaybe: new HitBuilder(parentRootInfo.rootVe, rootVes).over(rootVes).hitboxes(hitboxType, HitboxFlags.None).meta(hitboxMeta).pos(posRelativeToRootVeBoundsPx).allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("hitNonPagePopupMaybe1").build()
      });
    }
    const rootVeChildren = VesCache.render.getChildren(VeFns.veToPath(rootVe))();
    for (let j = 0; j < rootVeChildren.length; ++j) {
      const tableChildVes = rootVeChildren[j];
      const tableChildVe = tableChildVes.get();
      // Table scroll positions are in blocks, which rows can be taller than.
      const tableBlockHeightPx = (rootVe.tableRowBlockSizePx ?? rootVe.blockSizePx)?.h ?? tableChildVe.boundsPx.h;
      const posRelativeToTableChildAreaPx = vectorSubtract(posRelativeToRootVeBoundsPx, { x: 0.0, y: (rootVe.viewportBoundsPx!.y - rootVe.boundsPx.y) - store.perItem.getTableScrollYPos(VeFns.veidFromVe(rootVe)) * tableBlockHeightPx });
      {
        const attHit = findTableRowAttachmentHit(tableChildVe, posRelativeToTableChildAreaPx, ignoreItems, hitboxOptions);
        if (attHit) {
          const hitMaybe = {
            overVes: attHit.attachmentVes,
            rootVes,
            subRootVe: rootVe,
            subSubRootVe: null,
            parentRootVe: parentRootInfo.parentRootVe,
            hitboxType: attHit.flags,
            compositeHitboxTypeMaybe: HitboxFlags.None,
            overElementMeta: attHit.meta,
            overPositionableVe: parentRootInfo.rootVe,
            overPositionGr: { x: 0, y: 0 },
            debugCreatedAt: "hitNonPagePopupMaybe-table-attachment",
          } as HitInfo;
          return ({
            parentRootVe: parentRootInfo.parentRootVe,
            rootVes,
            rootVe,
            posRelativeToRootVeBoundsPx,
            posRelativeToRootVeViewportPx,
            hitMaybe
          });
        }
      }
      if (isInsideBoundsOrAllowedHitbox(tableChildVe, posRelativeToTableChildAreaPx, getBoundingBoxTopLeft(tableChildVe.boundsPx), true, hitboxOptions)) {
        const { flags: thFlags, meta } = scanHitboxes(tableChildVe, posRelativeToTableChildAreaPx, getBoundingBoxTopLeft(tableChildVe.boundsPx), hitboxOptions);
        if (!isIgnored(tableChildVe.displayItem.id, ignoreItems)) {
          const hitMaybe = new HitBuilder(parentRootInfo.parentRootVe, rootVes).over(tableChildVes).hitboxes(thFlags, HitboxFlags.None).meta(meta).pos(posRelativeToRootVeBoundsPx).allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("hitNonPagePopupMaybe-table-child").build();
          return ({ parentRootVe: parentRootInfo.parentRootVe, rootVes, rootVe, posRelativeToRootVeBoundsPx, posRelativeToRootVeViewportPx, hitMaybe });
        }
      }
    }
    return popupHitOrParent();
  }
  const rootVeChildren = VesCache.render.getChildren(VeFns.veToPath(rootVe))();
  for (let i = rootVeChildren.length - 1; i >= 0; --i) {
    const hitMaybe = hitChildMaybe(store, posOnDesktopPx, rootVes, parentRootInfo.parentRootVe, posRelativeToRootVeViewportPx, rootVeChildren[i], ignoreItems, canHitEmbeddedInteractive, allowOutsideBoundsHitboxes, hitboxOptions);
    if (hitMaybe) { return ({ parentRootVe: parentRootInfo.parentRootVe, rootVes, rootVe, posRelativeToRootVeBoundsPx, posRelativeToRootVeViewportPx, hitMaybe }); }
  }
  return popupHitOrParent();
}


/**
 * Hit test the attachments of a root-like page (the top level page, a popup, the selected page of a list page or an
 * embedded interactive page). They straddle the page's top edge, so are partly outside its bounds, and need to be
 * checked before the page is entered. posRelativeToOwnerBoundsPx is relative to the top left of the bounds of the
 * page (ownerVe, which defaults to rootVes), not including any scroll offset.
 */
function hitRootAttachmentMaybe(
  rootVes: VisualElementSignal,
  subRootVe: VisualElement | null,
  parentRootVe: VisualElement | null,
  overPositionableVe: VisualElement,
  posRelativeToOwnerBoundsPx: Vector,
  ignoreItems: Set<Uid>,
  hitboxOptions: HitboxScanOptions,
  debugCreatedAt: string,
  ownerVe: VisualElement = rootVes.get(),
): HitInfo | null {
  const hit = findAttachmentHit(VesCache.render.getAttachments(VeFns.veToPath(ownerVe))(), posRelativeToOwnerBoundsPx, ignoreItems, true, hitboxOptions);
  if (!hit) { return null; }
  return {
    overVes: hit.attachmentVes,
    rootVes,
    subRootVe,
    subSubRootVe: null,
    parentRootVe,
    hitboxType: hit.flags,
    compositeHitboxTypeMaybe: HitboxFlags.None,
    overElementMeta: hit.meta,
    overPositionableVe,
    overPositionGr: { x: 0, y: 0 },
    debugCreatedAt,
  };
}

/**
 * Hit test the attachments of the pages whose titles are shown in the toolbar (the top level page, and the selected
 * pages of top level list pages). These straddle the bottom edge of the toolbar, and are rendered above it.
 */
function hitTopTitledPageAttachmentMaybe(
  store: StoreContextModel,
  posOnDesktopPx: Vector,
  ignoreItems: Set<Uid>,
  hitboxOptions: HitboxScanOptions,
): HitInfo | null {
  const umbrellaVe = store.umbrellaVisualElement.get();
  let pageVes: VisualElementSignal | null = VesCache.render.getChildren(VeFns.veToPath(umbrellaVe))()[0] ?? null;
  if (pageVes == null || !(pageVes.get().flags & VisualElementFlags.TopLevelRoot)) { return null; }
  // The top level page's viewport is its bounds, and it doesn't scroll at the page level when it is a list page.
  const posRelativeToPagePx = { x: posOnDesktopPx.x - store.getCurrentDockWidthPx(), y: posOnDesktopPx.y };
  return hitRootAttachmentMaybe(
      pageVes, null, null, pageVes.get(), posRelativeToPagePx, ignoreItems, hitboxOptions, "hitTopTitledPageAttachmentMaybe") ??
    hitSelectedPageAttachmentMaybe(pageVes.get(), posRelativeToPagePx, ignoreItems, hitboxOptions);
}

/**
 * Hit test the attachments of the selected page of a list page (and of its selected page, etc.). These straddle the
 * top of the list page's viewport, so may be over its title (in the toolbar, a popup title bar, or the title of an
 * embedded page), and need to be checked before the list page's own hitboxes. posRelativeToViewportPx is relative to
 * the top left of the list page's viewport, not including any scroll offset.
 */
function hitSelectedPageAttachmentMaybe(
  listPageVe: VisualElement,
  posRelativeToViewportPx: Vector,
  ignoreItems: Set<Uid>,
  hitboxOptions: HitboxScanOptions,
): HitInfo | null {
  let parentPageVe = listPageVe;
  let posRelativeToPagePx = posRelativeToViewportPx;
  while (true) {
    const selectedVes: VisualElementSignal | null = VesCache.render.getSelected(VeFns.veToPath(parentPageVe))() ?? null;
    if (selectedVes == null || !(selectedVes.get().flags & VisualElementFlags.ListPageRoot) || !isPage(selectedVes.get().displayItem)) {
      return null;
    }
    const selectedVe = selectedVes.get();
    // The viewport of a list page root is its bounds.
    posRelativeToPagePx = vectorSubtract(posRelativeToPagePx, getBoundingBoxTopLeft(selectedVe.boundsPx));
    const hit = hitRootAttachmentMaybe(
      selectedVes, null, parentPageVe, selectedVe, posRelativeToPagePx, ignoreItems, hitboxOptions, "hitSelectedPageAttachmentMaybe");
    if (hit) { return hit; }
    parentPageVe = selectedVe;
  }
}

/**
 * Scans the hitboxes of a root that was already the root before the current resolver, where the position includes
 * the root's scroll offset. The attach strips along the top (and composite attach strip along the bottom) of a root
 * don't scroll with its contents, so are excluded. They are scanned at the unscrolled position when the root is
 * entered, except for the top level root, which is never entered, so its attach strip is scanned here.
 */
function scanUnchangedRootHitboxes(
  store: StoreContextModel,
  rootVe: VisualElement,
  posRelativeToRootVeBoundsScrolledPx: Vector,
  posOnDesktopPx: Vector,
  hitboxOptions: HitboxScanOptions,
): { flags: HitboxFlags, meta: HitboxMeta | null } {
  const result = scanHitboxes(rootVe, posRelativeToRootVeBoundsScrolledPx, undefined, { ...hitboxOptions, includeDropTargets: false });
  if (!hitboxOptions.includeDropTargets || !(rootVe.flags & VisualElementFlags.TopLevelRoot)) { return result; }
  const posRelativeToRootVeBoundsPx = { x: posOnDesktopPx.x - store.getCurrentDockWidthPx(), y: posOnDesktopPx.y };
  const { flags: attachFlags, meta: attachMeta } = scanHitboxes(rootVe, posRelativeToRootVeBoundsPx, undefined, hitboxOptions);
  if (attachFlags & HitboxFlags.Attach) { return { flags: HitboxFlags.Attach, meta: attachMeta }; }
  return result;
}

function hitPagePopupRootMaybe(
  store: StoreContextModel,
  parentRootInfo: RootInfo,
  posOnDesktopPx: Vector,
  canHitEmbeddedInteractive: boolean,
  ignoreItems: Set<Uid>,
  hitboxOptions: HitboxScanOptions,
): RootInfo {
  let rootVe = parentRootInfo.rootVe;
  let rootVes = parentRootInfo.rootVes;
  let posRelativeToRootVeBoundsPx = parentRootInfo.posRelativeToRootVeBoundsPx;
  let posForRootHitboxScan = posRelativeToRootVeBoundsPx;
  let changedRoot = false;
  const unchangedRootPosOnDesktopPx = posOnDesktopPx;
  const popupVes = VesCache.render.getPopup(VeFns.veToPath(rootVe))();
  if (popupVes && isPage(popupVes.get().displayItem)) {
    posOnDesktopPx = { ...posOnDesktopPx };
    posOnDesktopPx.x = posOnDesktopPx.x + store.getCurrentDockWidthPx();
    const popupRootVesMaybe = popupVes!;
    const popupRootVeMaybe = popupRootVesMaybe.get();
    const popupPosRelativeToTopLevelVePx = (popupRootVeMaybe.flags & VisualElementFlags.Fixed) ? { x: posOnDesktopPx.x - store.getCurrentDockWidthPx(), y: posOnDesktopPx.y } : posRelativeToRootVeBoundsPx;
    // Attachments straddle the popup's top edge, so check them before the popup bounds test.
    const attachmentHit = hitRootAttachmentMaybe(
      popupRootVesMaybe, null, parentRootInfo.rootVe, popupRootVeMaybe,
      vectorSubtract(popupPosRelativeToTopLevelVePx, getBoundingBoxTopLeft(popupRootVeMaybe.boundsPx)),
      ignoreItems, hitboxOptions, "hitPagePopupRootMaybe-attachment") ??
      hitSelectedPageAttachmentMaybe(
        popupRootVeMaybe, vectorSubtract(popupPosRelativeToTopLevelVePx, getBoundingBoxTopLeft(popupRootVeMaybe.viewportBoundsPx!)),
        ignoreItems, hitboxOptions);
    if (attachmentHit) { return { ...parentRootInfo, hitMaybe: attachmentHit }; }
    if (isInside(popupPosRelativeToTopLevelVePx, popupRootVeMaybe.boundsPx)) {
      rootVes = popupRootVesMaybe;
      rootVe = popupRootVeMaybe;
      const posRelativeToPopupBoundsPx = vectorSubtract(popupPosRelativeToTopLevelVePx, { x: rootVe.boundsPx.x, y: rootVe.boundsPx.y });
      const { flags: hitboxType, meta: hitboxMeta } = scanHitboxes(rootVe, posRelativeToPopupBoundsPx, undefined, hitboxOptions);
      if (hitboxType != HitboxFlags.None) {
        const titleTargetPath = (hitboxType & (HitboxFlags.AnchorChild | HitboxFlags.AnchorDefault))
          ? null
          : popupListTitleTargetPathMaybe(rootVe, posRelativeToPopupBoundsPx);
        const effectiveMeta = titleTargetPath
          ? { ...(hitboxMeta ?? {}), popupTitleTargetPath: titleTargetPath }
          : hitboxMeta;
        return ({ parentRootVe: parentRootInfo.rootVe, rootVes, rootVe, posRelativeToRootVeBoundsPx: posRelativeToPopupBoundsPx, posRelativeToRootVeViewportPx: vectorSubtract(popupPosRelativeToTopLevelVePx, isPage(popupRootVeMaybe.displayItem) ? getBoundingBoxTopLeft(rootVe.viewportBoundsPx!) : getBoundingBoxTopLeft(rootVe.boundsPx)), hitMaybe: new HitBuilder(parentRootInfo.rootVe, rootVes).over(rootVes).hitboxes(hitboxType, HitboxFlags.None).meta(effectiveMeta).pos(posRelativeToPopupBoundsPx).allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("determinePopupOrSelectedRootMaybe1").build() });
      }
      posForRootHitboxScan = posRelativeToPopupBoundsPx;
      posRelativeToRootVeBoundsPx = vectorAdd(
        posRelativeToPopupBoundsPx,
        pageContentScrollOffsetPx(store, rootVe)
      );
      changedRoot = true;
    }
  }
  const { flags: scannedHitboxType, meta: hitboxMeta } = changedRoot
    ? scanHitboxes(rootVe, posForRootHitboxScan, undefined, hitboxOptions)
    : scanUnchangedRootHitboxes(store, rootVe, posForRootHitboxScan, unchangedRootPosOnDesktopPx, hitboxOptions);
  const hitboxType = selectedPopupListRootHitboxType(rootVe, scannedHitboxType);
  let hitMaybe = null as HitInfo | null;
  if (hitboxType != HitboxFlags.None) {
    hitMaybe = new HitBuilder(parentRootInfo.rootVe, rootVes).over(rootVes).hitboxes(hitboxType, HitboxFlags.None).meta(hitboxMeta).pos(posRelativeToRootVeBoundsPx).allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("determinePopupOrSelectedRootMaybe3").build();
  }

  // Calculate posRelativeToRootVeViewportPx. Page popup scroll is already
  // included in posRelativeToRootVeBoundsPx; list-page scroll is applied later
  // because list contents use separate list child-area bounds.
  let posRelativeToRootVeViewportPx = { ...posRelativeToRootVeBoundsPx };
  // Dock pages reserve space below the viewport for the fixed trash area, not above it.
  const rootTopInsetPx = rootVe.flags & VisualElementFlags.IsDock
    ? 0
    : (rootVe.boundsPx.h - rootVe.viewportBoundsPx!.h);
  posRelativeToRootVeViewportPx.y = posRelativeToRootVeViewportPx.y - rootTopInsetPx;

  // If root changed, parentRootVe is the previous root. Otherwise preserve the original parentRootVe.
  const effectiveParentRootVe = changedRoot ? parentRootInfo.rootVe : parentRootInfo.parentRootVe;
  let result: RootInfo = { parentRootVe: effectiveParentRootVe, rootVes, rootVe, posRelativeToRootVeBoundsPx, posRelativeToRootVeViewportPx, hitMaybe };
  if (changedRoot && VesCache.render.getSelected(VeFns.veToPath(rootVe))()) { return hitPageSelectedRootMaybe(store, result, posOnDesktopPx, canHitEmbeddedInteractive, ignoreItems, hitboxOptions); }
  return result;
}


function hitPageSelectedRootMaybe(
  store: StoreContextModel,
  parentRootInfo: RootInfo,
  posOnDesktopPx: Vector,
  canHitEmbeddedInteractive: boolean,
  ignoreItems: Set<Uid>,
  hitboxOptions: HitboxScanOptions,
): RootInfo {
  let rootVe = parentRootInfo.rootVe;
  let rootVes = parentRootInfo.rootVes;
  let posRelativeToRootVeBoundsPx = parentRootInfo.posRelativeToRootVeBoundsPx;
  let posRelativeToRootVeViewportPx = parentRootInfo.posRelativeToRootVeViewportPx;
  let changedRoot = false;

  const selectedVes = VesCache.render.getSelected(VeFns.veToPath(rootVe))();
  if (selectedVes != null) {
    const newRootVesMaybe = selectedVes!;
    const newRootVeMaybe = newRootVesMaybe.get();
    if (isPage(newRootVeMaybe.displayItem)) {
      // Attachments straddle the selected page's top edge, so check them before the bounds test.
      const attachmentHit = hitRootAttachmentMaybe(
        newRootVesMaybe, null, rootVe, newRootVeMaybe,
        vectorSubtract(posRelativeToRootVeViewportPx, getBoundingBoxTopLeft(newRootVeMaybe.boundsPx)),
        ignoreItems, hitboxOptions, "hitPageSelectedRootMaybe-attachment");
      if (attachmentHit) { return { ...parentRootInfo, hitMaybe: attachmentHit }; }
      if (isInside(posRelativeToRootVeViewportPx, newRootVeMaybe.boundsPx)) {
        rootVes = newRootVesMaybe;
        rootVe = newRootVeMaybe;
        let veid = VeFns.actualVeidFromVe(newRootVeMaybe);
        const scrollPropX = newRootVeMaybe.tableBodyViewportBoundsPx != null ? 0 : store.perItem.getPageScrollXProp(veid);
        const scrollPropY = newRootVeMaybe.tableBodyViewportBoundsPx != null ? 0 : store.perItem.getPageScrollYProp(veid);

        // For all pages, use childAreaBoundsPx for scroll calculation
        // List pages have childAreaBoundsPx == viewportBoundsPx, so scrollPropY effect is 0 here
        // The actual list page scroll adjustment happens in getHitInfoUnderRoot
        posRelativeToRootVeBoundsPx = vectorSubtract(posRelativeToRootVeViewportPx, {
          x: newRootVeMaybe.boundsPx!.x - scrollPropX * Math.max(0, newRootVeMaybe.childAreaBoundsPx!.w - newRootVeMaybe.viewportBoundsPx!.w),
          y: newRootVeMaybe.boundsPx!.y - scrollPropY * Math.max(0, newRootVeMaybe.childAreaBoundsPx!.h - newRootVeMaybe.viewportBoundsPx!.h)
        });

        changedRoot = true;
      }
    }
  }
  // The root's own hitboxes (e.g. ShiftLeft) are in viewport-local coords (no scroll offset),
  // so scan them with the position relative to the root's bounds top-left, without scroll adjustment.
  const posForRootHitboxScan = changedRoot
    ? vectorSubtract(posRelativeToRootVeViewportPx, { x: rootVe.boundsPx.x, y: rootVe.boundsPx.y })
    : posRelativeToRootVeBoundsPx;
  const { flags: scannedHitboxType, meta: hitboxMeta } = changedRoot
    ? scanHitboxes(rootVe, posForRootHitboxScan, undefined, hitboxOptions)
    : scanUnchangedRootHitboxes(store, rootVe, posForRootHitboxScan, posOnDesktopPx, hitboxOptions);
  const hitboxType = selectedPopupListRootHitboxType(rootVe, scannedHitboxType);
  let hitMaybe = null as HitInfo | null;
  if (hitboxType != HitboxFlags.None) {
    hitMaybe = new HitBuilder(parentRootInfo.rootVe, rootVes).over(rootVes).hitboxes(hitboxType, HitboxFlags.None).meta(hitboxMeta).pos(posRelativeToRootVeBoundsPx).allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("determinePopupOrSelectedRootMaybe3").build();
  }

  // Calculate posRelativeToRootVeViewportPx - only adjust for title bar here
  // Scroll offset for list pages will be applied in getHitInfoUnderRoot
  posRelativeToRootVeViewportPx = { ...posRelativeToRootVeBoundsPx };
  const rootTopInsetPx = rootVe.flags & VisualElementFlags.IsDock
    ? 0
    : (rootVe.boundsPx.h - rootVe.viewportBoundsPx!.h);
  posRelativeToRootVeViewportPx.y = posRelativeToRootVeViewportPx.y - rootTopInsetPx;

  // If root changed, parentRootVe is the previous root. Otherwise preserve the original parentRootVe.
  const effectiveParentRootVe = changedRoot ? parentRootInfo.rootVe : parentRootInfo.parentRootVe;
  let result: RootInfo = { parentRootVe: effectiveParentRootVe, rootVes, rootVe, posRelativeToRootVeBoundsPx, posRelativeToRootVeViewportPx, hitMaybe };
  if (changedRoot && VesCache.render.getSelected(VeFns.veToPath(rootVe))()) { return hitPageSelectedRootMaybe(store, result, posOnDesktopPx, canHitEmbeddedInteractive, ignoreItems, hitboxOptions); }
  return result;
}


/**
 * The topmost (last rendered) child of rootVe under the position, if any. A child page can only become the hit root
 * if no sibling stacked above it covers the position.
 */
function topmostChildVesAt(rootVe: VisualElement, posRelativeToRootVeViewportPx: Vector, ignoreItems: Set<Uid>): VisualElementSignal | null {
  const rootVeChildren = VesCache.render.getChildren(VeFns.veToPath(rootVe))();
  for (let i = rootVeChildren.length - 1; i >= 0; --i) {
    const childVe = rootVeChildren[i].get();
    if (isIgnored(childVe.displayItem.id, ignoreItems)) { continue; }
    if (isInside(posRelativeToRootVeViewportPx, childVe.boundsPx)) { return rootVeChildren[i]; }
  }
  return null;
}

function hitEmbeddedRootMaybe(
  store: StoreContextModel,
  parentRootInfo: RootInfo,
  ignoreItems: Set<Uid>,
  canHitEmbeddedInteractive: boolean,
  hitboxOptions: HitboxScanOptions,
): RootInfo {
  const { rootVe, posRelativeToRootVeViewportPx } = parentRootInfo;
  const childVes = topmostChildVesAt(rootVe, posRelativeToRootVeViewportPx, ignoreItems);
  if (childVes != null) {
    const childVe = childVes.get();
    if (childVe.flags & VisualElementFlags.EmbeddedInteractiveRoot) {
      const childVeid = VeFns.veidFromVe(childVe);
      const scrollPropX = childVe.tableBodyViewportBoundsPx != null ? 0 : store.perItem.getPageScrollXProp(childVeid);
      const scrollPropY = childVe.tableBodyViewportBoundsPx != null ? 0 : store.perItem.getPageScrollYProp(childVeid);
      const posRelativeToEmbeddedRootBoundsPx = vectorSubtract(posRelativeToRootVeViewportPx, {
        x: childVe.boundsPx.x,
        y: childVe.boundsPx.y,
      });
      const newPosRelativeToRootVeViewportPx = vectorSubtract(posRelativeToRootVeViewportPx, { x: childVe.viewportBoundsPx!.x - scrollPropX * Math.max(0, childVe.childAreaBoundsPx!.w - childVe.viewportBoundsPx!.w), y: childVe.viewportBoundsPx!.y - scrollPropY * Math.max(0, childVe.childAreaBoundsPx!.h - childVe.viewportBoundsPx!.h) });
      const newPosRelativeToRootVeBoundsPx = vectorSubtract(posRelativeToRootVeViewportPx, { x: childVe.boundsPx.x - scrollPropX * Math.max(0, childVe.childAreaBoundsPx!.w - childVe.viewportBoundsPx!.w), y: childVe.boundsPx.y - scrollPropY * Math.max(0, childVe.childAreaBoundsPx!.h - childVe.viewportBoundsPx!.h) });
      // As for other children, attachments of an embedded page belong to its parent. Those above its top edge are
      // found by hitChildMaybe, but those below it would be hidden by entering the embedded page.
      const attachmentHit = hitRootAttachmentMaybe(
        parentRootInfo.rootVes, rootVe, parentRootInfo.parentRootVe, rootVe,
        posRelativeToEmbeddedRootBoundsPx, ignoreItems, hitboxOptions, "hitEmbeddedRootMaybe-attachment", childVe) ??
        hitSelectedPageAttachmentMaybe(
          childVe, vectorSubtract(posRelativeToRootVeViewportPx, getBoundingBoxTopLeft(childVe.viewportBoundsPx!)),
          ignoreItems, hitboxOptions);
      if (attachmentHit) { return { ...parentRootInfo, hitMaybe: attachmentHit }; }
      const { flags: hitboxType, meta: hitboxMeta } = scanHitboxes(childVe, posRelativeToEmbeddedRootBoundsPx, undefined, hitboxOptions);
      return ({ parentRootVe: parentRootInfo.rootVe, rootVes: childVes, rootVe: childVe, posRelativeToRootVeViewportPx: newPosRelativeToRootVeViewportPx, posRelativeToRootVeBoundsPx: newPosRelativeToRootVeBoundsPx, hitMaybe: hitboxType != HitboxFlags.None ? new HitBuilder(parentRootInfo.rootVe, childVes).over(childVes).hitboxes(hitboxType, HitboxFlags.None).meta(hitboxMeta).pos(posRelativeToEmbeddedRootBoundsPx).allowEmbeddedInteractive(canHitEmbeddedInteractive).createdAt("determineEmbeddedRootMaybe").build() : null });
    }
  }
  return parentRootInfo;
}

function hitCalendarMiniRootMaybe(
  store: StoreContextModel,
  parentRootInfo: RootInfo,
  ignoreItems: Set<Uid>,
  canHitEmbeddedInteractive: boolean,
  hitboxOptions: HitboxScanOptions,
): RootInfo {
  const { rootVe, posRelativeToRootVeViewportPx } = parentRootInfo;
  const childVes = topmostChildVesAt(rootVe, posRelativeToRootVeViewportPx, ignoreItems);
  if (childVes != null) {
    const childVe = childVes.get();
    if (!isCalendarMiniPageVe(childVe)) { return parentRootInfo; }
    if (!childVe.viewportBoundsPx || !childVe.childAreaBoundsPx) { return parentRootInfo; }

    const childVeid = VeFns.actualVeidFromVe(childVe);
    const scrollPropX = store.perItem.getPageScrollXProp(childVeid);
    const scrollPropY = store.perItem.getPageScrollYProp(childVeid);
    const scrollableWidthPx = Math.max(0, childVe.childAreaBoundsPx.w - childVe.viewportBoundsPx.w);
    const scrollableHeightPx = Math.max(0, childVe.childAreaBoundsPx.h - childVe.viewportBoundsPx.h);
    const scrollOffsetPx = {
      x: scrollPropX * scrollableWidthPx,
      y: scrollPropY * scrollableHeightPx,
    };
    const posRelativeToMiniBoundsPx = vectorSubtract(posRelativeToRootVeViewportPx, {
      x: childVe.boundsPx.x,
      y: childVe.boundsPx.y,
    });
    const newPosRelativeToRootVeViewportPx = vectorSubtract(posRelativeToRootVeViewportPx, {
      x: childVe.viewportBoundsPx.x - scrollOffsetPx.x,
      y: childVe.viewportBoundsPx.y - scrollOffsetPx.y,
    });
    const newPosRelativeToRootVeBoundsPx = vectorSubtract(posRelativeToRootVeViewportPx, {
      x: childVe.boundsPx.x - scrollOffsetPx.x,
      y: childVe.boundsPx.y - scrollOffsetPx.y,
    });
    const { flags: hitboxType, meta: hitboxMeta } = scanHitboxes(childVe, posRelativeToMiniBoundsPx, undefined, hitboxOptions);
    return {
      parentRootVe: parentRootInfo.rootVe,
      rootVes: childVes,
      rootVe: childVe,
      posRelativeToRootVeViewportPx: newPosRelativeToRootVeViewportPx,
      posRelativeToRootVeBoundsPx: newPosRelativeToRootVeBoundsPx,
      hitMaybe: hitboxType != HitboxFlags.None
        ? new HitBuilder(parentRootInfo.rootVe, childVes)
          .over(childVes)
          .hitboxes(hitboxType, HitboxFlags.None)
          .meta(hitboxMeta)
          .pos(posRelativeToMiniBoundsPx)
          .allowEmbeddedInteractive(canHitEmbeddedInteractive)
          .createdAt("determineCalendarMiniRootMaybe")
          .build()
        : null,
    };
  }
  return parentRootInfo;
}


function determineIfDockRoot(store: StoreContextModel, umbrellaVe: VisualElement, posOnDesktopPx: Vector, hitboxOptions: HitboxScanOptions): RootInfo | null {
  const dockVesAccessor = VesCache.render.getDock(VeFns.veToPath(umbrellaVe));
  if (!dockVesAccessor()) { return null; }
  let dockVes = dockVesAccessor()!;
  const dockVe = dockVes.get();
  if (!isInside(posOnDesktopPx, dockVe.boundsPx)) { return null; }
  const posRelativeToDockViewportPx = vectorSubtract(posOnDesktopPx, { x: dockVe.boundsPx.x, y: dockVe.boundsPx.y });
  const { flags: hitboxType } = scanHitboxes(dockVe, posRelativeToDockViewportPx, undefined, hitboxOptions);
  if (hitboxType != HitboxFlags.None) {
    return ({ parentRootVe: null, rootVes: dockVes, rootVe: dockVe, posRelativeToRootVeBoundsPx: posRelativeToDockViewportPx, posRelativeToRootVeViewportPx: posRelativeToDockViewportPx, hitMaybe: new HitBuilder(null, dockVes).over(dockVes).hitboxes(hitboxType, HitboxFlags.None).meta(null).pos(posRelativeToDockViewportPx).allowEmbeddedInteractive(false).createdAt("determineIfDockRoot").build() });
  }
  const dockScrollYPx = getDockScrollYPx(store, dockVe);
  const posRelativeToDockChildAreaPx = vectorAdd(posRelativeToDockViewportPx, { x: 0, y: dockScrollYPx });
  return ({ parentRootVe: null, rootVes: dockVes, rootVe: dockVe, posRelativeToRootVeBoundsPx: posRelativeToDockChildAreaPx, posRelativeToRootVeViewportPx: posRelativeToDockChildAreaPx, hitMaybe: null });
}

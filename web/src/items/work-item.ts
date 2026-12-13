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

/**
 * A work item: a stored, re-runnable model request with one answer, an item it holds as its only child. Its recipe
 * fields are its
 * own only: an unset one is inherited from its archetype, which only the server reads (the `work-item-info` command).
 * The run fields (`workRun`) are written only by the server, and never sent back.
 */

import { ATTACH_AREA_SIZE_PX, COMPOSITE_MOVE_OUT_AREA_ADDITIONAL_RIGHT_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_MARGIN_PX, COMPOSITE_MOVE_OUT_AREA_SIZE_PX, CONTAINER_IN_COMPOSITE_PADDING_PX, GRID_SIZE, ITEM_BORDER_WIDTH_PX, LINE_HEIGHT_PX, LIST_PAGE_TOP_PADDING_PX, RESIZE_BOX_SIZE_PX } from '../constants';
import { Hitbox, HitboxFlags, HitboxFns } from '../layout/hitbox';
import { compositeMoveOutHitboxBoundsPx } from '../layout/composite-move-out';
import { BoundingBox, cloneBoundingBox, Dimensions, zeroBoundingBoxTopLeft } from '../util/geometry';
import { currentUnixTimeSeconds, panic } from '../util/lang';
import { normalizeItemCapabilities } from './base/capabilities-item';
import { calcGeometryOfAttachmentItemImpl } from './base/attachments-item';
import { Item, ItemType, ItemTypeMixin, Measurable } from './base/item';
import { asXSizableItem, isXSizableItem, XSizableItem, XSizableMixin } from './base/x-sizeable-item';
import { asYSizableItem, isYSizableItem } from './base/y-sizeable-item';
import { asPositionalItem, isPositionalItem } from './base/positional-item';
import { NoteFlags } from './base/flags-item';
import { asNoteItem, isNote } from './note-item';
import { TitledItem, TitledMixin } from './base/titled-item';
import { ItemGeometry } from '../layout/item-geometry';
import { PositionalMixin } from './base/positional-item';
import { StoreContextModel } from '../store/StoreProvider';
import { VeFns, VisualElement } from '../layout/visual-element';
import { calcBoundsInCell, calcBoundsInCellFromSizeBl, handleListPageLineItemClickMaybe, isInsideReadOnlyDocumentPage } from './base/item-common-fns';
import { itemCanEdit } from './base/capabilities-item';
import { ItemFns } from './base/item-polymorphism';
import { desktopPopupIconTextIndentPx, measureLineCount } from '../layout/text';
import { arrangeNow } from '../layout/arrange';
import { EMPTY_UID, newUid, Uid } from '../util/uid';
import { itemState } from '../store/ItemState';


/** The item type a work item's answer is. */
export type WorkAnswerType = "note" | "composite" | "table" | "rating";

export interface WorkAnswer {
  type: WorkAnswerType,
  /** A table answer's column names, first column first. Unset, the model names them. */
  columns?: Array<string>,
  allowIrrelevant?: boolean,
}

/** As the chat model picker selects one. */
export interface WorkModel {
  backend: string,
  model: string,
  reasoningEffort?: string,
}

export type WorkStatus = "queued" | "running" | "done" | "irrelevant" | "failed";

/** The answer itself is the work item's child item, kept while a re-run is queued or running, and after it fails. */
export interface WorkRun {
  status: WorkStatus,
  error?: string,
  ranAt?: number,
  /** The inputs read, each with a stamp of how it read then. */
  ranWith?: Array<{ id: Uid, stamp?: string }>,
  /** A stamp of the recipe the run used. */
  recipe?: string,
  /** The model the answer shown came from, as sent: a default is recorded as the model it resolved to. */
  model?: WorkModel,
}

export interface WorkItem extends WorkMeasurable, XSizableItem, TitledItem {
  archetypeId: Uid | null,
  workAnswer: WorkAnswer | null,
  /** Input references, edited in the work item dialog; kept as the server sends them. */
  workInputs: Array<object> | null,
  workModel: WorkModel | null,
}

/** What its size depends on: the width, the text shown, and once it has one, its answer at its height. */
export interface WorkMeasurable extends ItemTypeMixin, PositionalMixin, XSizableMixin, TitledMixin {
  /**
   * The height its answer is drawn at, where the answer's type has one (a table), as a link's is for its target. The
   * server sets it from a new answer; after that it's the user's.
   */
  spatialHeightGr: number,
  /**
   * The id of its answer, its only child, which the server sends with it (as `answer`) and which is drawn in its place.
   * Client only: kept in step with what the server last sent by ItemState.
   */
  computed_answerId: Uid | null,
  instruction: string | null,
  workRun: WorkRun | null,
  /**
   * The answer shown is out of date: the recipe or an input reads differently from when it ran. Worked out by the
   * server whenever it sends the item, like capabilities, and never sent back.
   */
  workStale: boolean,
  /** Unrun, an inheriting work item shows what its archetype would do. */
  archetypeId: Uid | null,
  /**
   * A recipe: what other work items inherit from. It never runs and has no answer. Only a recipe can be an archetype.
   */
  workRecipe: boolean,
  /**
   * For a recipe, how many work items use it, shown in the toolbar. Sent by the server like workStale, never sent
   * back; it may lag a change made elsewhere until the recipe is sent again. The dialog reads the counts afresh.
   */
  workRecipeInstances: number,
}


/** A work item's answer, if it has one and it's loaded: the item drawn in its place. */
export function workAnswerMaybe(work: WorkMeasurable): Item | null {
  if (work.computed_answerId == null) { return null; }
  return itemState.get(work.computed_answerId);
}

/**
 * The id of the item `item` is drawn as, when that's its answer (getVePropertiesForItem): a work item's loaded answer.
 * Code that makes a veid from a tree item, rather than from its visual element, uses it to name the same visual element.
 */
export function shownAnswerIdMaybe(item: Item | null | undefined): Uid | null {
  return item != null && isWork(item) ? workAnswerMaybe(asWorkItem(item))?.id ?? null : null;
}

/** The work item `item` is the answer of, if it's one. */
export function answerHolderMaybe(item: Item | null): WorkItem | null {
  if (item == null) { return null; }
  const parent = itemState.get(item.parentId);
  return parent != null && isWork(parent) && asWorkItem(parent).computed_answerId == item.id ? asWorkItem(parent) : null;
}

/**
 * Whether `item` is a work item's answer, or is in one. Answers are read-only: only a run (or replacing the work item
 * with its answer) changes one or anything in it. Decided by where the item is, not what it is, as on the server, so
 * every kind of answer, and every way to change one, is covered by this one check.
 */
export function isAnswerOrInAnswer(item: Item | null): boolean {
  let current = item;
  // Bounded, as a guard against a cycle.
  for (let depth = 0; current != null && depth < 1000; depth++) {
    const parent = itemState.get(current.parentId);
    if (parent == null) { return false; }
    if (isWork(parent)) { return true; }
    current = parent;
  }
  return false;
}

/**
 * The measurable fields of a work item's answer at the work item's position and size, or null if it has no answer
 * loaded. A work item with an answer is measured and laid out as its answer, as a link is as its target (see
 * constructLinkToMeasurable): an answer has no place of its own, being only ever drawn in the work item's.
 */
export function workAnswerMeasurableMaybe(work: WorkMeasurable): Measurable | null {
  const answer = workAnswerMaybe(work);
  if (answer == null) { return null; }
  const measurable = ItemFns.cloneMeasurableFields(answer);
  if (isPositionalItem(measurable)) { asPositionalItem(measurable).spatialPositionGr = work.spatialPositionGr; }
  if (isXSizableItem(measurable)) { asXSizableItem(measurable).spatialWidthGr = work.spatialWidthGr; }
  if (isYSizableItem(measurable)) { asYSizableItem(measurable).spatialHeightGr = work.spatialHeightGr; }
  if (isNote(measurable) && (asNoteItem(measurable).flags & NoteFlags.ExplicitHeight)) {
    asNoteItem(measurable).spatialHeightGr = work.spatialHeightGr;
  }
  return measurable;
}

export function recipeDisplayName(recipe: WorkMeasurable): string {
  return recipe.title.trim() || "[unnamed]";
}

/** A recipe shows its own name. A work item shows what it would do, dimmed, until its answer takes its place. */
export function workItemText(work: WorkMeasurable): { text: string, dimmed: boolean } {
  if (work.workRecipe) { return { text: recipeDisplayName(work), dimmed: false }; }
  if (work.workRun?.status == "irrelevant") { return { text: "Not relevant", dimmed: true }; }
  return { text: work.instruction?.trim() || work.title.trim() || inheritedDescription(work) || "Work item", dimmed: true };
}

/**
 * What an inheriting work item would do, read up its archetypes as far as they are loaded here: the nearest
 * instruction, else the nearest name. A filled column of unrun work items then says what each will ask, not just
 * "Work item". The server's reading (`work-item-info`) is the authority; this is only for display, and an archetype
 * on a page that isn't loaded is simply not found.
 */
function inheritedDescription(work: WorkMeasurable): string | null {
  let name: string | null = null;
  let id = work.archetypeId;
  for (let depth = 0; id != null && depth < 8; depth++) {
    const archetype = itemState.get(id);
    if (archetype == null || !isWork(archetype)) { break; }
    const w = asWorkItem(archetype);
    if (w.instruction?.trim()) { return w.instruction.trim(); }
    name = name ?? (w.title.trim() || null);
    id = w.archetypeId;
  }
  return name;
}

/** "used by 3 work items", or "used by none". */
export function workRecipeUseLabel(work: WorkMeasurable): string {
  const count = work.workRecipeInstances;
  return count == 0 ? "used by none" : `used by ${count} work item${count == 1 ? "" : "s"}`;
}

/** The marker's icon: what state the work item is in. */
export function workItemMarkerClass(work: WorkMeasurable): string {
  if (work.workRecipe) { return "fa fa-scroll text-neutral-600"; }
  if (work.workStale && work.workRun?.status == "done") { return "fa fa-gear text-amber-600"; }
  if (work.workStale && work.workRun?.status == "irrelevant") { return "fa fa-minus text-amber-600"; }
  switch (work.workRun?.status) {
    case "queued": return "fa fa-hourglass-half text-neutral-500";
    case "running": return "fa fa-circle-notch fa-spin text-neutral-500";
    case "failed": return "fa fa-triangle-exclamation text-red-600";
    case "irrelevant": return "fa fa-minus text-neutral-400";
    case "done": return "fa fa-gear text-neutral-600";
    default: return "fa fa-gear text-neutral-400";
  }
}

export function workItemStatusLabel(work: WorkMeasurable): string {
  if (work.workRecipe) { return `Recipe, ${workRecipeUseLabel(work)}`; }
  if (work.workStale && work.workRun?.status == "done") { return "Out of date"; }
  if (work.workStale && work.workRun?.status == "irrelevant") { return "Not relevant, out of date"; }
  switch (work.workRun?.status) {
    case "queued": return "Queued";
    case "running": return "Running";
    case "failed": return "Failed";
    case "irrelevant": return "Not relevant";
    case "done": return "Done";
    default: return "Not run";
  }
}

/**
 * The state of the answer a work item is drawn as, which its corner triangle shows. Only a work item with an answer
 * has one: a run that is queued or running leaves the last answer in place, as a failed one does; stale is never set
 * on the server while a run is pending.
 */
export type WorkAnswerState = "current" | "stale" | "failed";

export function workAnswerState(work: WorkMeasurable): WorkAnswerState {
  if (work.workRun?.status == "failed") { return "failed"; }
  return work.workStale ? "stale" : "current";
}

export function workItemIsPending(work: WorkMeasurable): boolean {
  const status = work.workRun?.status;
  return status == "queued" || status == "running";
}

export function workItemMarkerTitle(ve: VisualElement): string {
  const work = asWorkItem(ve.displayItem);
  if (!itemCanEdit(work) || !ve.hitboxes.some(h => h.type & HitboxFlags.Settings)) {
    return workItemStatusLabel(work);
  }
  return work.workRecipe ? "Open recipe settings" : `Open work item settings (${workItemStatusLabel(work)})`;
}

/** The marker occupies the first block of the first line. The rest of the item keeps its usual click action. */
function settingsHitbox(blockSizePx: Dimensions): Hitbox {
  return HitboxFns.create(HitboxFlags.Settings | HitboxFlags.ShowPointer, { x: 0, y: 0, w: blockSizePx.w, h: blockSizePx.h });
}

export const WorkFns = {
  create: (ownerId: Uid, parentId: Uid, relationshipToParent: string, ordering: Uint8Array): WorkItem => {
    if (parentId == EMPTY_UID) { panic("WorkFns.create: parent is empty."); }
    const now = currentUnixTimeSeconds();
    return {
      origin: null,
      itemType: ItemType.Work,
      ownerId,
      id: newUid(),
      parentId,
      relationshipToParent,
      field: null,
      groupId: null,
      pinnedTo: null,
      creationDate: now,
      lastModifiedDate: now,
      dateTime: now,
      endDateTime: null,
      ordering,
      title: "",
      spatialPositionGr: { x: 0.0, y: 0.0 },

      spatialWidthGr: 8.0 * GRID_SIZE,
      spatialHeightGr: 4.0 * GRID_SIZE,
      computed_answerId: null,

      archetypeId: null,
      instruction: null,
      workAnswer: null,
      workInputs: null,
      workModel: null,
      workRun: null,
      workStale: false,
      workRecipe: false,
      workRecipeInstances: 0,
    };
  },

  fromObject: (o: any, origin: string | null): WorkItem => {
    return ({
      origin,
      capabilities: normalizeItemCapabilities(o.capabilities),
      itemType: o.itemType,
      ownerId: o.ownerId,
      id: o.id,
      parentId: o.parentId,
      relationshipToParent: o.relationshipToParent,
      field: o.field ?? null,
      groupId: o.groupId ?? null,
      pinnedTo: o.pinnedTo ?? null,
      creationDate: o.creationDate,
      lastModifiedDate: o.lastModifiedDate,
      dateTime: o.dateTime,
      endDateTime: o.endDateTime ?? null,
      ordering: new Uint8Array(o.ordering),
      title: o.title ?? "",
      spatialPositionGr: o.spatialPositionGr,

      spatialWidthGr: o.spatialWidthGr,
      spatialHeightGr: o.spatialHeightGr ?? o.answer?.spatialHeightGr ?? 4.0 * GRID_SIZE,
      computed_answerId: typeof o.answer?.id == "string" ? o.answer.id : null,

      archetypeId: o.archetypeId ?? null,
      instruction: o.instruction ?? null,
      workAnswer: o.workAnswer ?? null,
      workInputs: o.workInputs ?? null,
      workModel: o.workModel ?? null,
      workRun: o.workRun ?? null,
      workStale: o.workStale === true,
      workRecipe: o.workRecipe === true,
      workRecipeInstances: typeof o.workRecipeInstances == "number" ? o.workRecipeInstances : 0,
    });
  },

  /**
   * Every recipe field the item sets, since an update replaces the item whole: one left out goes back to being
   * inherited. The run fields are the server's, and left out.
   */
  toObject: (w: WorkItem): object => {
    const result: any = {
      itemType: w.itemType,
      ownerId: w.ownerId,
      id: w.id,
      parentId: w.parentId,
      relationshipToParent: w.relationshipToParent,
      field: w.field,
      groupId: w.groupId,
      pinnedTo: w.pinnedTo,
      creationDate: w.creationDate,
      lastModifiedDate: w.lastModifiedDate,
      dateTime: w.dateTime,
      endDateTime: w.endDateTime,
      ordering: Array.from(w.ordering),
      title: w.title,
      spatialPositionGr: w.spatialPositionGr,

      spatialWidthGr: w.spatialWidthGr,
      spatialHeightGr: w.spatialHeightGr,
    };
    if (w.archetypeId != null) { result.archetypeId = w.archetypeId; }
    if (w.instruction != null) { result.instruction = w.instruction; }
    if (w.workAnswer != null) { result.workAnswer = w.workAnswer; }
    if (w.workInputs != null) { result.workInputs = w.workInputs; }
    if (w.workModel != null) { result.workModel = w.workModel; }
    if (w.workRecipe) { result.workRecipe = true; }
    return result;
  },

  calcSpatialDimensionsBl: (work: WorkMeasurable): Dimensions => {
    const widthBl = work.spatialWidthGr / GRID_SIZE;
    // The marker takes the first block of the first line, as a text item's icon does.
    let lineCount = measureLineCount(workItemText(work).text, widthBl, 0, desktopPopupIconTextIndentPx(widthBl));
    if (lineCount < 1) { lineCount = 1; }
    return { w: widthBl, h: lineCount };
  },

  calcGeometry_Spatial: (work: WorkMeasurable, containerBoundsPx: BoundingBox, containerInnerSizeBl: Dimensions, _parentIsPopup: boolean, emitHitboxes: boolean): ItemGeometry => {
    const sizeBl = WorkFns.calcSpatialDimensionsBl(work);
    const blockSizePx = {
      w: containerBoundsPx.w / containerInnerSizeBl.w,
      h: containerBoundsPx.h / containerInnerSizeBl.h
    };
    const boundsPx = {
      x: (work.spatialPositionGr.x / GRID_SIZE) * blockSizePx.w + containerBoundsPx.x,
      y: (work.spatialPositionGr.y / GRID_SIZE) * blockSizePx.h + containerBoundsPx.y,
      w: sizeBl.w * blockSizePx.w + ITEM_BORDER_WIDTH_PX,
      h: sizeBl.h * blockSizePx.h + ITEM_BORDER_WIDTH_PX,
    };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    const hitboxes: Array<Hitbox> = [];
    if (emitHitboxes) {
      hitboxes.push(
        HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
        HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
        settingsHitbox(blockSizePx),
        HitboxFns.create(HitboxFlags.AttachComposite, {
          x: 0,
          y: innerBoundsPx.h - ATTACH_AREA_SIZE_PX,
          w: innerBoundsPx.w,
          h: ATTACH_AREA_SIZE_PX,
        }),
        HitboxFns.create(HitboxFlags.Resize, { x: boundsPx.w - RESIZE_BOX_SIZE_PX, y: boundsPx.h - RESIZE_BOX_SIZE_PX, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX }),
      );
    }
    return { boundsPx, viewportBoundsPx: null, blockSizePx, hitboxes };
  },

  calcGeometry_InComposite: (measurable: WorkMeasurable, blockSizePx: Dimensions, compositeWidthBl: number, leftMarginBl: number, topPx: number): ItemGeometry => {
    const cloned = WorkFns.asWorkMeasurable(ItemFns.cloneMeasurableFields(measurable));
    cloned.spatialWidthGr = compositeWidthBl * GRID_SIZE;
    const sizeBl = WorkFns.calcSpatialDimensionsBl(cloned);
    const boundsPx = {
      x: leftMarginBl * blockSizePx.w,
      y: topPx,
      w: compositeWidthBl * blockSizePx.w,
      h: sizeBl.h * blockSizePx.h
    };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    const moveAreaBoundsPx = {
      x: innerBoundsPx.w
        - COMPOSITE_MOVE_OUT_AREA_SIZE_PX
        - COMPOSITE_MOVE_OUT_AREA_MARGIN_PX
        - CONTAINER_IN_COMPOSITE_PADDING_PX
        - COMPOSITE_MOVE_OUT_AREA_ADDITIONAL_RIGHT_MARGIN_PX,
      y: innerBoundsPx.y + COMPOSITE_MOVE_OUT_AREA_MARGIN_PX,
      w: COMPOSITE_MOVE_OUT_AREA_SIZE_PX,
      h: innerBoundsPx.h - (COMPOSITE_MOVE_OUT_AREA_MARGIN_PX * 2)
    };
    const moveBoundsPx = compositeMoveOutHitboxBoundsPx(moveAreaBoundsPx);
    return {
      boundsPx,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes: [
        HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
        settingsHitbox(blockSizePx),
        HitboxFns.create(HitboxFlags.Move | HitboxFlags.ShowPointer, moveBoundsPx, { compositeMoveOut: true }),
        HitboxFns.create(HitboxFlags.AttachComposite, {
          x: 0,
          y: innerBoundsPx.h - ATTACH_AREA_SIZE_PX,
          w: innerBoundsPx.w,
          h: ATTACH_AREA_SIZE_PX,
        }),
      ]
    };
  },

  calcGeometry_Attachment: (work: WorkMeasurable, parentBoundsPx: BoundingBox, parentInnerSizeBl: Dimensions, index: number, isSelected: boolean): ItemGeometry => {
    return calcGeometryOfAttachmentItemImpl(work, parentBoundsPx, parentInnerSizeBl, index, isSelected, true);
  },

  /** One line: what it would do. The marker is in the first block. */
  calcGeometry_ListItem: (_work: WorkMeasurable, blockSizePx: Dimensions, row: number, col: number, widthBl: number, padTop: boolean, _expandable: boolean): ItemGeometry => {
    const scale = blockSizePx.h / LINE_HEIGHT_PX;
    const innerBoundsPx = { x: 0.0, y: 0.0, w: blockSizePx.w * widthBl, h: blockSizePx.h };
    const boundsPx = {
      x: blockSizePx.w * col,
      y: blockSizePx.h * row + (padTop ? LIST_PAGE_TOP_PADDING_PX * scale : 0),
      w: blockSizePx.w * widthBl,
      h: blockSizePx.h
    };
    return {
      boundsPx,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes: [
        HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
        HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
        settingsHitbox(blockSizePx),
      ],
    };
  },

  calcGeometry_InCell: (work: WorkMeasurable, cellBoundsPx: BoundingBox, maximize: boolean): ItemGeometry => {
    const sizeBl = WorkFns.calcSpatialDimensionsBl(work);
    const boundsPx = maximize ? calcBoundsInCell(sizeBl, cellBoundsPx) : calcBoundsInCellFromSizeBl(sizeBl, cellBoundsPx);
    const blockSizePx = { w: boundsPx.w / sizeBl.w, h: boundsPx.h / sizeBl.h };
    const innerBoundsPx = zeroBoundingBoxTopLeft(boundsPx);
    return ({
      boundsPx: cloneBoundingBox(boundsPx)!,
      viewportBoundsPx: null,
      blockSizePx,
      hitboxes: [
        HitboxFns.create(HitboxFlags.Move, innerBoundsPx),
        HitboxFns.create(HitboxFlags.Click, innerBoundsPx),
        settingsHitbox(blockSizePx),
        HitboxFns.create(HitboxFlags.Resize, { x: innerBoundsPx.w - RESIZE_BOX_SIZE_PX, y: innerBoundsPx.h - RESIZE_BOX_SIZE_PX, w: RESIZE_BOX_SIZE_PX, h: RESIZE_BOX_SIZE_PX }),
      ],
    });
  },

  /** Focuses it, as a click does where an item isn't edited by one. Whether it did. */
  handleClick: (visualElement: VisualElement, store: StoreContextModel, forceFocus: boolean = false): boolean => {
    const handledByList = handleListPageLineItemClickMaybe(visualElement, store);
    if (!forceFocus && handledByList) { return false; }
    if (!forceFocus && !itemCanEdit(visualElement.displayItem) && isInsideReadOnlyDocumentPage(visualElement)) { return false; }
    store.history.setFocus(VeFns.veToPath(visualElement));
    arrangeNow(store, "work-item-focus");
    return true;
  },

  asWorkMeasurable: (item: ItemTypeMixin): WorkMeasurable => {
    if (item.itemType == ItemType.Work) { return item as WorkMeasurable; }
    panic("not work measurable.");
  },

  cloneMeasurableFields: (work: WorkMeasurable): WorkMeasurable => {
    return ({
      itemType: work.itemType,
      spatialPositionGr: work.spatialPositionGr,
      spatialWidthGr: work.spatialWidthGr,
      spatialHeightGr: work.spatialHeightGr,
      computed_answerId: work.computed_answerId,
      title: work.title,
      instruction: work.instruction,
      workRun: work.workRun,
      workStale: work.workStale,
      archetypeId: work.archetypeId,
      workRecipe: work.workRecipe,
      workRecipeInstances: work.workRecipeInstances,
    });
  },

  debugSummary: (work: WorkItem): string => {
    return "[work] " + workItemStatusLabel(work) + ": " + workItemText(work).text.slice(0, 40);
  },

  getFingerprint: (work: WorkItem): string => {
    // The text shown, rather than the archetype id: an edit to the archetype's instruction changes what's shown here.
    return JSON.stringify([work.title, workItemText(work).text, work.workRun, work.workStale, work.workRecipe, work.workRecipeInstances]);
  },
};


/**
 * Makes `copy`, a copy of the work item `source`, what a copy of a work item is: an unrun work item defined as the
 * source is, as the server's "fill like this one" defines its copies. Only a recipe can be inherited from, so the
 * source never becomes an archetype here: a copy of a work item using a recipe uses the same recipe, with what the
 * source overrides; a copy of a standalone work item has its fields; a copy of a recipe is a recipe. The title is
 * cleared: it names a recipe, and two with one name can't be told apart where they're picked.
 */
export function makeWorkItemCopy(copy: WorkItem): void {
  copy.workRun = null;
  copy.workStale = false;
  copy.workRecipeInstances = 0;
  copy.title = "";
}

export function isWork(item: ItemTypeMixin | null): boolean {
  if (item == null) { return false; }
  return item.itemType == ItemType.Work;
}

export function asWorkItem(item: ItemTypeMixin): WorkItem {
  if (item.itemType == ItemType.Work) { return item as WorkItem; }
  const item_any: any = item;
  const id = item_any["id"] ? item_any["id"] : "[unknown]";
  panic(`item (id: ${id}) is a '${item.itemType}', not a work item.`);
}

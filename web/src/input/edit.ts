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

import { applyEditorFormatCommand, captureEditorSelection, HistoryToken, historyOwnsTextEdit, restoreEditorSelection } from "./editor_history";
import { server, serverOrRemote } from "../server";
import {
  NoteFns,
  type NoteItem,
  asNoteItem,
  concatNoteInlineMarks,
  concatNoteUrls,
  isNote,
  NOTE_INLINE_MARK_ALLOWED_FLAGS,
  noteInlineFlagsAtPosition,
  noteInlineFlagsForRange,
  NoteInlineMarkFlags,
  setNoteInlineMarkFlag,
  splitNoteInlineMarks,
  splitNoteUrls,
  toggleNoteInlineMarkFlag,
} from "../items/note-item";
import { trimNewline, restoreContentEditablePlaceholderIfEmpty } from "../util/string";
import { readEditableText } from "../util/editable_text";
import { arrangeNow } from "../layout/arrange";
import { VesCache } from "../layout/ves-cache";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { HitboxFlags } from "../layout/hitbox";
import { panic } from "../util/lang";
import { isFile } from "../items/file-item";
import { isText } from "../items/text-item";
import { ItemType } from "../items/base/item";
import { GroupFns } from "../items/base/group-item";
import { asPositionalItem, isPositionalItem } from "../items/base/positional-item";
import { asXSizableItem, isXSizableItem } from "../items/base/x-sizeable-item";
import { asPasswordItem, isPassword } from "../items/password-item";
import { isArrowKey } from "../input/key";
import { asTableItem, isTable, TableFns } from "../items/table-item";
import { closestCaretPositionToClientPx, EditElementType, type EditPathInfo, editPathInfoToDomId, getCurrentCaretVePath_title as getCurrentCaretVeInfo, getCaretLineRect, getCaretPosition, getTextOffsetWithinElement, setCaretPosition, setDirectionalTextSelection, textSelectionOffsets } from "../util/caret";
import { asCompositeItem, CompositeFns, isComposite } from "../items/composite-item";
import { itemState } from "../store/ItemState";
import { asAttachmentsItem, isAttachmentsItem } from "../items/base/attachments-item";
import { asTabularItem } from "../items/base/tabular-item";
import { tabularRow } from "../layout/tabular";
import { createNoteInTableCellAndEdit } from "./create";
import { isTableView, VeFns, VisualElement, VisualElementFlags } from "../layout/visual-element";
import { asTitledItem, isTitledItem } from "../items/base/titled-item";
import { StoreContextModel } from "../store/StoreProvider";
import { ArrangeAlgorithm, asPageItem, isPage } from "../items/page-item";
import { itemCanAcceptManualChildren, NOTE_INDENT_MAX_LEVEL, NoteFlags, noteHasListStyle, noteIndentLevelFromFlags, PageFlags, setNoteIndentLevel } from "../items/base/flags-item";
import { textEditElementId, type TextEditSession } from "./text_edit_session";
import { structuralDivider, structuralTextContainerIsEditable, structuralTextNote } from "./structural_text_edit";
import { asContainerItem } from "../items/base/container-item";
import { itemCanEdit, itemCanMove } from "../items/base/capabilities-item";
import { reconcileNoteEditableDom } from "./note_editable_dom";
import { planNoteParagraphSplit } from "./note_paragraph";
import { noteLineBreakRefusal } from "./note_line_breaks";
import { TransientMessageType } from "../store/StoreProvider_Overlay";


let arrowKeyDown_caretPosition: number | null = null;
let arrowKeyDown_element: HTMLElement | null = null;
let beforeInputNoteTypingFlags: { itemPath: string, flags: number } | null = null;
type PendingBoundaryNavigation = { targetPath: string, targetCaretPosition: number };
type LinearBoundaryNavigationKey = "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight";
type LinearBoundaryNavigationModifiers = {
  shiftKey: boolean,
  altKey: boolean,
  ctrlKey: boolean,
  metaKey: boolean,
};
export type LinearEditContext = {
  containerVe: VisualElement,
  containerPath: string,
  editingVe: VisualElement,
  editingPath: string,
};
type LinearSelectionBoundary = {
  pathInfo: EditPathInfo,
  offset: number,
};
type LinearSelectionDeleteSpec = {
  context: LinearEditContext,
  orderedPaths: Array<string>,
  start: LinearSelectionBoundary,
  end: LinearSelectionBoundary,
  startIndex: number,
  endIndex: number,
};

export function visualAncestorPageIsClientOnly(path: string): boolean {
  let currentPath: string | null = path;
  while (currentPath != null && currentPath != "") {
    const currentVe = VesCache.current.readNode(currentPath);
    if (currentVe == null) {
      return false;
    }
    if (isPage(currentVe.displayItem)) {
      const page = asPageItem(currentVe.displayItem);
      return page.clientOnly === true;
    }
    currentPath = VeFns.parentPath(currentPath);
  }
  return false;
}

let arrowKeyDown_pendingBoundaryNavigation: PendingBoundaryNavigation | null = null;
function activeNoteTextEditTarget(store: StoreContextModel): { itemPath: string, element: HTMLElement } | null {
  const textEditInfo = store.overlay.textEditInfo();
  if (textEditInfo == null || textEditInfo.itemType != ItemType.Note || textEditInfo.colNum != null) {
    return null;
  }

  const element = document.getElementById(textEditInfo.itemPath + ":title");
  if (!(element instanceof HTMLElement)) {
    return null;
  }

  return { itemPath: textEditInfo.itemPath, element };
}

function nodeIsInsideElement(element: HTMLElement, node: Node): boolean {
  return node == element || element.contains(node);
}

/** The text offset of a range boundary in element, or its start or end when the boundary is before or after it. */
function clampedTextOffsetWithinElement(element: HTMLElement, node: Node, offset: number, textLength: number): number {
  if (nodeIsInsideElement(element, node)) {
    return Math.max(0, Math.min(getTextOffsetWithinElement(element, node, offset), textLength));
  }
  const contents = document.createRange();
  contents.selectNodeContents(element);
  return contents.comparePoint(node, offset) < 0 ? 0 : textLength;
}

type NoteTextSpan = { note: NoteItem, start: number, end: number };

/**
 * The selected text of each editable note a range covers, when the range doesn't lie within the note being edited, or
 * otherwise null. As for noteFormatTargets, these are the edited container's direct children only.
 */
function linearSelectionNoteSpans(store: StoreContextModel, editingElement: HTMLElement, range: AbstractRange): Array<NoteTextSpan> | null {
  if (range.collapsed || rangeIsInsideEditor(range, editingElement)) { return null; }
  const context = currentLinearEditContext(store);
  if (context == null || !(range instanceof Range)) { return null; }

  const spans: Array<NoteTextSpan> = [];
  for (const childVe of VesCache.current.readStructuralChildren(context.containerPath)) {
    const element = document.getElementById(VeFns.veToPath(childVe) + ":title");
    const item = itemState.get(childVe.displayItem.id);
    if (element == null || item == null || !isNote(item) || !itemCanEdit(item) || !range.intersectsNode(element)) { continue; }
    const note = asNoteItem(item);
    const start = clampedTextOffsetWithinElement(element, range.startContainer, range.startOffset, note.title.length);
    const end = clampedTextOffsetWithinElement(element, range.endContainer, range.endOffset, note.title.length);
    if (start < end) { spans.push({ note, start, end }); }
  }
  return spans;
}

function updateNoteTextSelectionInfoFromDom(store: StoreContextModel, preserveCollapsedTypingFlags: boolean): boolean {
  const target = activeNoteTextEditTarget(store);
  if (target == null) {
    store.overlay.noteTextSelectionInfo.set(null);
    return false;
  }

  const item = itemState.get(VeFns.veidFromPath(target.itemPath).itemId);
  if (item == null || !isNote(item)) {
    store.overlay.noteTextSelectionInfo.set(null);
    return false;
  }

  const selection = window.getSelection();
  if (selection == null || selection.rangeCount == 0) {
    return false;
  }

  const range = selection.getRangeAt(0);
  // A selection away from the note, e.g. in a toolbar text input, leaves the recorded range for the note in place. One
  // that only partly covers the note must not: a triple-click ends its range just after the note's text element, and a
  // drag can continue into the next note, and keeping the range from before would format the wrong text.
  if (!range.intersectsNode(target.element)) {
    return false;
  }

  const note = asNoteItem(item);
  const start = clampedTextOffsetWithinElement(target.element, range.startContainer, range.startOffset, note.title.length);
  const end = clampedTextOffsetWithinElement(target.element, range.endContainer, range.endOffset, note.title.length);
  const orderedStart = Math.min(start, end);
  const orderedEnd = Math.max(start, end);
  const previous = store.overlay.noteTextSelectionInfo.get();
  const spans = linearSelectionNoteSpans(store, target.element, range);
  let typingFlags = spans != null && spans.length > 0
    ? spans.reduce((flags, span) =>
      flags & noteInlineFlagsForRange(span.note.inlineMarks, span.note.title, span.start, span.end), NOTE_INLINE_MARK_ALLOWED_FLAGS)
    : orderedStart == orderedEnd
      ? noteInlineFlagsAtPosition(note.inlineMarks, note.title, orderedStart)
      : noteInlineFlagsForRange(note.inlineMarks, note.title, orderedStart, orderedEnd);

  if (
    preserveCollapsedTypingFlags &&
    orderedStart == orderedEnd &&
    previous != null &&
    previous.itemPath == target.itemPath &&
    previous.start == orderedStart &&
    previous.end == orderedEnd
  ) {
    typingFlags = previous.typingFlags;
  }

  store.overlay.noteTextSelectionInfo.set({
    itemPath: target.itemPath,
    start: orderedStart,
    end: orderedEnd,
    typingFlags,
  });
  store.touchToolbar();
  return true;
}

function noteInputTypingFlags(store: StoreContextModel, itemPath: string): number {
  if (beforeInputNoteTypingFlags != null && beforeInputNoteTypingFlags.itemPath == itemPath) {
    return beforeInputNoteTypingFlags.flags;
  }

  const selectionInfo = store.overlay.noteTextSelectionInfo.get();
  if (selectionInfo != null && selectionInfo.itemPath == itemPath) {
    return selectionInfo.typingFlags;
  }

  return 0;
}

function restoreNoteTextSelection(store: StoreContextModel, itemPath: string, start: number, end: number, preserveCollapsedTypingFlags: boolean, backward: boolean = false): void {
  const element = document.getElementById(itemPath + ":title");
  if (!(element instanceof HTMLElement)) { return; }
  if (document.activeElement !== element) {
    element.focus();
  }
  setDirectionalTextSelection(element, backward ? end : start, backward ? start : end);
  updateNoteTextSelectionInfoFromDom(store, preserveCollapsedTypingFlags);
}

function persistCurrentEditTarget(store: StoreContextModel) {
  store.textEdit.flushActive();
}

/**
 * If the item at itemPath is a row of a (non-docked) list page, selects it in that list and returns the list page
 * path, else returns null.
 *
 * In a list page the row cursor is the list's selection, and keyboard focus belongs to the list page itself (shown by
 * the dark selection highlight). So when a title edit on a list row ends, focus goes to the list page, not the row: a
 * focus ring on a row would be a third cursor that list keyboard navigation doesn't follow. Tables have no selection,
 * so their rows keep focus instead.
 */
export function selectEditedListPageLineItemMaybe(store: StoreContextModel, itemPath: string): string | null {
  const lineItemVe = VesCache.current.readNode(itemPath);
  if (!lineItemVe || !(lineItemVe.flags & VisualElementFlags.LineItem)) { return null; }
  if (itemState.get(lineItemVe.displayItem.id) == null) { return null; }

  const parentPath = lineItemVe.parentPath ?? VeFns.parentPath(itemPath);
  if (!parentPath) { return null; }

  const parentVe = VesCache.current.readNode(parentPath);
  // Clicking a row of a docked list page switches page rather than selecting, so its rows are not a selection.
  if (!parentVe ||
    (parentVe.flags & VisualElementFlags.DockItem) ||
    !isPage(parentVe.displayItem) ||
    asPageItem(parentVe.displayItem).arrangeAlgorithm != ArrangeAlgorithm.List) {
    return null;
  }

  store.perItem.setSelectedListPageItem(
    VeFns.actualVeidFromVe(parentVe),
    VeFns.veidFromVe(lineItemVe),
  );
  return parentPath;
}

export function commitActiveTextEdit(
  store: StoreContextModel,
  preserveFocus: boolean = false,
  arrangeReason: string = "text-edit-commit",
  arrange: boolean = true,
): boolean {
  const textEditInfo = store.overlay.textEditInfo();
  if (textEditInfo == null) { return false; }

  const element = document.getElementById(textEditElementId(textEditInfo));
  const listPagePath = preserveFocus ? selectEditedListPageLineItemMaybe(store, textEditInfo.itemPath) : null;
  // setTextEditInfo owns the commit, including any final DOM input and pending save.
  store.overlay.setTextEditInfo(store.history, null, preserveFocus);
  if (listPagePath != null) {
    // As for selecting a row by mouse, the list page has focus without a ring.
    store.history.setFocus(listPagePath, true);
  }
  store.overlay.toolbarPopupInfoMaybe.set(null);
  if (element?.parentElement) { element.parentElement.scrollLeft = 0; }
  if (document.activeElement instanceof HTMLElement) {
    document.activeElement.blur();
  }
  window.getSelection()?.removeAllRanges();
  if (arrange) { arrangeNow(store, arrangeReason); }
  return true;
}

/** Gives the focus back to the text being edited if a control outside it, such as a toolbar slider, took it. */
export function refocusActiveTextEdit(store: StoreContextModel): void {
  const info = store.overlay.textEditInfo();
  const active = document.activeElement;
  if (info == null || (active instanceof HTMLElement && active.isContentEditable)) { return; }
  const selection = window.getSelection();
  const anchorNode = selection?.anchorNode;
  const focusNode = selection?.focusNode;
  const anchorOffset = selection?.anchorOffset ?? 0;
  const focusOffset = selection?.focusOffset ?? 0;
  const noteSelection = store.overlay.noteTextSelectionInfo.get();
  // A title nested in the editable composite or document page can't take the focus itself.
  let host = document.getElementById(textEditElementId(info));
  while (host?.parentElement?.isContentEditable) { host = host.parentElement; }
  if (host == null) { return; }
  host.focus({ preventScroll: true });
  if (anchorNode && focusNode && nodeIsInsideElement(host, anchorNode) && nodeIsInsideElement(host, focusNode)) {
    selection?.setBaseAndExtent(anchorNode, anchorOffset, focusNode, focusOffset);
  } else if (noteSelection?.itemPath == info.itemPath) {
    // A text input took the selection too, and the overlay keeps the note range.
    restoreNoteTextSelection(store, noteSelection.itemPath, noteSelection.start, noteSelection.end, true);
  }
}

function editableItemType(ve: VisualElement): ItemType | null {
  if (isNote(ve.displayItem)) { return ItemType.Note; }
  if (isFile(ve.displayItem)) { return ItemType.File; }
  if (isText(ve.displayItem)) { return ItemType.Text; }
  if (isPassword(ve.displayItem)) { return ItemType.Password; }
  if (isPage(ve.displayItem)) { return ItemType.Page; }
  if (isTable(ve.displayItem)) { return ItemType.Table; }
  if (isComposite(ve.displayItem)) { return ItemType.Composite; }
  return null;
}

function textEditInfoForPathInfo(pathInfo: EditPathInfo): { itemPath: string, itemType: ItemType, colNum?: number | null } | null {
  const ve = VesCache.current.readNode(pathInfo.path);
  if (!ve) { return null; }

  const itemType = editableItemType(ve);
  if (itemType == null) { return null; }

  return {
    itemPath: pathInfo.path,
    itemType,
    colNum: pathInfo.type == EditElementType.Column ? pathInfo.colNumMaybe : null,
  };
}

function focusTextEditPathInfo(store: StoreContextModel, pathInfo: EditPathInfo, caretPosition: number): boolean {
  const nextTextEditInfo = textEditInfoForPathInfo(pathInfo);
  if (nextTextEditInfo == null) {
    console.warn("Could not derive text edit info for path", pathInfo.path);
    return false;
  }

  store.overlay.setTextEditInfo(store.history, nextTextEditInfo);
  const editingDomId = editPathInfoToDomId(pathInfo);
  const editingTextElement = document.getElementById(editingDomId);
  if (!editingTextElement) {
    console.warn("Could not find target text element for path", editingDomId);
    return false;
  }

  setCaretPosition(editingTextElement, caretPosition);
  editingTextElement.focus();
  if (nextTextEditInfo.itemType == ItemType.Note) {
    updateNoteTextSelectionInfoFromDom(store, false);
  }
  return true;
}

function isLinearEditableContainer(ve: VisualElement): boolean {
  return isComposite(ve.displayItem) ||
    (isPage(ve.displayItem) && asPageItem(ve.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Document);
}

function editingLinearContainerVeMaybe(store: StoreContextModel): VisualElement | null {
  const textEditInfo = store.overlay.textEditInfo();
  if (textEditInfo == null) { return null; }

  const editingVe = VesCache.current.readNode(textEditInfo.itemPath);
  if (!editingVe) { return null; }

  // The title in the header above an embedded interactive document page is not the title in the document.
  if (textEditInfo.itemType == ItemType.Page &&
    !textEditInfo.pageHeaderTitle &&
    isPage(editingVe.displayItem) &&
    asPageItem(editingVe.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Document &&
    !(asPageItem(editingVe.displayItem).flags & PageFlags.HideDocumentTitle)) {
    return editingVe;
  }

  const parentPath = VeFns.parentPath(textEditInfo.itemPath);
  if (!parentPath) { return null; }

  const parentVe = VesCache.current.readNode(parentPath);
  if (!parentVe || !isLinearEditableContainer(parentVe)) { return null; }
  return parentVe;
}

export function currentLinearEditContext(store: StoreContextModel): LinearEditContext | null {
  const textEditInfo = store.overlay.textEditInfo();
  if (textEditInfo == null) { return null; }

  const editingVe = VesCache.current.readNode(textEditInfo.itemPath);
  if (!editingVe) { return null; }

  const containerVe = editingLinearContainerVeMaybe(store);
  if (containerVe == null) { return null; }

  return {
    containerVe,
    containerPath: VeFns.veToPath(containerVe),
    editingVe,
    editingPath: textEditInfo.itemPath,
  };
}

/**
 * The paths of the blocks of the linear container being edited, in order: the document title, if shown, then every
 * child.
 */
export function structuralPathsInLinearContainer(context: LinearEditContext): Array<string> {
  const orderedPaths: Array<string> = [];
  if (isPage(context.containerVe.displayItem) &&
    asPageItem(context.containerVe.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Document &&
    !(asPageItem(context.containerVe.displayItem).flags & PageFlags.HideDocumentTitle)) {
    orderedPaths.push(context.containerPath);
  }

  const childVes = VesCache.current.readStructuralChildren(context.containerPath);
  const container = itemState.get(context.containerVe.displayItem.id);
  if (container == null) { return []; }
  // Include every model child, even blocks with no editable title or no rendered
  // node. Such blocks must remain boundaries rather than disappear from a range.
  for (const childId of asContainerItem(container).computed_children) {
    const childVe = childVes.find(ve => (ve.actualLinkItemMaybe?.id ?? VeFns.treeItem(ve).id) == childId);
    orderedPaths.push(childVe ? VeFns.veToPath(childVe) : VeFns.addVeidToPath({ itemId: childId, linkIdMaybe: null }, context.containerPath));
  }
  return orderedPaths;
}

/**
 * The notes a paragraph format command applies to: those touched by the text selection in the container being edited, or
 * otherwise the focused note. These are the container's direct children only: a range can pass over a composite in a
 * document page, but the composite's text isn't selectable from outside it, so isn't highlighted.
 */
export function noteFormatTargets(store: StoreContextModel, focusNote: NoteItem): Array<NoteItem> {
  const context = currentLinearEditContext(store);
  const selection = window.getSelection();
  if (context == null || selection == null || selection.rangeCount == 0) { return [focusNote]; }
  const range = selection.getRangeAt(0);

  const notes: Array<NoteItem> = [];
  for (const childVe of VesCache.current.readStructuralChildren(context.containerPath)) {
    const path = VeFns.veToPath(childVe);
    const element = document.getElementById(path + ":title");
    const item = itemState.get(childVe.displayItem.id);
    if (element == null || item == null || !isNote(item) || !itemCanEdit(item) || !range.intersectsNode(element)) { continue; }
    // A drag to the start of a line ends the range at the start of that note, with none of its text selected. The note
    // being edited is kept regardless, since it's the one the toolbar shows.
    if (path != context.editingPath && nodeIsInsideElement(element, range.endContainer) &&
        getTextOffsetWithinElement(element, range.endContainer, range.endOffset) == 0) { continue; }
    notes.push(asNoteItem(item));
  }
  return notes.length > 0 ? notes : [focusNote];
}

type ClampedLinearRange = {
  orderedPaths: Array<string>,
  startIndex: number,
  startOffset: number,
  endIndex: number,
  endOffset: number,
};

function liveRangeMaybe(range: AbstractRange): Range | null {
  if (range instanceof Range) { return range; }
  try {
    const result = document.createRange();
    result.setStart(range.startContainer, range.startOffset);
    result.setEnd(range.endContainer, range.endOffset);
    return result;
  } catch {
    return null;
  }
}

function elementTextLength(element: HTMLElement): number {
  return getTextOffsetWithinElement(element, element, element.childNodes.length);
}

/**
 * The blocks of the linear container being edited that a range touches, with its text offsets in the first and last.
 * Blocks are found by which titles the range intersects, as the copy handler does, and an end that isn't in any title
 * is clamped to the nearest title position inside the range. Browsers often put an end there: a triple-click, or a drag
 * released below a note's last line, ends the range on the note's wrapper just after its text (by the bottom selection
 * guard), and a drag past a note's start can begin on an overlay of the page body. Requiring both ends to be in titles
 * refused such selections though all they show selected is text. A block with no title (an image shown as a picture, a
 * divider) at either end has no text selected, so isn't part of the range. Null if the range touches no title.
 */
function clampedLinearRange(context: LinearEditContext, abstractRange: AbstractRange): ClampedLinearRange | null {
  if (abstractRange.collapsed) { return null; }
  const range = liveRangeMaybe(abstractRange);
  if (range == null) { return null; }
  const orderedPaths = structuralPathsInLinearContainer(context);
  const titles = orderedPaths.map(path => document.getElementById(path + ":title"));
  let startIndex = -1;
  let endIndex = -1;
  titles.forEach((title, i) => {
    if (title == null || !range.intersectsNode(title)) { return; }
    if (startIndex < 0) { startIndex = i; }
    endIndex = i;
  });
  if (startIndex < 0) { return null; }
  const startTitle = titles[startIndex]!;
  const endTitle = titles[endIndex]!;
  return {
    orderedPaths,
    startIndex,
    startOffset: clampedTextOffsetWithinElement(startTitle, range.startContainer, range.startOffset, elementTextLength(startTitle)),
    endIndex,
    endOffset: clampedTextOffsetWithinElement(endTitle, range.endContainer, range.endOffset, elementTextLength(endTitle)),
  };
}

/** Null unless every block of the range is a note a deletion may join or remove. */
function linearSelectionDeleteSpecMaybe(
  store: StoreContextModel,
  context: LinearEditContext,
  clamped: ClampedLinearRange,
): LinearSelectionDeleteSpec | null {
  const { orderedPaths, startIndex, endIndex } = clamped;
  for (let i = startIndex; i <= endIndex; ++i) {
    if (structuralTextNote(store, VesCache.current.readNode(orderedPaths[i]), context.containerVe) == null) {
      return null;
    }
  }
  const boundary = (index: number, offset: number): LinearSelectionBoundary =>
    ({ pathInfo: { path: orderedPaths[index], type: EditElementType.Title, colNumMaybe: null }, offset });
  return {
    context,
    orderedPaths,
    start: boundary(startIndex, clamped.startOffset),
    end: boundary(endIndex, clamped.endOffset),
    startIndex,
    endIndex,
  };
}

/**
 * Cut across notes of the linear container being edited: calls writeClipboard, then deletes from startOffset in the
 * note at startPath to endOffset in the note at endPath, joining the two as Delete does. If the range can't be deleted
 * that way, because it crosses something other than a directly editable note, nothing is written or deleted and the
 * user is told why.
 */
export function edit_cutLinearRange(
  store: StoreContextModel,
  ev: Event,
  context: LinearEditContext,
  startPath: string,
  startOffset: number,
  endPath: string,
  endOffset: number,
  writeClipboard: () => void,
): void {
  const orderedPaths = structuralPathsInLinearContainer(context);
  const startIndex = orderedPaths.indexOf(startPath);
  const endIndex = orderedPaths.indexOf(endPath);
  let deletable = startIndex >= 0 && endIndex > startIndex;
  for (let i = startIndex; deletable && i <= endIndex; ++i) {
    deletable = structuralTextNote(store, VesCache.current.readNode(orderedPaths[i]), context.containerVe) != null;
  }
  if (!deletable) {
    blockStructuralTextEvent(store, ev, STRUCTURAL_TEXT_BOUNDARY_MESSAGE);
    return;
  }
  writeClipboard();
  stopStructuralTextEvent(ev);
  const boundary = (path: string, offset: number): LinearSelectionBoundary =>
    ({ pathInfo: { path, type: EditElementType.Title, colNumMaybe: null }, offset });
  deleteLinearSelectionMaybe(store, {
    context, orderedPaths, startIndex, endIndex,
    start: boundary(startPath, startOffset),
    end: boundary(endPath, endOffset),
  });
}

const STRUCTURAL_TEXT_BOUNDARY_MESSAGE = "Only adjacent, directly editable local notes without attachments or groups can be joined or deleted together";

function stopStructuralTextEvent(ev: Event): void {
  ev.preventDefault();
  ev.stopImmediatePropagation();
}

function blockStructuralTextEvent(store: StoreContextModel, ev: Event, text: string): true {
  stopStructuralTextEvent(ev);
  // Pending input rendering must not replace the selection we just protected.
  const session = store.textEdit.activeSession();
  if (session != null) { ++session.inputRevision; }
  clearArrowKeyTracking();
  const message = { text, type: TransientMessageType.Info };
  store.overlay.toolbarTransientMessage.set(message);
  setTimeout(() => {
    if (store.overlay.toolbarTransientMessage.get() === message) {
      store.overlay.toolbarTransientMessage.set(null);
    }
  }, 3000);
  return true;
}

function linearEditorForEvent(store: StoreContextModel, ev: Event): HTMLElement | null {
  const info = store.overlay.textEditInfo();
  if (info == null || !(ev.target instanceof HTMLElement) || !ev.target.isContentEditable ||
      ev.target instanceof HTMLInputElement || ev.target instanceof HTMLTextAreaElement) { return null; }
  const element = document.getElementById(textEditElementId(info));
  if (!(element instanceof HTMLElement) ||
      (!element.contains(ev.target) && !ev.target.contains(element))) { return null; }

  // Include nested editors (e.g. table cells) when checking selection boundaries.
  // They cannot participate in a note operation, but their DOM still needs protection.
  let path: string | null = info.itemPath;
  while (path) {
    const ve = VesCache.current.readNode(path);
    if (ve == null) { return null; }
    if (isLinearEditableContainer(ve)) { return element; }
    if (isPage(ve.displayItem)) { return null; }
    path = VeFns.parentPath(path);
  }
  return null;
}

function rangeIsInsideEditor(range: AbstractRange, element: HTMLElement): boolean {
  return nodeIsInsideElement(element, range.startContainer) && nodeIsInsideElement(element, range.endContainer);
}

function guardLinearSelection(
  store: StoreContextModel,
  ev: Event,
  element: HTMLElement,
  ranges: ReadonlyArray<AbstractRange>,
  allowNoteDeletion: boolean,
): boolean {
  if (ranges.length == 1 && rangeIsInsideEditor(ranges[0], element)) { return false; }
  const context = ranges.length == 1 ? currentLinearEditContext(store) : null;
  const clamped = context == null ? null : clampedLinearRange(context, ranges[0]);
  if (context != null && clamped != null) {
    if (clamped.startIndex == clamped.endIndex &&
        document.getElementById(clamped.orderedPaths[clamped.startIndex] + ":title") === element) {
      return editClampedSelectionInEditor(store, ev, element, ranges[0], clamped, allowNoteDeletion);
    }
    if (allowNoteDeletion) {
      const spec = linearSelectionDeleteSpecMaybe(store, context, clamped);
      if (spec != null) {
        stopStructuralTextEvent(ev);
        deleteLinearSelectionMaybe(store, spec);
        return true;
      }
    }
  }
  return blockStructuralTextEvent(store, ev, allowNoteDeletion
    ? STRUCTURAL_TEXT_BOUNDARY_MESSAGE
    : "Edit one item at a time. This selection crosses an item boundary.");
}

/**
 * A range over text of the item being edited only, with an end outside its text element (see clampedLinearRange).
 * The selection is moved into the element before the edit, which contenteditable would otherwise apply to the page body,
 * removing the note's guard elements along with its text. Keys, cut and paste then go ahead on the moved selection, but
 * a beforeinput's target ranges are already fixed, so the edit is made here instead.
 */
function editClampedSelectionInEditor(
  store: StoreContextModel,
  ev: Event,
  element: HTMLElement,
  range: AbstractRange,
  clamped: ClampedLinearRange,
  deleting: boolean,
): boolean {
  const selection = window.getSelection();
  const backward = selection != null && selection.focusNode == range.startContainer &&
    selection.focusOffset == range.startOffset;
  if (backward) {
    setDirectionalTextSelection(element, clamped.endOffset, clamped.startOffset);
  } else {
    setDirectionalTextSelection(element, clamped.startOffset, clamped.endOffset);
  }
  if (store.overlay.textEditInfo()?.itemType == ItemType.Note) {
    updateNoteTextSelectionInfoFromDom(store, true);
  }
  // A range that touched the note without covering any of its text: there's nothing to delete.
  if (deleting && clamped.startOffset == clamped.endOffset) {
    stopStructuralTextEvent(ev);
    return true;
  }
  if (!(ev instanceof InputEvent) || ev.type != "beforeinput") { return false; }
  const text = deleting ? "" : ev.inputType == "insertText" || ev.inputType == "insertReplacementText" ? ev.data : null;
  if (text != null && edit_replaceNoteSelection(store, ev, text)) { return true; }
  return blockStructuralTextEvent(store, ev, "Select the text again and retry");
}

function currentSelectionRanges(): Array<Range> {
  const selection = window.getSelection();
  return selection == null ? [] : Array.from({ length: selection.rangeCount }, (_, i) => selection.getRangeAt(i));
}

function adjacentStructuralPath(context: LinearEditContext, backward: boolean): string | null {
  const paths = structuralPathsInLinearContainer(context);
  const index = paths.indexOf(context.editingPath);
  return index < 0 ? null : paths[index + (backward ? -1 : 1)] ?? null;
}

function guardLinearBoundaryDeletion(store: StoreContextModel, ev: Event, element: HTMLElement, backward: boolean): boolean {
  const ranges = currentSelectionRanges();
  if (ranges.length != 1 || !ranges[0].collapsed || !rangeIsInsideEditor(ranges[0], element)) { return false; }
  const textLength = readEditableText(element).length;
  const offset = Math.min(textLength, getTextOffsetWithinElement(element, ranges[0].startContainer, ranges[0].startOffset));
  if (backward ? offset > 0 : offset < textLength) { return false; }

  // Never let contenteditable merge DOM blocks, including nested unsupported editors.
  stopStructuralTextEvent(ev);
  const context = currentLinearEditContext(store);
  if (context == null) { return true; }
  const adjacentPath = adjacentStructuralPath(context, backward);
  if (adjacentPath == null) { return true; }
  // A document's title isn't a paragraph: the first note never joins into it, and stays there even when empty. Enter
  // at the end of the title adds a first note, but that isn't undone this way, as one keystroke would make body text
  // the title.
  if (adjacentPath == context.containerPath || context.editingPath == context.containerPath) { return true; }
  if (joinItemsMaybeHandler(store, backward)) { return true; }
  // An empty note can't be joined to a neighbour that isn't a note (a file, an image, ...), so delete it instead.
  if (textLength == 0 && (isDocumentPage(context.containerVe) || isComposite(context.containerVe.displayItem))) {
    // Never remove the last item of a document or composite, but don't complain about it either.
    if (containerHasSingleChild(context.containerVe)) { return true; }
    if (deleteEmptyLinearNoteMaybe(store, context, backward)) { return true; }
  }
  if (deleteAdjacentDividerMaybe(store, context, adjacentPath, backward)) { return true; }
  return blockStructuralTextEvent(store, ev, STRUCTURAL_TEXT_BOUNDARY_MESSAGE);
}

/**
 * Backspace at the start of a note after a divider, or Delete at the end of one before it, removes the divider, as text
 * editors do with a horizontal rule. The note keeps the caret.
 */
function deleteAdjacentDividerMaybe(
  store: StoreContextModel,
  context: LinearEditContext,
  adjacentPath: string,
  backward: boolean,
): boolean {
  const divider = structuralDivider(store, VesCache.current.readNode(adjacentPath), context.containerVe);
  const editingItem = itemState.get(context.editingVe.displayItem.id);
  const editingElement = document.getElementById(context.editingPath + ":title");
  if (divider == null || !isNote(editingItem) || !(editingElement instanceof HTMLElement)) { return false; }
  const caretPosition = backward ? 0 : readEditableText(editingElement).length;

  store.textEdit.flushActive();
  const token = store.editorHistory.begin([context.containerVe.displayItem.id, divider.id], "Delete divider");
  store.overlay.setTextEditInfo(store.history, null);
  store.history.setFocus(context.editingPath);
  itemState.delete(divider.id);
  store.editorHistory.track(server.deleteItem(divider.id));
  const collapsed = collapseSingleChildCompositeMaybe(store, context, token);
  arrangeNow(store, "linear-delete-adjacent-divider");
  if (collapsed != null) {
    focusItemInLinearContainer(store, collapsed.parentPath, editingItem!.id, caretPosition);
  } else {
    focusTextEditPathInfo(store, { path: context.editingPath, type: EditElementType.Title, colNumMaybe: null }, caretPosition);
  }
  store.editorHistory.commit(token);
  return true;
}

function isDocumentPage(ve: VisualElement): boolean {
  return isPage(ve.displayItem) && asPageItem(ve.displayItem).arrangeAlgorithm == ArrangeAlgorithm.Document;
}

function containerHasSingleChild(containerVe: VisualElement): boolean {
  const container = itemState.get(containerVe.displayItem.id);
  return container != null && asContainerItem(container).computed_children.length <= 1;
}

/** Nearest item in the document that can take the caret, preferring the deletion direction. */
function caretTargetAfterRemovingLinearPath(context: LinearEditContext, backward: boolean): { path: string, caretPosition: number } | null {
  const paths = structuralPathsInLinearContainer(context);
  const index = paths.indexOf(context.editingPath);
  if (index < 0) { return null; }
  const before = paths.slice(0, index).reverse().map(path => ({ path, atEnd: true }));
  const after = paths.slice(index + 1).map(path => ({ path, atEnd: false }));
  for (const candidate of backward ? [...before, ...after] : [...after, ...before]) {
    const pathInfo = { path: candidate.path, type: EditElementType.Title, colNumMaybe: null };
    if (textEditInfoForPathInfo(pathInfo) == null || document.getElementById(editPathInfoToDomId(pathInfo)) == null) { continue; }
    const textLength = textLengthForPath(candidate.path);
    if (textLength == null) { continue; }
    return { path: candidate.path, caretPosition: candidate.atEnd ? textLength : 0 };
  }
  return null;
}

function deleteEmptyLinearNoteMaybe(store: StoreContextModel, context: LinearEditContext, backward: boolean): boolean {
  const note = structuralTextNote(store, context.editingVe, context.containerVe);
  if (note == null) { return false; }
  store.textEdit.flushActive();
  if (note.title != "") { return false; }

  const target = caretTargetAfterRemovingLinearPath(context, backward);
  const token = store.editorHistory.begin([context.containerVe.displayItem.id, note.id], "Delete paragraph");
  store.overlay.setTextEditInfo(store.history, null);
  // Move focus off the note before reactive reads occur.
  store.history.setFocus(target?.path ?? context.containerPath);
  itemState.delete(note.id);
  store.editorHistory.track(server.deleteItem(note.id));
  const collapsed = collapseSingleChildCompositeMaybe(store, context, token);
  arrangeNow(store, "linear-delete-empty-note");
  if (collapsed != null) {
    // The only possible target was the composite's other child, which is now in the composite's parent.
    if (target != null) { focusItemInLinearContainer(store, collapsed.parentPath, collapsed.childId, target.caretPosition); }
  } else if (target != null) {
    focusTextEditPathInfo(store, { path: target.path, type: EditElementType.Title, colNumMaybe: null }, target.caretPosition);
  }
  store.editorHistory.commit(token);
  return true;
}

/**
 * Replaces a composite left with one child by that child, as dragging items out of a composite does. The caller has
 * already removed the other children locally. Returns where the child went, or null if the composite was kept.
 */
function collapseSingleChildCompositeMaybe(
  store: StoreContextModel,
  context: LinearEditContext,
  token: HistoryToken | null,
): { parentPath: string, childId: string } | null {
  if (!isComposite(context.containerVe.displayItem)) { return null; }
  const compositeItem = asCompositeItem(itemState.get(context.containerVe.displayItem.id)!);
  const parentPath = VeFns.parentPath(context.containerPath);
  const parentVe = parentPath ? VesCache.current.readNode(parentPath) : null;
  const child = compositeItem.computed_children.length == 1 ? itemState.get(compositeItem.computed_children[0]) : null;
  if (child == null || !isPositionalItem(child) || !itemCanMove(child) ||
      CompositeFns.hasOwnTitle(compositeItem) || GroupFns.effectiveGroupId(compositeItem) != null ||
      compositeItem.computed_attachments.length > 0 || !itemCanMove(compositeItem) ||
      !itemCanMove(context.containerVe.displayItem) ||
      compositeItem.relationshipToParent != RelationshipToParent.Child ||
      parentVe == null || parentPath == null ||
      parentVe.displayItem.id != compositeItem.parentId || !structuralTextContainerIsEditable(store, parentVe)) {
    return null;
  }

  store.editorHistory.include(token, child.id);
  store.editorHistory.include(token, compositeItem.parentId);
  itemState.moveToNewParent(child, compositeItem.parentId, RelationshipToParent.Child, compositeItem.ordering);
  asPositionalItem(child).spatialPositionGr = compositeItem.spatialPositionGr;
  if (isXSizableItem(child)) { asXSizableItem(child).spatialWidthGr = compositeItem.spatialWidthGr; }
  child.pinnedTo = compositeItem.pinnedTo;
  // Queue the parent change now, even if a text autosave is in flight.
  // Deleting the composite before that move reaches the server would fail
  // because the server would still see its surviving child inside it.
  store.textEdit.saveItem(child, false);
  const saveMove = server.updateItem(child);
  store.history.setFocus(parentPath);
  itemState.delete(compositeItem.id);
  void store.editorHistory.track(saveMove.then(() => server.deleteItem(compositeItem.id)))
    .catch(error => console.warn("Failed to persist composite collapse:", error));
  return { parentPath, childId: child.id };
}

/** Whether Enter splits the document page title being edited into a first note. */
function enterSplitsDocumentTitle(store: StoreContextModel, context: LinearEditContext | null): boolean {
  return context != null && store.overlay.textEditInfo()?.colNum == null &&
    context.editingPath == context.containerPath && isPage(context.containerVe.displayItem) &&
    structuralTextContainerIsEditable(store, context.containerVe);
}

/**
 * The titles of items other than notes (files, pages, composites, tables, ...) are labels: Enter finishes renaming
 * without splitting the item. Inside a document page or composite, the key goes to the container's contenteditable
 * rather than to the title, so the title's own Enter handling never runs and this has to.
 */
function commitTitleOnEnterMaybe(store: StoreContextModel, ev: Event): boolean {
  const info = store.overlay.textEditInfo();
  if (info == null || info.itemType == ItemType.Note || info.colNum != null ||
      enterSplitsDocumentTitle(store, currentLinearEditContext(store))) { return false; }
  stopStructuralTextEvent(ev);
  commitActiveTextEdit(store, true, "linear-title-enter-commit");
  return true;
}

function guardLinearEnter(store: StoreContextModel, ev: Event): boolean {
  const context = currentLinearEditContext(store);
  const info = store.overlay.textEditInfo();
  if (enterSplitsDocumentTitle(store, context) ||
      (context != null && info?.colNum == null && structuralTextNote(store, context.editingVe, context.containerVe) != null)) { return false; }
  if (commitTitleOnEnterMaybe(store, ev)) { return true; }
  return blockStructuralTextEvent(store, ev, "This item cannot be split into paragraphs. Use an editable note without attachments.");
}

function historyHandlesEvent(store: StoreContextModel, ev: Event): boolean {
  const target = ev.target instanceof Element ? ev.target : null;
  const editor = textEditElementForEvent(store, ev);
  if (editor && historyOwnsTextEdit(store.overlay.textEditInfo())) { return true; }
  if (target?.closest("input, textarea, select, [contenteditable='true']")) { return false; }
  return store.editorHistory.undoLabel() != null || store.editorHistory.redoLabel() != null;
}

/** Capture before local item handlers or native contenteditable can alter structure. */
export function edit_structuralKeyDownGuard(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (store.editorHistory.busy()) { stopStructuralTextEvent(ev); return true; }
  if (edit_compositionKeyGuard(store, ev)) { return true; }
  const key = ev.key.toLowerCase();
  if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && (key == "z" || (ev.ctrlKey && key == "y")) && historyHandlesEvent(store, ev)) {
    stopStructuralTextEvent(ev);
    void (key == "y" || ev.shiftKey ? store.editorHistory.redo() : store.editorHistory.undo());
    return true;
  }
  if (["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(ev.key)) { store.editorHistory.breakGroup(); }
  if (ev.defaultPrevented) { return false; }
  if (ev.key == "Enter") {
    if (ev.shiftKey && insertNoteLineBreak(store, ev)) { return true; }
    if (!ev.shiftKey && exitEmptyNoteList(store, ev)) { return true; }
  }
  if (changeListIndentFromTabKey(store, ev)) { return true; }
  if (ev.key == "Backspace" && !ev.ctrlKey && !ev.metaKey && !ev.altKey && outdentListNoteFromStart(store, ev)) { return true; }
  const element = linearEditorForEvent(store, ev);
  if (element == null || ev.defaultPrevented) { return false; }
  const deleting = ev.key == "Backspace" || ev.key == "Delete";
  const typing = ev.key.length == 1 && ((!ev.ctrlKey && !ev.metaKey) || ev.getModifierState("AltGraph"));
  if (!deleting && !typing && ev.key != "Enter") { return false; }
  if (guardLinearSelection(store, ev, element, currentSelectionRanges(), deleting)) { return true; }
  if (deleting) { return guardLinearBoundaryDeletion(store, ev, element, ev.key == "Backspace"); }
  return ev.key == "Enter" && guardLinearEnter(store, ev);
}

export function edit_structuralBeforeInputGuard(store: StoreContextModel, ev: InputEvent): void {
  if (store.editorHistory.busy()) { stopStructuralTextEvent(ev); return; }
  if ((ev.inputType == "historyUndo" || ev.inputType == "historyRedo") && historyHandlesEvent(store, ev)) {
    stopStructuralTextEvent(ev);
    void (ev.inputType == "historyRedo" ? store.editorHistory.redo() : store.editorHistory.undo());
    return;
  }
  const activeElement = textEditElementForEvent(store, ev);
  // Native formatting would change only the DOM; use the recorded note command.
  if (activeElement && (ev.inputType == "formatBold" || ev.inputType == "formatItalic")) {
    stopStructuralTextEvent(ev);
    if (store.overlay.textEditInfo()?.itemType == ItemType.Note) {
      updateNoteTextSelectionInfoFromDom(store, true);
      toggleActiveNoteInlineMark(store, ev.inputType == "formatBold" ? NoteInlineMarkFlags.Bold : NoteInlineMarkFlags.Italic);
    }
    return;
  }
  if (activeElement) { store.textEdit.beforeInput(activeElement, ev.inputType); }
  if (ev.defaultPrevented) { return; }
  const composing = ev.isComposing || store.textEdit.activeSession()?.isComposing;
  if (!composing) {
    if (ev.inputType == "insertLineBreak" && insertNoteLineBreak(store, ev)) { return; }
    if (ev.inputType == "insertParagraph" && exitEmptyNoteList(store, ev)) { return; }
    if (ev.inputType == "deleteContentBackward" && outdentListNoteFromStart(store, ev)) { return; }
  }
  const element = linearEditorForEvent(store, ev);
  if (element == null || ev.defaultPrevented) { return; }
  const deleting = !composing && (ev.inputType == "deleteContentBackward" || ev.inputType == "deleteContentForward" || ev.inputType == "deleteContent");
  if (guardLinearSelection(store, ev, element, currentSelectionRanges(), deleting)) { return; }
  // Word/line deletion and mobile input may target more than the visible selection.
  const targetRanges = ev.getTargetRanges?.() ?? [];
  if (targetRanges.length > 0 && guardLinearSelection(store, ev, element, targetRanges, deleting)) { return; }
  if (composing) { return; }
  if (ev.inputType == "insertFromDrop" || ev.inputType == "deleteByDrag") {
    blockStructuralTextEvent(store, ev, "Move text within one item using cut and paste");
    return;
  }
  if (ev.inputType.startsWith("delete") && (ev.inputType.endsWith("Backward") || ev.inputType.endsWith("Forward"))) {
    guardLinearBoundaryDeletion(store, ev, element, ev.inputType.endsWith("Backward"));
  } else if (ev.inputType == "insertParagraph" || ev.inputType == "insertLineBreak") {
    if (guardLinearEnter(store, ev)) { return; }
    stopStructuralTextEvent(ev);
    enterKeyHandler(store);
  }
}

/** Shift+Enter: a line break in the note being edited, refused where the note is shown on one line. */
function insertNoteLineBreak(store: StoreContextModel, ev: Event): boolean {
  const info = store.overlay.textEditInfo();
  const noteVe = info?.itemType == ItemType.Note && info.colNum == null && textEditElementForEvent(store, ev) != null
    ? VesCache.current.readNode(info.itemPath)
    : null;
  const refusal = noteVe == null ? null : noteLineBreakRefusal(noteVe);
  if (refusal != null) { return blockStructuralTextEvent(store, ev, refusal); }
  return edit_replaceNoteSelection(store, ev, "\n");
}

export function edit_structuralClipboardGuard(store: StoreContextModel, ev: ClipboardEvent): boolean {
  if (store.editorHistory.busy()) { stopStructuralTextEvent(ev); return true; }
  const element = linearEditorForEvent(store, ev);
  return element != null && guardLinearSelection(store, ev, element, currentSelectionRanges(), false);
}

export function edit_structuralDropGuard(store: StoreContextModel, ev: DragEvent): void {
  if (store.editorHistory.busy()) { stopStructuralTextEvent(ev); return; }
  if (linearEditorForEvent(store, ev) != null) {
    blockStructuralTextEvent(store, ev, "Move text within one item using cut and paste");
  }
}

function deleteLinearSelectionMaybe(store: StoreContextModel, deleteSpec: LinearSelectionDeleteSpec): boolean {
  const startPath = deleteSpec.start.pathInfo.path;
  const endPath = deleteSpec.end.pathInfo.path;
  const startNote = structuralTextNote(store, VesCache.current.readNode(startPath), deleteSpec.context.containerVe);
  const endNote = structuralTextNote(store, VesCache.current.readNode(endPath), deleteSpec.context.containerVe);
  if (startNote == null || endNote == null) { return false; }
  store.textEdit.flushActive();
  const token = store.editorHistory.begin([
    deleteSpec.context.containerVe.displayItem.id,
    ...deleteSpec.orderedPaths.slice(deleteSpec.startIndex, deleteSpec.endIndex + 1).map(path => VeFns.veidFromPath(path).itemId),
  ], "Delete paragraphs");
  // Finish the active session before changing or deleting its model item.
  store.overlay.setTextEditInfo(store.history, null);
  const startText = startNote.title;
  const endText = endNote.title;

  const startOffset = Math.max(0, Math.min(deleteSpec.start.offset, startText.length));
  const endOffset = Math.max(0, Math.min(deleteSpec.end.offset, endText.length));
  const mergedText = startText.substring(0, startOffset) + endText.substring(endOffset);

  const pathsToDelete = deleteSpec.orderedPaths.slice(deleteSpec.startIndex + 1, deleteSpec.endIndex + 1);
  // Keep the first paragraph even when the entire selection is removed. The
  // user can keep typing, and the container never loses its last editing target.
  const prefix = startText.substring(0, startOffset);
  const suffix = endText.substring(endOffset);
  startNote.inlineMarks = concatNoteInlineMarks(
    splitNoteInlineMarks(startNote.inlineMarks, startText, startOffset)[0], prefix,
    splitNoteInlineMarks(endNote.inlineMarks, endText, endOffset)[1], suffix,
  );
  startNote.urls = concatNoteUrls(
    splitNoteUrls(startNote.urls, startText, startOffset)[0], prefix,
    splitNoteUrls(endNote.urls, endText, endOffset)[1], suffix,
  );
  startNote.title = mergedText;
  NoteFns.ensureTitleUrl(startNote);
  store.textEdit.saveItem(startNote, true);

  // Move focus off any soon-to-be-deleted note before reactive reads occur.
  store.history.setFocus(startPath);

  for (const path of pathsToDelete) {
    if (path == deleteSpec.context.containerPath) { continue; }
    const item = itemState.get(VeFns.veidFromPath(path).itemId);
    if (item == null) { continue; }
    itemState.delete(item.id);
    store.editorHistory.track(server.deleteItem(item.id));
  }

  // As for a join, a composite left with one item is replaced by it.
  const collapsed = collapseSingleChildCompositeMaybe(store, deleteSpec.context, token);
  arrangeNow(store, "linear-delete-selection");
  if (collapsed != null) {
    focusItemInLinearContainer(store, collapsed.parentPath, startNote.id, startOffset);
  } else {
    focusTextEditPathInfo(store, deleteSpec.start.pathInfo, startOffset);
  }
  store.editorHistory.commit(token);
  return true;
}

function isCaretOnBoundaryLine(textElement: HTMLElement, caretPosition: number, key: string): boolean {
  const currentLineRect = getCaretLineRect(textElement, caretPosition);
  const boundaryLineRect = key == "ArrowUp"
    ? getCaretLineRect(textElement, 0)
    : getCaretLineRect(textElement, textElement.textContent?.length ?? 0);
  const TOLERANCE_PX = 1;
  const isBoundary = key == "ArrowUp"
    ? currentLineRect.top <= boundaryLineRect.top + TOLERANCE_PX
    : currentLineRect.bottom >= boundaryLineRect.bottom - TOLERANCE_PX;
  return isBoundary;
}

function isLinearBoundaryNavigationKey(key: string): key is LinearBoundaryNavigationKey {
  return key == "ArrowUp" || key == "ArrowDown" || key == "ArrowLeft" || key == "ArrowRight";
}

function isHorizontalBoundaryNavigationKey(key: LinearBoundaryNavigationKey): boolean {
  return key == "ArrowLeft" || key == "ArrowRight";
}

function linearBoundaryNavigationMovesBackward(key: LinearBoundaryNavigationKey): boolean {
  return key == "ArrowUp" || key == "ArrowLeft";
}

function shouldKeepNativeHorizontalArrowBehavior(
  key: LinearBoundaryNavigationKey,
  modifiers: LinearBoundaryNavigationModifiers,
): boolean {
  return isHorizontalBoundaryNavigationKey(key) &&
    (modifiers.shiftKey || modifiers.altKey || modifiers.ctrlKey || modifiers.metaKey);
}

function currentSelectionIsCollapsed(): boolean {
  const selection = window.getSelection();
  return selection != null && selection.rangeCount > 0 && selection.isCollapsed;
}

function isCaretAtHorizontalBoundary(textElement: HTMLElement, caretPosition: number, key: LinearBoundaryNavigationKey): boolean {
  const textLength = readEditableText(textElement).length;
  const isBoundary = key == "ArrowLeft"
    ? caretPosition <= 0
    : caretPosition >= textLength;
  return isBoundary;
}

function isCaretAtLinearBoundary(textElement: HTMLElement, caretPosition: number, key: LinearBoundaryNavigationKey): boolean {
  if (key == "ArrowUp" || key == "ArrowDown") {
    return isCaretOnBoundaryLine(textElement, caretPosition, key);
  }
  return isCaretAtHorizontalBoundary(textElement, caretPosition, key);
}

/**
 * The paths of the titles the arrow keys move between around the item being edited, in reading order. A composite is
 * read through, its title (if shown) and then its children, so a composite in a document page sits between the
 * document's blocks before and after it. Null when the item isn't in a document page or composite, or is the title of
 * one, the only block where the arrow keys move between items.
 */
function linearNavigationPaths(store: StoreContextModel): Array<string> | null {
  const info = store.overlay.textEditInfo();
  if (info == null) { return null; }
  let rootVe = editingLinearContainerVeMaybe(store);
  if (rootVe == null) {
    // A composite's own title, when the composite isn't in a document page.
    const editingVe = VesCache.current.readNode(info.itemPath);
    if (editingVe == null || info.itemType != ItemType.Composite || !isComposite(editingVe.displayItem)) { return null; }
    rootVe = editingVe;
  }
  if (isComposite(rootVe.displayItem)) {
    const parentPath = VeFns.parentPath(VeFns.veToPath(rootVe));
    const parentVe = parentPath ? VesCache.current.readNode(parentPath) : null;
    if (parentVe != null && isDocumentPage(parentVe)) { rootVe = parentVe; }
  }

  const paths: Array<string> = [];
  const addComposite = (compositeVe: VisualElement) => {
    const compositePath = VeFns.veToPath(compositeVe);
    if (CompositeFns.showTitle(asCompositeItem(compositeVe.displayItem))) { paths.push(compositePath); }
    // A collapsed composite doesn't arrange its children, so only its title is reached.
    for (const childVe of VesCache.current.readStructuralChildren(compositePath)) {
      if (editableItemType(childVe) != null && !isComposite(childVe.displayItem)) { paths.push(VeFns.veToPath(childVe)); }
    }
  };
  const rootPath = VeFns.veToPath(rootVe);
  if (isComposite(rootVe.displayItem)) {
    addComposite(rootVe);
    return paths;
  }
  if (!(asPageItem(rootVe.displayItem).flags & PageFlags.HideDocumentTitle)) { paths.push(rootPath); }
  for (const childVe of VesCache.current.readStructuralChildren(rootPath)) {
    if (isComposite(childVe.displayItem)) {
      addComposite(childVe);
    } else if (editableItemType(childVe) != null) {
      paths.push(VeFns.veToPath(childVe));
    }
  }
  return paths;
}

function textLengthForPath(path: string): number | null {
  const targetVe = VesCache.current.readNode(path);
  if (targetVe == null || editableItemType(targetVe) == null) { return null; }

  const item = itemState.get(VeFns.veidFromPath(path).itemId);
  if (item == null) { return null; }
  if (isPassword(item)) { return asPasswordItem(item).text.length; }
  return asTitledItem(item).title.length;
}

function targetCaretPositionForLinearBoundaryNavigation(
  targetPath: string,
  key: LinearBoundaryNavigationKey,
  textElement: HTMLElement,
  caretPosition: number,
): number {
  if (key == "ArrowLeft") {
    return textLengthForPath(targetPath) ?? Number.MAX_SAFE_INTEGER;
  }
  if (key == "ArrowRight") { return 0; }

  const fallbackPosition = key == "ArrowDown"
    ? 0
    : textLengthForPath(targetPath) ?? Number.MAX_SAFE_INTEGER;
  const targetElement = document.getElementById(targetPath + ":title");
  if (!(targetElement instanceof HTMLElement) || readEditableText(targetElement) == "") {
    return fallbackPosition;
  }

  const sourceTextLength = textElement.textContent?.length ?? 0;
  const sourceLineRect = getCaretLineRect(textElement, caretPosition);
  const sourceCaretXPx = caretPosition >= sourceTextLength
    ? sourceLineRect.right
    : sourceLineRect.left;
  const targetBoundaryPosition = key == "ArrowDown"
    ? 0
    : targetElement.textContent?.length ?? 0;
  const targetBoundaryLineRect = getCaretLineRect(targetElement, targetBoundaryPosition);

  return closestCaretPositionToClientPx(targetElement, {
    x: sourceCaretXPx,
    y: targetBoundaryLineRect.top + targetBoundaryLineRect.height / 2,
  });
}

function itemPathInLinearContainer(itemId: string, containerPath: string): string | null {
  const veid = { itemId, linkIdMaybe: null };
  const allVes = VesCache.current.findNodes(veid);
  const targetVe = allVes.find(ve => VeFns.parentPath(VeFns.veToPath(ve)) === containerPath);
  return targetVe ? VeFns.veToPath(targetVe) : null;
}

export function focusItemInLinearContainer(
  store: StoreContextModel,
  containerPath: string,
  itemId: string,
  caretPosition: number,
): boolean {
  const itemPath = itemPathInLinearContainer(itemId, containerPath);
  if (itemPath == null) {
    console.error("Could not find item visual element in the current linear container context");
    return false;
  }

  return focusTextEditPathInfo(store, {
    path: itemPath,
    type: EditElementType.Title,
    colNumMaybe: null,
  }, caretPosition);
}

export function splitDocumentTitleToFirstNote(
  store: StoreContextModel,
  documentPageVe: VisualElement,
  titleElement: HTMLElement,
): boolean {
  if (!isPage(documentPageVe.displayItem)) { return false; }
  const pageItem = itemState.get(documentPageVe.displayItem.id);
  if (pageItem == null || !isPage(pageItem)) { return false; }
  const page = asPageItem(pageItem);
  if (page.arrangeAlgorithm != ArrangeAlgorithm.Document ||
      (page.flags & PageFlags.HideDocumentTitle) ||
      page.clientOnly === true ||
      !structuralTextContainerIsEditable(store, documentPageVe)) {
    return false;
  }

  const titleText = trimNewline(titleElement.innerText);
  const selection = textSelectionOffsets(titleElement);
  if (selection == null || store.textEdit.activeSession()?.isComposing) { return false; }
  const start = Math.min(selection.anchor, selection.focus, titleText.length);
  const end = Math.min(Math.max(selection.anchor, selection.focus), titleText.length);
  const beforeText = titleText.substring(0, start);
  const afterText = titleText.substring(end);

  store.textEdit.flushActive();
  const token = store.editorHistory.begin([page.id], "Split document title");
  // Keep focus on the document page, not the current page, as for splitting a note.
  store.overlay.setTextEditInfo(store.history, null, true);
  page.title = beforeText;
  store.textEdit.saveItem(page, true);

  const note = NoteFns.create(
    page.ownerId,
    page.id,
    RelationshipToParent.Child,
    afterText,
    itemState.newOrderingAtBeginningOfChildren(page.id),
  );
  store.editorHistory.include(token, note.id);
  itemState.add(note);
  store.editorHistory.track(server.addItem(note, null));
  arrangeNow(store, "document-title-enter-create-first-note");
  focusItemInLinearContainer(store, VeFns.veToPath(documentPageVe), note.id, 0);
  store.editorHistory.commit(token);
  return true;
}

/**
 * Appends an empty note to the end of a document page and places the caret in it.
 */
export function appendEmptyNoteToDocumentPage(
  store: StoreContextModel,
  documentPageVe: VisualElement,
): boolean {
  if (!isPage(documentPageVe.displayItem)) { return false; }
  const pageItem = itemState.get(documentPageVe.displayItem.id);
  if (pageItem == null || !isPage(pageItem)) { return false; }
  const page = asPageItem(pageItem);
  if (page.arrangeAlgorithm != ArrangeAlgorithm.Document ||
      !structuralTextContainerIsEditable(store, documentPageVe)) {
    return false;
  }

  store.textEdit.flushActive();
  const token = store.editorHistory.begin([page.id], "Append document note");
  store.overlay.setTextEditInfo(store.history, null);
  // Not the current page, as for splitting a note.
  store.history.setFocus(VeFns.veToPath(documentPageVe));
  const note = NoteFns.create(
    page.ownerId,
    page.id,
    RelationshipToParent.Child,
    "",
    itemState.newOrderingAtEndOfChildren(page.id),
  );
  store.editorHistory.include(token, note.id);
  itemState.add(note);
  store.editorHistory.track(server.addItem(note, null));
  arrangeNow(store, "document-append-empty-note");
  focusItemInLinearContainer(store, VeFns.veToPath(documentPageVe), note.id, 0);
  store.editorHistory.commit(token);
  return true;
}

function maybeBuildLinearBoundaryNavigation(
  store: StoreContextModel,
  key: string,
  textElement: HTMLElement,
  caretPosition: number,
  modifiers: LinearBoundaryNavigationModifiers,
): PendingBoundaryNavigation | null {
  if (!isLinearBoundaryNavigationKey(key)) { return null; }
  const editingPath = store.overlay.textEditInfo()?.itemPath;
  const paths = linearNavigationPaths(store);
  if (editingPath == null || paths == null) { return null; }
  if (shouldKeepNativeHorizontalArrowBehavior(key, modifiers)) { return null; }
  if (isHorizontalBoundaryNavigationKey(key) && !currentSelectionIsCollapsed()) { return null; }
  if (!isCaretAtLinearBoundary(textElement, caretPosition, key)) { return null; }

  const index = paths.indexOf(editingPath);
  if (index < 0) { return null; }
  const targetPath = paths[index + (linearBoundaryNavigationMovesBackward(key) ? -1 : 1)];
  if (targetPath == null) {
    // A document page or composite being edited is one contenteditable, so native movement past its first or last
    // block would leave the editing element and be reverted. Move to the start or end of the text instead.
    const parentPath = VeFns.parentPath(editingPath);
    const parentVe = parentPath ? VesCache.current.readNode(parentPath) : null;
    if ((key != "ArrowUp" && key != "ArrowDown") || parentVe == null || !isLinearEditableContainer(parentVe)) { return null; }
    return {
      targetPath: editingPath,
      targetCaretPosition: key == "ArrowUp" ? 0 : readEditableText(textElement).length,
    };
  }

  return {
    targetPath,
    targetCaretPosition: targetCaretPositionForLinearBoundaryNavigation(targetPath, key, textElement, caretPosition),
  };
}

function clearArrowKeyTracking(): void {
  arrowKeyDown_caretPosition = null;
  arrowKeyDown_element = null;
  arrowKeyDown_pendingBoundaryNavigation = null;
}

function applyLinearBoundaryNavigation(store: StoreContextModel, navigation: PendingBoundaryNavigation): boolean {
  arrowKeyDown_pendingBoundaryNavigation = navigation;
  if (store.overlay.textEditInfo()?.itemPath != navigation.targetPath) {
    persistCurrentEditTarget(store);
  }
  const didFocus = focusTextEditPathInfo(store, {
    path: navigation.targetPath,
    type: EditElementType.Title,
    colNumMaybe: null,
  }, navigation.targetCaretPosition);
  clearArrowKeyTracking();
  return didFocus;
}

export function textEditSelectionChangeListener(store: StoreContextModel) {
  if (store.textEdit.activeSession()?.isComposing) { return; }
  if (arrowKeyDown_pendingBoundaryNavigation != null) {
    return;
  }

  if (arrowKeyDown_element != null) {
    try {
      getCurrentCaretVeInfo();
    } catch (e) {
      setCaretPosition(arrowKeyDown_element!, arrowKeyDown_caretPosition!);
    }
  }

  updateNoteTextSelectionInfoFromDom(store, true);
}

export const edit_beforeInputHandler = (store: StoreContextModel, ev: InputEvent) => {
  if (ev.isComposing || store.textEdit.activeSession()?.isComposing) { return; }
  const target = activeNoteTextEditTarget(store);
  if (target == null) {
    beforeInputNoteTypingFlags = null;
    return;
  }

  updateNoteTextSelectionInfoFromDom(store, true);
  beforeInputNoteTypingFlags = {
    itemPath: target.itemPath,
    flags: store.overlay.noteTextSelectionInfo.get()?.typingFlags ?? 0,
  };
}

export function toggleActiveNoteInlineMark(store: StoreContextModel, flag: NoteInlineMarkFlags): void {
  if (store.textEdit.activeSession()?.isComposing) { return; }
  const target = activeNoteTextEditTarget(store);
  if (target == null) { return; }
  const item = itemState.get(VeFns.veidFromPath(target.itemPath).itemId);
  if (item == null || !isNote(item)) { return; }
  const note = asNoteItem(item);

  const ranges = currentSelectionRanges();
  if (ranges.length == 1 && !ranges[0].collapsed && !rangeIsInsideEditor(ranges[0], target.element)) {
    // The spans are read from the note titles, so the typed text must be in the note being edited first.
    store.textEdit.flushActive();
    const spans = linearSelectionNoteSpans(store, target.element, ranges[0]);
    if (spans != null && spans.some(span => span.note.id != note.id)) {
      toggleInlineMarkAcrossNotes(store, spans, flag);
      return;
    }
  }

  const selection = textSelectionOffsets(target.element);
  const backward = selection != null && selection.anchor > selection.focus;
  updateNoteTextSelectionInfoFromDom(store, true);
  const selectionInfo = store.overlay.noteTextSelectionInfo.get();
  if (selectionInfo == null || selectionInfo.itemPath != target.itemPath) { return; }

  if (selectionInfo.start == selectionInfo.end) {
    store.editorHistory.breakGroup();
    const typingFlags = selectionInfo.typingFlags ^ flag;
    store.overlay.noteTextSelectionInfo.set({ ...selectionInfo, typingFlags });
    restoreNoteTextSelection(store, target.itemPath, selectionInfo.start, selectionInfo.end, true);
    store.touchToolbar();
    return;
  }

  store.textEdit.flushActive();
  const token = store.editorHistory.begin([note.id], "Format text");
  note.inlineMarks = toggleNoteInlineMarkFlag(note.inlineMarks, note.title, selectionInfo.start, selectionInfo.end, flag);
  const typingFlags = noteInlineFlagsForRange(note.inlineMarks, note.title, selectionInfo.start, selectionInfo.end);
  store.overlay.noteTextSelectionInfo.set({ ...selectionInfo, typingFlags });
  store.textEdit.saveItem(note, true);
  arrangeNow(store, "toolbar-note-inline-mark");
  restoreNoteTextSelection(store, target.itemPath, selectionInfo.start, selectionInfo.end, false, backward);
  renderEditedNoteText(store);
  store.editorHistory.commit(token);
}

/**
 * The edited note's text is rendered by its editor, which skips a render while the selection reaches outside the note
 * (as a triple-click's does) so a background render can't disturb it. A format command renders it regardless.
 */
function renderEditedNoteText(store: StoreContextModel): void {
  const target = activeNoteTextEditTarget(store);
  const item = target == null ? null : itemState.get(VeFns.veidFromPath(target.itemPath).itemId);
  if (target == null || item == null || !isNote(item)) { return; }
  reconcileNoteEditableDom(target.element, asNoteItem(item), true);
}

function toggleInlineMarkAcrossNotes(store: StoreContextModel, spans: Array<NoteTextSpan>, flag: NoteInlineMarkFlags): void {
  // As within one note, the mark is removed only if all of the selected text has it.
  const add = spans.some(span =>
    (noteInlineFlagsForRange(span.note.inlineMarks, span.note.title, span.start, span.end) & flag) == 0);
  const selection = captureEditorSelection(store);
  applyEditorFormatCommand(store, spans.map(span => span.note), "Format text", () => {
    for (const span of spans) {
      span.note.inlineMarks = setNoteInlineMarkFlag(span.note.inlineMarks, span.note.title, span.start, span.end, flag, add);
    }
  });
  restoreEditorSelection(store, selection);
  renderEditedNoteText(store);
  updateNoteTextSelectionInfoFromDom(store, false);
}

/**
 * Tab while editing an item title in a table (a row, or an attachment of a row) moves to the cell to the right, if that
 * column is shown. An empty cell gets a new note.
 */
export function edit_tableTabKeyHandler(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (ev.key != "Tab" || ev.shiftKey || ev.ctrlKey || ev.metaKey || ev.altKey) { return false; }
  const info = store.overlay.textEditInfo();
  if (info == null || info.colNum != null) { return false; }
  const editingVe = VesCache.current.readNode(info.itemPath);
  if (editingVe == null || !isTitledItem(editingVe.displayItem) ||
      !(editingVe.flags & VisualElementFlags.InsideTable) || editingVe.col == null) { return false; }

  const rowPath = editingVe.flags & VisualElementFlags.Attachment ? editingVe.parentPath : info.itemPath;
  const rowVe = rowPath ? VesCache.current.readNode(rowPath) : null;
  if (rowVe == null || !isAttachmentsItem(rowVe.displayItem)) { return false; }
  let tableVe: VisualElement | null = rowVe;
  while (tableVe != null && !isTableView(tableVe)) {
    tableVe = tableVe.parentPath ? VesCache.current.readNode(tableVe.parentPath) ?? null : null;
  }
  if (tableVe == null) { return false; }

  const targetCol = editingVe.col + 1;
  if (targetCol >= TableFns.visibleColumnCount(tableVe)) { return false; }
  ev.preventDefault();
  ev.stopPropagation();

  // Finish the edit first. In a table ordered by title that re-sorts and may scroll, which renders the row in another
  // element, so the target cell is read after that or the new editor would be focused in an element that is replaced.
  commitActiveTextEdit(store, false, "table-tab-exit-edit");
  const arrangedRowVe = VesCache.current.readNode(rowPath!);
  if (arrangedRowVe == null) { return true; }

  const mapping = tabularRow(
    asTabularItem(tableVe.displayItem), VeFns.treeItem(arrangedRowVe), asAttachmentsItem(arrangedRowVe.displayItem),
  );
  const target = mapping.cells[targetCol];
  if (target == null || target.kind == "row") { return true; }
  if (target.kind != "attachment") {
    createNoteInTableCellAndEdit(store, arrangedRowVe, target);
    return true;
  }

  const targetVe = VesCache.current.readAttachments(rowPath!).find(ve => ve.col == targetCol);
  if (targetVe == null) { return true; }
  if (isNote(targetVe.displayItem)) {
    NoteFns.handleClick(targetVe, store, true, true);
  } else {
    store.history.setFocus(VeFns.veToPath(targetVe));
    arrangeNow(store, "table-tab-focus");
  }
  return true;
}

/**
 * Tab while editing a column heading (of a table item or a table page) moves the edit to the next heading, Shift+Tab to
 * the previous one, with the caret at the end as for Tab between cells. Nothing happens past the first or last heading
 * shown: there is no other heading to go to, and leaving the edit would be surprising mid-sequence.
 */
export function edit_tableColumnHeaderTabKeyHandler(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (ev.key != "Tab" || ev.ctrlKey || ev.metaKey || ev.altKey) { return false; }
  const info = store.overlay.textEditInfo();
  if (info == null || info.colNum == null) { return false; }
  ev.preventDefault();
  ev.stopPropagation();

  const ve = VesCache.current.readNode(info.itemPath);
  if (ve == null) { return true; }
  const itemType = info.itemType;
  const targetCol = info.colNum + (ev.shiftKey ? -1 : 1);
  // The heading hitboxes cover exactly the headings laid out (a narrow table cuts off columns past its width), and carry
  // each one's extent for the edit info, as a click on the heading would.
  const meta = ve.hitboxes.find(hb =>
    (hb.type & HitboxFlags.ContentEditable) && hb.meta?.colNum == targetCol && hb.meta.startBl != null)?.meta;
  if (meta == null) { return true; }

  commitActiveTextEdit(store, false, "table-column-header-tab-exit-edit");
  store.overlay.setTextEditInfo(store.history, {
    itemPath: info.itemPath,
    itemType,
    colNum: targetCol,
    startBl: meta.startBl!,
    endBl: meta.endBl!,
  });
  arrangeNow(store, "table-column-header-tab-enter-edit");
  const el = document.getElementById(`${info.itemPath}:col${targetCol}`);
  const item = ve.displayItem;
  if (!(el instanceof HTMLElement) || !(isTable(item) || isPage(item))) {
    store.overlay.setTextEditInfo(store.history, null);
    arrangeNow(store, "table-column-header-tab-target-missing");
    return true;
  }
  el.focus();
  const name = (isTable(item) ? asTableItem(item) : asPageItem(item)).tableColumns[targetCol]?.name ?? "";
  setCaretPosition(el, name.length);
  return true;
}

export const edit_keyUpHandler = (store: StoreContextModel, ev: KeyboardEvent) => {
  if (edit_compositionKeyGuard(store, ev)) { return; }
  if (isArrowKey(ev.key)) {
    keyUp_Arrow(store);
  }
}

const keyUp_Arrow = (store: StoreContextModel) => {
  clearArrowKeyTracking();

  let currentCaretItemInfo: EditPathInfo | null = null;
  try {
    currentCaretItemInfo = getCurrentCaretVeInfo();
  } catch (_e) {
    // No caret item: treated as the caret not having moved to a different item.
  }
  const currentEditingPath = store.history.getFocusPathMaybe();
  if (currentCaretItemInfo != null && currentEditingPath != currentCaretItemInfo.path) {
    persistCurrentEditTarget(store);

    const newEditingDomId = editPathInfoToDomId(currentCaretItemInfo);
    const newEditingTextElement = document.getElementById(newEditingDomId);
    const caretPosition = getCaretPosition(newEditingTextElement!);
    focusTextEditPathInfo(store, currentCaretItemInfo, caretPosition);
  }
}

export const edit_keyDownHandler = (store: StoreContextModel, visualElement: VisualElement, ev: KeyboardEvent) => {
  if (ev.defaultPrevented || edit_structuralKeyDownGuard(store, ev)) { return; }
  if (ev.isComposing || ev.keyCode == 229) { return; }
  if (isArrowKey(ev.key)) {
    const itemPath = store.overlay.textEditInfo()!.itemPath;
    const editingDomId = itemPath + ":title";
    const textElement = document.getElementById(editingDomId);
    if (!(textElement instanceof HTMLElement)) { return; }
    const caretPosition = getCaretPosition(textElement!);
    arrowKeyDown_caretPosition = caretPosition;
    arrowKeyDown_element = textElement;
    arrowKeyDown_pendingBoundaryNavigation = maybeBuildLinearBoundaryNavigation(store, ev.key, textElement!, caretPosition, {
      shiftKey: ev.shiftKey,
      altKey: ev.altKey,
      ctrlKey: ev.ctrlKey,
      metaKey: ev.metaKey,
    });
    if (arrowKeyDown_pendingBoundaryNavigation != null) {
      ev.preventDefault();
      ev.stopPropagation();
      applyLinearBoundaryNavigation(store, arrowKeyDown_pendingBoundaryNavigation);
    }
    return;
  }

  switch (ev.key) {
    case "Enter":
      if (commitTitleOnEnterMaybe(store, ev)) { return; }
      enterKeyHandler(store);
      ev.preventDefault();
      ev.stopPropagation();
      return;
  }
}

const joinItemsMaybeHandler = (store: StoreContextModel, backward: boolean): boolean => {
  const context = currentLinearEditContext(store);
  if (context == null) { return false; }
  const adjacentPath = adjacentStructuralPath(context, backward);
  if (adjacentPath == null) { return false; }
  // Both directions keep the earlier note's identity and paragraph style.
  const leftPath = backward ? adjacentPath : context.editingPath;
  const removedPath = backward ? context.editingPath : adjacentPath;
  const rightNote = structuralTextNote(store, VesCache.current.readNode(removedPath), context.containerVe);
  if (rightNote == null) { return false; }
  const leftNote = structuralTextNote(store, VesCache.current.readNode(leftPath), context.containerVe);
  if (leftNote == null) { return false; }

  store.textEdit.flushActive();
  const container = context.containerVe.displayItem;
  const token = store.editorHistory.begin([leftNote.id, rightNote.id, container.id, container.parentId], "Join paragraphs");
  store.overlay.setTextEditInfo(store.history, null);
  const joinOffset = leftNote.title.length;
  leftNote.inlineMarks = concatNoteInlineMarks(
    leftNote.inlineMarks, leftNote.title, rightNote.inlineMarks, rightNote.title,
  );
  leftNote.urls = concatNoteUrls(
    leftNote.urls, leftNote.title, rightNote.urls, rightNote.title,
  );
  leftNote.title += rightNote.title;
  NoteFns.ensureTitleUrl(leftNote);

  store.history.setFocus(leftPath);
  store.textEdit.saveItem(leftNote, true);
  itemState.delete(rightNote.id);
  store.editorHistory.track(server.deleteItem(rightNote.id));

  const collapsed = collapseSingleChildCompositeMaybe(store, context, token);
  if (collapsed != null) {
    arrangeNow(store, "join-items-collapse-composite");
    focusItemInLinearContainer(store, collapsed.parentPath, leftNote.id, joinOffset);
    store.editorHistory.commit(token);
    return true;
  }

  arrangeNow(store, "join-items-restore-edit-focus");
  focusItemInLinearContainer(store, context.containerPath, leftNote.id, joinOffset);
  store.editorHistory.commit(token);
  return true;
}

const enterKeyHandler = (store: StoreContextModel) => {
  const context = currentLinearEditContext(store);
  if (context == null) { return; }

  if (context.editingPath == context.containerPath) {
    const titleElement = document.getElementById(context.editingPath + ":title");
    if (titleElement instanceof HTMLElement &&
      splitDocumentTitleToFirstNote(store, context.containerVe, titleElement)) {
      return;
    }
  }

  if (visualAncestorPageIsClientOnly(context.containerPath)) { return; }

  const item = structuralTextNote(store, context.editingVe, context.containerVe);
  if (item == null) { return; }
  const textElement = document.getElementById(context.editingPath + ":title");
  if (!(textElement instanceof HTMLElement)) { return; }
  const split = prepareNoteParagraphSplit(store, textElement);
  if (split == null) { return; }

  const token = store.editorHistory.begin([item.id, context.containerVe.displayItem.id], "Split paragraph");
  // Finish the old session while it still owns the unsplit DOM. Focus stays on the note rather than falling back to the
  // current page: a list page showing this document would arrange its selected row as focused until the next arrange.
  store.overlay.setTextEditInfo(store.history, null, true);
  item.title = split.beforeText;
  item.inlineMarks = split.beforeInlineMarks;
  item.urls = split.beforeUrls;
  NoteFns.ensureTitleUrl(item);
  store.textEdit.saveItem(item, true);

  const ordering = itemState.newOrderingDirectlyAfterChild(context.containerVe.displayItem.id, item.id);
  const note = NoteFns.create(item.ownerId, context.containerVe.displayItem.id, RelationshipToParent.Child, split.afterText, ordering);
  note.flags = split.continuationFlags;
  note.inlineMarks = split.afterInlineMarks;
  note.urls = split.afterUrls;
  NoteFns.ensureTitleUrl(note);
  store.editorHistory.include(token, note.id);
  itemState.add(note);
  store.editorHistory.track(server.addItem(note, null));
  arrangeNow(store, "enter-key-create-note");

  focusItemInLinearContainer(store, context.containerPath, note.id, 0);
  store.editorHistory.commit(token);
}

function revealCaretHorizontallyIfClipped(el: HTMLElement, caretPosition: number): void {
  const viewport = el.parentElement;
  if (viewport == null || window.getComputedStyle(viewport).whiteSpace != "nowrap") { return; }

  const viewportRect = viewport.getBoundingClientRect();
  if (viewport.clientWidth <= 0 || viewportRect.width <= 0) { return; }

  const caretLineRect = getCaretLineRect(el, caretPosition);
  const textLength = el.textContent?.length ?? 0;
  const caretXPx = caretPosition >= textLength ? caretLineRect.right : caretLineRect.left;
  const scale = viewportRect.width / viewport.clientWidth;
  const insetPx = 2;

  if (caretXPx > viewportRect.right - insetPx) {
    viewport.scrollLeft += (caretXPx - viewportRect.right + insetPx) / scale;
  } else if (caretXPx < viewportRect.left + insetPx) {
    viewport.scrollLeft = Math.max(0, viewport.scrollLeft - (viewportRect.left + insetPx - caretXPx) / scale);
  }
}

function textEditElementForEvent(store: StoreContextModel, ev: Event): HTMLElement | null {
  const info = store.overlay.textEditInfo();
  if (info == null) { return null; }
  const element = document.getElementById(textEditElementId(info));
  if (!(element instanceof HTMLElement) || !(ev.target instanceof Node) ||
      (ev.target !== element && !element.contains(ev.target) &&
       !(ev.target instanceof HTMLElement && ev.target.isContentEditable && ev.target.contains(element)))) { return null; }
  return element;
}

/** Read the ordered selection once, including backward selections, before a
 * structural command changes focus or replaces DOM nodes.
 */
export function prepareNoteParagraphSplit(store: StoreContextModel, element: HTMLElement) {
  const info = store.overlay.textEditInfo();
  if (info?.itemType != ItemType.Note || info.colNum != null ||
      element.id != textEditElementId(info) || store.textEdit.activeSession()?.isComposing) { return null; }
  const ranges = currentSelectionRanges();
  if (ranges.length != 1 || !rangeIsInsideEditor(ranges[0], element)) { return null; }
  const item = itemState.get(VeFns.veidFromPath(info.itemPath).itemId);
  const ve = VesCache.current.readNode(info.itemPath);
  if (item == null || !isNote(item) || !itemCanEdit(item) || ve == null || !itemCanEdit(ve.displayItem)) { return null; }
  store.textEdit.captureInput(element, noteInputTypingFlags(store, info.itemPath));
  return planNoteParagraphSplit(asNoteItem(item),
    getTextOffsetWithinElement(element, ranges[0].startContainer, ranges[0].startOffset),
    getTextOffsetWithinElement(element, ranges[0].endContainer, ranges[0].endOffset));
}

/** Enter on an empty list item moves it out one level, and out of the list once it's at the first level. */
function exitEmptyNoteList(store: StoreContextModel, ev: Event): boolean {
  const element = textEditElementForEvent(store, ev);
  if (element == null) { return false; }
  const split = prepareNoteParagraphSplit(store, element);
  if (split == null || split.note.title != "" || !noteHasListStyle(split.note.flags)) { return false; }
  stopStructuralTextEvent(ev);
  const level = noteIndentLevelFromFlags(split.note.flags);
  const token = store.editorHistory.begin([split.note.id], level > 0 ? "Change indent" : "Exit list");
  if (level > 0) {
    setNoteIndentLevel(split.note, level - 1);
  } else {
    split.note.flags &= ~(NoteFlags.Bullet1 | NoteFlags.Numbered);
  }
  store.textEdit.saveItem(split.note, true);
  arrangeNow(store, "note-exit-empty-list");
  const currentElement = document.getElementById(element.id);
  if (currentElement instanceof HTMLElement) { setCaretPosition(currentElement, 0); }
  store.editorHistory.commit(token);
  return true;
}

/** The note being edited, if ev is in its editor. A table keeps Tab for moving between cells, so this excludes tables. */
function editedNoteForListCommand(store: StoreContextModel, ev: Event): NoteItem | null {
  const info = store.overlay.textEditInfo();
  if (info?.itemType != ItemType.Note || info.colNum != null || textEditElementForEvent(store, ev) == null) { return null; }
  const ve = VesCache.current.readNode(info.itemPath);
  const item = itemState.get(VeFns.veidFromPath(info.itemPath).itemId);
  if (item == null || !isNote(item) || !itemCanEdit(item) || ve == null || !itemCanEdit(ve.displayItem) ||
      (ve.flags & VisualElementFlags.InsideTable)) { return null; }
  return asNoteItem(item);
}

function changeListNoteIndents(store: StoreContextModel, notes: Array<NoteItem>, delta: number): void {
  const selection = captureEditorSelection(store);
  applyEditorFormatCommand(store, notes, "Change indent", () => {
    for (const note of notes) { setNoteIndentLevel(note, noteIndentLevelFromFlags(note.flags) + delta); }
  });
  restoreEditorSelection(store, selection);
}

/**
 * Tab and Shift+Tab move the list notes in the selection one level in or out. The caret can be anywhere in the text:
 * Word only indents from the start of an item because Tab elsewhere inserts a tab character, which notes don't use. Each
 * note moves relative to its own level, so the nesting in a multi-note selection is kept.
 */
function changeListIndentFromTabKey(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (ev.key != "Tab" || ev.ctrlKey || ev.metaKey || ev.altKey || store.overlay.toolbarPopupInfoMaybe.get()) { return false; }
  const focusNote = editedNoteForListCommand(store, ev);
  if (focusNote == null) { return false; }
  const delta = ev.shiftKey ? -1 : 1;
  const notes = noteFormatTargets(store, focusNote).filter(note => {
    const level = noteIndentLevelFromFlags(note.flags);
    return noteHasListStyle(note.flags) && level + delta >= 0 && level + delta <= NOTE_INDENT_MAX_LEVEL;
  });
  if (notes.length == 0) { return false; }
  stopStructuralTextEvent(ev);
  changeListNoteIndents(store, notes, delta);
  return true;
}

/**
 * Backspace at the start of an indented list item moves it out one level. At the first level it falls through to the
 * usual join with the previous item.
 */
function outdentListNoteFromStart(store: StoreContextModel, ev: Event): boolean {
  const note = editedNoteForListCommand(store, ev);
  if (note == null || !noteHasListStyle(note.flags) || noteIndentLevelFromFlags(note.flags) == 0) { return false; }
  const element = textEditElementForEvent(store, ev)!;
  const ranges = currentSelectionRanges();
  if (ranges.length != 1 || !ranges[0].collapsed || !rangeIsInsideEditor(ranges[0], element) ||
      getTextOffsetWithinElement(element, ranges[0].startContainer, ranges[0].startOffset) != 0) { return false; }
  stopStructuralTextEvent(ev);
  changeListNoteIndents(store, [note], -1);
  return true;
}

/** Paste and soft line breaks share an explicit note replacement command. */
export function edit_replaceNoteSelection(store: StoreContextModel, ev: Event, text: string, label?: string): boolean {
  const element = textEditElementForEvent(store, ev);
  const info = store.overlay.textEditInfo();
  if (element == null || info?.itemType != ItemType.Note || info.colNum != null) { return false; }
  if (store.textEdit.activeSession()?.isComposing) {
    return blockStructuralTextEvent(store, ev, "Finish composing text before replacing the selection");
  }
  const ranges = currentSelectionRanges();
  if (ranges.length != 1 || !rangeIsInsideEditor(ranges[0], element)) {
    return blockStructuralTextEvent(store, ev, "Replace text within one item at a time");
  }
  const ve = VesCache.current.readNode(info.itemPath);
  const item = itemState.get(VeFns.veidFromPath(info.itemPath).itemId);
  if (item == null || !isNote(item) || !itemCanEdit(item) || ve == null || !itemCanEdit(ve.displayItem)) {
    return blockStructuralTextEvent(store, ev, "This note is read-only");
  }

  updateNoteTextSelectionInfoFromDom(store, true);
  const flags = noteInputTypingFlags(store, info.itemPath);
  store.textEdit.captureInput(element, flags);
  const range = ranges[0];
  const start = getTextOffsetWithinElement(element, range.startContainer, range.startOffset);
  const end = getTextOffsetWithinElement(element, range.endContainer, range.endOffset);
  const session = store.textEdit.replaceNoteText(start, end, text, flags, label);
  if (session == null) {
    return blockStructuralTextEvent(store, ev, "The text selection changed. Select the text and try again.");
  }
  stopStructuralTextEvent(ev);
  beforeInputNoteTypingFlags = null;
  reconcileNoteEditableDom(element, asNoteItem(item));
  setCaretPosition(element, start + text.length);
  updateNoteTextSelectionInfoFromDom(store, false);
  scheduleTextEditArrange(store, session);
  return true;
}

/** Let the browser handle IME keys without running app shortcuts or paragraph commands. */
export function edit_compositionKeyGuard(store: StoreContextModel, ev: KeyboardEvent): boolean {
  if (!(ev.isComposing || ev.keyCode == 229 || store.textEdit.activeSession()?.isComposing) ||
      textEditElementForEvent(store, ev) == null) { return false; }
  clearArrowKeyTracking();
  ev.stopImmediatePropagation();
  return true;
}

export function edit_compositionStartHandler(store: StoreContextModel, ev: CompositionEvent): void {
  const element = textEditElementForEvent(store, ev);
  const info = store.overlay.textEditInfo();
  if (element == null || info == null) { return; }
  clearArrowKeyTracking();
  updateNoteTextSelectionInfoFromDom(store, true);
  store.textEdit.beginComposition(element, noteInputTypingFlags(store, info.itemPath));
  beforeInputNoteTypingFlags = null;
}

export function edit_compositionEndHandler(store: StoreContextModel, ev: CompositionEvent): void {
  const element = textEditElementForEvent(store, ev);
  if (element == null) { return; }
  const session = store.textEdit.endComposition(element);
  beforeInputNoteTypingFlags = null;
  if (session != null) { scheduleTextEditArrange(store, session); }
}

function scheduleTextEditArrange(store: StoreContextModel, session: TextEditSession): void {
  const inputRevision = ++session.inputRevision;
  const textAtInput = session.lastText;
  const editingDomId = textEditElementId(session.info);
  setTimeout(() => {
    if (store.textEdit.activeSession() !== session || session.inputRevision != inputRevision || session.isComposing ||
        store.overlay.toolbarPopupInfoMaybe.get() != null) { return; }
    const currentElement = document.getElementById(editingDomId);
    if (!(currentElement instanceof HTMLElement)) { return; }
    // Read the live selection at render time. Typing may have been followed by
    // a click or Shift+Arrow before this callback; those changes belong to the user.
    const selectionBefore = textSelectionOffsets(currentElement);
    if (selectionBefore == null) { return; }
    const activeElement = document.activeElement;
    if (activeElement !== currentElement && !currentElement.contains(activeElement) &&
        !(activeElement instanceof HTMLElement && activeElement.isContentEditable && activeElement.contains(currentElement))) { return; }
    const item = itemState.get(session.itemId);
    if (item == null) { return; }
    // A split/join may have updated the model before this rendering callback.
    if (session.info.itemType == ItemType.Note && asNoteItem(item).title != textAtInput) { return; }
    if (textAtInput == "" && session.info.itemType != ItemType.Note) {
      restoreContentEditablePlaceholderIfEmpty(currentElement);
    }
    arrangeNow(store, "text-edit-input-preserve-selection");
    if (store.textEdit.activeSession() !== session || session.isComposing) { return; }
    const renderedElement = document.getElementById(editingDomId);
    if (!(renderedElement instanceof HTMLElement)) { return; }
    // Selection offsets are DOM text offsets. innerText (and so textAtInput) can omit
    // rendered-collapsed whitespace, e.g. a trailing space in a flex-centered title.
    const maxOffset = textAtInput == ""
      ? 0
      : getTextOffsetWithinElement(renderedElement, renderedElement, renderedElement.childNodes.length);
    const anchor = Math.min(selectionBefore.anchor, maxOffset);
    const focus = Math.min(selectionBefore.focus, maxOffset);
    const selectionAfter = textSelectionOffsets(renderedElement);
    // A stable note host normally needs neither focus nor selection restoration.
    // Keep the fallback for other item editors and deliberate markup changes.
    if (renderedElement !== currentElement) { renderedElement.focus(); }
    if (selectionAfter?.anchor !== anchor || selectionAfter?.focus !== focus) {
      setDirectionalTextSelection(renderedElement, anchor, focus);
    }
    if (anchor == focus) { revealCaretHorizontallyIfClipped(renderedElement, focus); }
    if (session.info.itemType == ItemType.Note) {
      updateNoteTextSelectionInfoFromDom(store, true);
    }
  }, 0);
}

export const edit_inputListener = (store: StoreContextModel, ev: InputEvent, arrange: boolean = true) => {
  const textEditInfo = store.overlay.textEditInfo();
  const el = textEditElementForEvent(store, ev);
  if (textEditInfo == null || el == null) { return; }
  const capturedFlags = beforeInputNoteTypingFlags;
  const typingFlags = capturedFlags?.itemPath == textEditInfo.itemPath
    ? capturedFlags.flags
    : noteInputTypingFlags(store, textEditInfo.itemPath);
  // Also tolerate browsers which expose composing input without compositionstart.
  if (ev.isComposing) { store.textEdit.beginComposition(el, typingFlags); }
  const session = store.textEdit.captureInput(el, typingFlags);
  beforeInputNoteTypingFlags = null;
  if (session == null || session.isComposing || !arrange) { return; }
  scheduleTextEditArrange(store, session);
}

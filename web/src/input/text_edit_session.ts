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

import { createSignal, type Accessor } from "solid-js";
import { itemCanEdit } from "../items/base/capabilities-item";
import { type Item, ItemType } from "../items/base/item";
import { ItemFns } from "../items/base/item-polymorphism";
import { rowFieldCounts, changeFieldPreview } from "./table_cell";
import { fieldName } from "../items/base/table-row";
import { asTabularItem, columnNameProblem } from "../items/base/tabular-item";
import { asTitledItem } from "../items/base/titled-item";
import { ArrangeAlgorithm, asPageItem, isPage, PageFns } from "../items/page-item";
import { asTableItem, TableFns } from "../items/table-item";
import { asPasswordItem } from "../items/password-item";
import { isClipboardTextCreateItem } from "../items/text-item";
import { asNoteItem, isNote, concatNoteInlineMarks, concatNoteUrls, NoteFns, noteUrlForInsertedText, splitNoteInlineMarks, splitNoteUrls, updateNoteInlineMarksForTextChange, updateNoteUrlsForTextChange } from "../items/note-item";
import { getQueryText, setQueryText } from "../items/query-item";
import { requestArrange } from "../layout/arrange";
import { VesCache } from "../layout/ves-cache";
import { isTableView, VeFns, type VisualElement, type VisualElementPath } from "../layout/visual-element";
import { networkFailureReason, serverOrRemote } from "../server";
import { itemState } from "../store/ItemState";
import type { StoreContextModel } from "../store/StoreProvider";
import type { NetworkFailureReason } from "../store/StoreProvider_General";
import { TransientMessageType, type TextEditInfo } from "../store/StoreProvider_Overlay";
import { getTextOffsetWithinElement, setCaretPosition } from "../util/caret";
import { joinInsertedLineBreaks, normalizeLineBreaks, readEditableText } from "../util/editable_text";
import { appendNewlineIfEmpty } from "../util/string";
import { finishPendingClipboardTextItem } from "./text_clipboard_create";

import { captureEditorSelection, historyCaret, historyOwnsTextEdit, type EditorSelection } from "./editor_history";
import { deleteEmptyNoteMaybe, isEmptyNoteCleanupContext } from "./empty_note";
import { reconcileNoteEditableDom } from "./note_editable_dom";
import { noteVeShowsOneLine } from "./note_line_breaks";

const SAVE_DELAY_MS = 500;
const RETRY_FIRST_DELAY_MS = 2000;
const RETRY_MAX_DELAY_MS = 30000;
// Trying again can't help once the session has ended, the item is gone, or the server rejected the change.
const RETRYABLE_FAIL_REASONS = new Set<NetworkFailureReason>(["unreachable", "server", "unknown"]);

type TextEditField = "flags" | "title" | "text" | `column:${number}`;

export interface TextEditSession {
  info: TextEditInfo,
  itemId: string,
  field: TextEditField,
  selection: { anchor: number, focus: number } | null,
  lastText: string,
  typingFlags: number,
  inputRevision: number,
  isComposing: boolean,
  fieldNameEdited?: boolean,
}

interface PendingSave {
  item: Item,
  fields: Set<TextEditField>,
  revision: number,
  timer: ReturnType<typeof setTimeout> | null,
  inFlight: Promise<void> | null,
  /** The last attempt failed. Stays set while a retry is in flight. */
  failed: boolean,
  failReason: NetworkFailureReason | null,
  retryAttempt: number,
  /** When the timer will retry a failed save. */
  retryAtMs: number | null,
}

export interface TextSaveStatus {
  itemId: string,
  /** The last attempt failed. */
  failed: boolean,
  reason: NetworkFailureReason | null,
  /** Null when the save is not retried automatically. */
  retryAtMs: number | null,
}

export interface TextEditStore {
  activeSession: () => TextEditSession | null,
  changeTarget: (info: TextEditInfo | null) => void,
  beforeInput: (element: HTMLElement, inputType: string) => void,
  captureInput: (element: HTMLElement, typingFlags: number) => TextEditSession | null,
  beginComposition: (element: HTMLElement, typingFlags: number) => void,
  endComposition: (element: HTMLElement) => TextEditSession | null,
  replaceNoteText: (start: number, end: number, text: string, typingFlags: number, label?: string) => TextEditSession | null,
  flushActive: () => void,
  saveItem: (item: Item, immediately?: boolean) => void,
  preserveUnsavedFields: (item: Item) => void,
  flush: () => Promise<boolean>,
  /** Whether the item has text that is not saved yet, including a save that failed and will be retried. */
  hasPending: (itemId: string) => boolean,
  unsavedCount: Accessor<number>,
  failedSaveCount: Accessor<number>,
  /** Every item with unsaved text, including those still waiting for the save delay. */
  pendingSaves: Accessor<TextSaveStatus[]>,
  failedSaves: Accessor<TextSaveStatus[]>,
  /** The text of every unsaved field, so it can be copied when it can't be saved. */
  unsavedText: () => string,
  clear: () => void,
}

export function textEditElementId(info: TextEditInfo): string {
  return info.itemPath + (info.colNum == null ? ":title" : ":col" + info.colNum);
}

export function setNoteTitleFromEditedText(note: ReturnType<typeof asNoteItem>, nextTitle: string, typingFlags: number, caretAfter: number | null = null): void {
  const oldTitle = note.title;
  if (oldTitle != nextTitle) {
    note.inlineMarks = updateNoteInlineMarksForTextChange(note.inlineMarks, oldTitle, nextTitle, typingFlags);
    note.urls = updateNoteUrlsForTextChange(note.urls, oldTitle, nextTitle, caretAfter);
  }
  note.title = nextTitle;
  NoteFns.ensureTitleUrl(note);
}

function modelText(store: StoreContextModel, item: Item, info: TextEditInfo): string {
  if (info.itemType == ItemType.Search) { return getQueryText(store, item.id); }
  if (info.colNum != null) {
    const columns = info.itemType == ItemType.Page ? asPageItem(item).tableColumns : asTableItem(item).tableColumns;
    return columns[info.colNum]?.name ?? "";
  }
  return info.itemType == ItemType.Password ? asPasswordItem(item).text : asTitledItem(item).title;
}

/**
 * innerText omits rendered-collapsed whitespace (e.g. a trailing space), so the model
 * can differ from the edited DOM. Solid only rewrites text when the model changes,
 * so without this the stale DOM text would remain visible and be re-edited later.
 * Updates the rendered text node in place, which Solid continues to own.
 */
function resyncPlainEditorDom(element: HTMLElement, text: string): void {
  if (element.hasAttribute("data-note-editor")) { return; }
  const first = element.firstChild;
  if (!(first instanceof Text)) { return; }
  const expected = appendNewlineIfEmpty(text);
  for (const child of Array.from(element.childNodes).slice(1)) {
    // Browser editing can leave extra text nodes and filler breaks. Rendered elements remain.
    if (child instanceof Text || (child instanceof HTMLElement && child.tagName == "BR")) { child.remove(); }
  }
  if (first.data != expected) { first.data = expected; }
}

/**
 * A drop, an autocorrection or an IME can put \r, \r\n, U+2028 or U+2029 into a note editor, and note text holds only
 * \n (see note_line_breaks.ts). replaceData, unlike setting the text, moves the selection with the text after it.
 */
function normalizeNoteEditorLineBreaks(element: HTMLElement): void {
  if (!/[\r\u2028\u2029]/.test(element.textContent ?? "")) { return; }
  const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node != null; node = walker.nextNode()) {
    const text = node as Text;
    const lineBreak = /\r\n?|[\u2028\u2029]/g;
    for (let match = lineBreak.exec(text.data); match != null; match = lineBreak.exec(text.data)) {
      text.replaceData(match.index, match[0].length, "\n");
      lineBreak.lastIndex = match.index + 1;
    }
  }
}

/**
 * Whether the field being edited shows one line, so a line break can't be added to it: any title, column name or
 * password, and a note where it is shown on one line (see note_line_breaks.ts). Query text can have several lines.
 */
function editShowsOneLine(item: Item, info: TextEditInfo): boolean {
  if (info.itemType == ItemType.Search) { return false; }
  if (info.itemType != ItemType.Note || info.colNum != null) { return true; }
  const noteVe = VesCache.current.readNode(info.itemPath);
  return noteVe != null && isNote(item) && noteVeShowsOneLine(noteVe);
}

/** The editor, after line breaks were joined in what was put into it, showing the text as it is now (modelText). */
function showJoinedLineBreaks(element: HTMLElement, item: Item, modelText: string, caret: number): void {
  if (element.hasAttribute("data-note-editor")) {
    reconcileNoteEditableDom(element, asNoteItem(item));
  } else {
    const text = appendNewlineIfEmpty(modelText);
    // Solid owns the text node it rendered, so keep it, if the browser left it at the top. The line breaks a drop
    // brings into a contenteditable span are <br>s, or <div>s.
    const solidText = Array.from(element.childNodes).find((child): child is Text => child instanceof Text);
    for (const child of Array.from(element.childNodes)) {
      if (child !== solidText && (child instanceof Text || (child instanceof HTMLElement && ["BR", "DIV", "P"].includes(child.tagName)))) {
        child.remove();
      }
    }
    if (solidText != null) { solidText.data = text; } else { element.textContent = text; }
  }
  setCaretPosition(element, caret);
}

/** The table showing the row at itemPath, and the index of that row in it. */
function tableRowOfPath(store: StoreContextModel, itemPath: VisualElementPath): { tableVe: VisualElement, rowIdx: number } | null {
  const parentPath = VeFns.parentPath(itemPath);
  if (parentPath == "") { return null; }
  const tableVe = VesCache.current.readNode(parentPath);
  if (tableVe == null || !isTableView(tableVe)) { return null; }
  const rowIdx = TableFns.tableVisibleRows(store, tableVe).findIndex(row => row.path == itemPath);
  return rowIdx >= 0 ? { tableVe, rowIdx } : null;
}

/** The list page showing the row at itemPath, and that row. */
function listPageRowOfPath(itemPath: VisualElementPath): { pageVe: VisualElement, rowVe: VisualElement } | null {
  const parentPath = VeFns.parentPath(itemPath);
  if (parentPath == "") { return null; }
  const pageVe = VesCache.current.readNode(parentPath);
  const rowVe = VesCache.current.readNode(itemPath);
  if (pageVe == null || rowVe == null || rowVe.listPageRowBand == null) { return null; }
  return { pageVe, rowVe };
}

/** The grid, justified or catalog page showing the item at itemPath, and the item's visual element. */
function cellPageChildOfPath(itemPath: VisualElementPath): { pageVe: VisualElement, childVe: VisualElement } | null {
  const parentPath = VeFns.parentPath(itemPath);
  if (parentPath == "") { return null; }
  const pageVe = VesCache.current.readNode(parentPath);
  const childVe = VesCache.current.readNode(itemPath);
  if (pageVe == null || childVe == null || !isPage(pageVe.displayItem)) { return null; }
  const arrangeAlgorithm = pageVe.linkItemMaybe?.overrideArrangeAlgorithm || asPageItem(pageVe.displayItem).arrangeAlgorithm;
  if (arrangeAlgorithm != ArrangeAlgorithm.Grid && arrangeAlgorithm != ArrangeAlgorithm.Justified &&
    arrangeAlgorithm != ArrangeAlgorithm.Catalog) { return null; }
  return { pageVe, childVe };
}

/**
 * Re-sort by the edited title. If that moves the item in a table, list, grid, justified or catalog page, reveal it as
 * after a jump, so it does not appear to vanish (for rows, with the rows either side of it).
 */
function sortAfterTitleEdit(store: StoreContextModel, item: Item, itemPath: VisualElementPath): void {
  const listRowYPxBefore = listPageRowOfPath(itemPath)?.rowVe.boundsPx.y ?? null;
  const cellBoundsPxBefore = cellPageChildOfPath(itemPath)?.childVe.boundsPx ?? null;
  const before = tableRowOfPath(store, itemPath);
  itemState.sortParentChildrenIfSorted(item);
  if (cellBoundsPxBefore != null) {
    // As for list rows below.
    requestArrange(store, "text-edit-sorted-cell");
    queueMicrotask(() => {
      const after = cellPageChildOfPath(itemPath);
      if (after == null ||
        (after.childVe.boundsPx.x == cellBoundsPxBefore.x && after.childVe.boundsPx.y == cellBoundsPxBefore.y)) { return; }
      PageFns.revealChild(store, after.pageVe, after.childVe);
    });
    return;
  }
  if (listRowYPxBefore != null) {
    // List rows are positioned by arranging. Microtasks run in order, so this one runs after the requested arrange.
    requestArrange(store, "text-edit-sorted-list-row");
    queueMicrotask(() => {
      const after = listPageRowOfPath(itemPath);
      if (after == null || after.rowVe.boundsPx.y == listRowYPxBefore) { return; }
      PageFns.revealListPageRow(store, after.pageVe, after.rowVe);
    });
    return;
  }
  if (before == null) { return; }
  const after = tableRowOfPath(store, itemPath);
  if (after == null || after.rowIdx == before.rowIdx) { return; }
  const tableVeid = VeFns.veidFromVe(after.tableVe);
  const scrollYPos = TableFns.scrollYPosToRevealRow(store, after.tableVe, after.rowIdx);
  if (scrollYPos != store.perItem.getTableScrollYPos(tableVeid)) {
    store.perItem.setTableScrollYPos(tableVeid, scrollYPos);
    requestArrange(store, "text-edit-sorted-row-scroll");
  }
}

/** Owns text-edit lifetime and pending saves independently of the rendered editor. */
export function makeTextEditStore(getStore: () => StoreContextModel): TextEditStore {
  let active: TextEditSession | null = null;
  let historyBefore: EditorSelection | undefined;
  let historyInputType = "";
  const beforeInput = (element: HTMLElement, inputType: string) => {
    if (!active || active.isComposing || element.id != textEditElementId(active.info)) { return; }
    historyBefore = captureEditorSelection(getStore());
    historyInputType = inputType;
  };
  const pending = new Map<string, PendingSave>();
  const [unsavedCount, setUnsavedCount] = createSignal(0);
  const [failedSaveCount, setFailedSaveCount] = createSignal(0);
  const [pendingSaves, setPendingSaves] = createSignal<TextSaveStatus[]>([]);
  const failedSaves = () => pendingSaves().filter(save => save.failed);

  const updateStatus = () => {
    setUnsavedCount(pending.size);
    const failed = [...pending.entries()].filter(([_id, save]) => save.failed);
    setFailedSaveCount(failed.length);
    setPendingSaves([...pending.entries()].map(([itemId, save]) =>
      ({ itemId, failed: save.failed, reason: save.failReason, retryAtMs: save.retryAtMs })));
  };

  const cancelTimer = (save: PendingSave) => {
    if (save.timer != null) { clearTimeout(save.timer); }
    save.timer = null;
    save.retryAtMs = null;
  };

  const scheduleRetry = (id: string, save: PendingSave) => {
    if (save.failReason == null || !RETRYABLE_FAIL_REASONS.has(save.failReason)) { return; }
    const delayMs = Math.min(RETRY_FIRST_DELAY_MS * 2 ** save.retryAttempt, RETRY_MAX_DELAY_MS);
    ++save.retryAttempt;
    save.retryAtMs = Date.now() + delayMs;
    save.timer = setTimeout(() => {
      // Saving can't succeed until the user logs in again, and recheckExpiredSession saves then.
      if (getStore().general.sessionEnded() != null) {
        cancelTimer(save);
        updateStatus();
        return;
      }
      void savePending(id);
    }, delayMs);
  };

  const unsavedText = (): string => {
    const parts: string[] = [];
    for (const [id, save] of pending) {
      const item = itemState.get(id) ?? save.item;
      for (const field of save.fields) {
        if (field == "title") {
          parts.push(asTitledItem(item).title);
        } else if (field == "text") {
          parts.push(asPasswordItem(item).text);
        } else if (field.startsWith("column:")) {
          const colNum = Number(field.substring("column:".length));
          const columns = item.itemType == ItemType.Page ? asPageItem(item).tableColumns : asTableItem(item).tableColumns;
          parts.push(columns[colNum]?.name ?? "");
        }
      }
    }
    return parts.filter(part => part != "").join("\n\n");
  };

  const savePending = (id: string): Promise<void> => {
    const save = pending.get(id);
    if (save == null) { return Promise.resolve(); }
    cancelTimer(save);
    if (save.inFlight != null) { return save.inFlight; }

    const currentItem = itemState.get(id);
    // A structural edit may have removed this item since the debounce started.
    if (currentItem == null) {
      pending.delete(id);
      updateStatus();
      return Promise.resolve();
    }
    save.item = currentItem;
    const revision = save.revision;
    // Freeze nested fields too: queued requests must represent this revision,
    // even when subsequent input changes the live item's column names or marks.
    const snapshot = ItemFns.fromObject(JSON.parse(JSON.stringify(ItemFns.toObject(save.item))), save.item.origin);
    save.inFlight = serverOrRemote.updateItem(snapshot)
      .then(() => {
        save.failed = false;
        save.failReason = null;
        save.retryAttempt = 0;
        if (pending.get(id) === save && save.revision == revision) {
          pending.delete(id);
        }
      })
      .catch(error => {
        save.failed = true;
        save.failReason = networkFailureReason(error);
        console.warn("Text edit remains unsaved:", id, error);
      })
      .finally(() => {
        save.inFlight = null;
        if (pending.get(id) === save && save.timer == null) {
          if (!save.failed && save.revision != revision) {
            void savePending(id);
          } else if (save.failed) {
            scheduleRetry(id, save);
          }
        }
        updateStatus();
      });
    updateStatus();
    return save.inFlight;
  };

  const markDirty = (item: Item, field: TextEditField = "title") => {
    if (item.clientOnly || !itemCanEdit(item) || item.itemType == ItemType.Search) { return; }
    let save = pending.get(item.id);
    if (save == null) {
      save = {
        item, fields: new Set(), revision: 0, timer: null, inFlight: null,
        failed: false, failReason: null, retryAttempt: 0, retryAtMs: null,
      };
      pending.set(item.id, save);
    }
    save.item = item;
    save.fields.add(field);
    ++save.revision;
    save.retryAttempt = 0;
    cancelTimer(save);
    save.timer = setTimeout(() => { void savePending(item.id); }, SAVE_DELAY_MS);
    updateStatus();
  };

  const captureInput = (element: HTMLElement, typingFlags: number): TextEditSession | null => {
    const session = active;
    if (session == null || element.id != textEditElementId(session.info)) { return null; }
    // Candidate text belongs to the IME until compositionend. In particular,
    // do not diff formatting or persist a series of partial candidate strings.
    if (session.isComposing) { return session; }
    const item = itemState.get(session.itemId);
    if (item == null || !itemCanEdit(item)) { return null; }
    if (session.info.itemType == ItemType.Note) { normalizeNoteEditorLineBreaks(element); }

    const selection = window.getSelection();
    if (selection?.anchorNode && selection.focusNode &&
        element.contains(selection.anchorNode) && element.contains(selection.focusNode)) {
      session.selection = {
        anchor: getTextOffsetWithinElement(element, selection.anchorNode, selection.anchorOffset),
        focus: getTextOffsetWithinElement(element, selection.focusNode, selection.focusOffset),
      };
    }
    session.typingFlags = typingFlags;
    let newText = readEditableText(element);
    // A drop can bring line breaks into a field that shows one line. (A paste can't: paste.ts makes it one line.)
    const joined = editShowsOneLine(item, session.info)
      ? joinInsertedLineBreaks(modelText(getStore(), item, session.info), normalizeLineBreaks(newText))
      : null;
    if (joined != null) { newText = joined.text; }
    // The editor still has the line breaks, until it is given the text as it is now.
    const done = (): TextEditSession => {
      if (joined != null) { showJoinedLineBreaks(element, item, modelText(getStore(), item, session.info), joined.insertedEnd); }
      return session;
    };
    // Do not overwrite a split/join or toolbar change with unchanged, stale DOM.
    if (newText == session.lastText) { return done(); }
    session.lastText = newText;
    // An incomplete heading could select a different field on every keystroke. Keep
    // the draft in the editor until flush, including temporarily blank or repeated names.
    if (session.info.colNum != null && session.info.colNum > 0) {
      session.fieldNameEdited = true;
      return done();
    }
    if (modelText(getStore(), item, session.info) == newText) {
      markDirty(item, session.field);
      return done();
    }

    const info = session.info;
    const history = getStore().editorHistory;
    const grouped = ["insertText", "deleteContentBackward", "deleteContentForward"].includes(historyInputType);
    const token = historyOwnsTextEdit(info) ? history.begin([item.id], historyInputType.startsWith("delete") ? "Delete text" : "Type text",
      historyBefore, grouped ? `${item.id}:${historyInputType}:${typingFlags}` : undefined) : null;
    historyBefore = undefined;
    historyInputType = "";
    if (info.itemType == ItemType.Search) {
      setQueryText(getStore(), item.id, newText.replace(/\u200B/g, ""));
    } else if (info.colNum != null) {
      const columns = info.itemType == ItemType.Page ? asPageItem(item).tableColumns : asTableItem(item).tableColumns;
      if (columns[info.colNum] == null) { return done(); }
      columns[info.colNum].name = newText;
    } else if (info.itemType == ItemType.Note) {
      const caretAfter = session.selection != null && session.selection.anchor == session.selection.focus ? session.selection.focus : null;
      setNoteTitleFromEditedText(asNoteItem(item), newText, typingFlags, caretAfter);
    } else if (info.itemType == ItemType.Password) {
      asPasswordItem(item).text = newText;
    } else {
      asTitledItem(item).title = newText;
    }
    markDirty(item, session.field);
    history.commit(token);
    return done();
  };

  const commitFieldName = (session: TextEditSession) => {
    const index = session.info.colNum;
    if (!session.fieldNameEdited || index == null || index == 0 || session.isComposing) { return; }
    session.fieldNameEdited = false;
    const item = itemState.get(session.itemId);
    if (!item || item.itemType != session.info.itemType || !itemCanEdit(item)) { return; }
    const columns = asTabularItem(item).tableColumns;
    const name = fieldName(session.lastText);
    if (!columns[index] || columns[index].name == name) { return; }
    const problem = columnNameProblem(columns, name, index);
    const cancelled = !problem && !window.confirm("Change “" + columns[index].name + "” to “" + name + "” in this view?\n\n" +
      changeFieldPreview(rowFieldCounts(getStore(), asTabularItem(item), session.info.itemPath), columns[index].name, name));
    if (problem) {
      const overlay = getStore().overlay;
      const message = { text: problem, type: TransientMessageType.Error };
      overlay.toolbarTransientMessage.set(message);
      setTimeout(() => {
        if (overlay.toolbarTransientMessage.get() === message) { overlay.toolbarTransientMessage.set(null); }
      }, 4500);
    }
    if (problem || cancelled) {
      session.lastText = columns[index].name;
      const element = document.getElementById(textEditElementId(session.info));
      if (element instanceof HTMLElement) { resyncPlainEditorDom(element, session.lastText); }
      return;
    }
    columns[index].name = name;
    markDirty(item, session.field);
    itemState.sortChildren(item.id);
    requestArrange(getStore(), "table-change-field");
  };

  const captureActive = () => {
    if (active == null) { return; }
    const element = document.getElementById(textEditElementId(active.info));
    if (element instanceof HTMLElement) {
      const selectionInfo = getStore().overlay.noteTextSelectionInfo.get();
      captureInput(element, selectionInfo?.itemPath == active.info.itemPath ? selectionInfo.typingFlags : active.typingFlags);
    }
    commitFieldName(active);
  };

  const flushActive = () => {
    captureActive();
    if (active == null) { return; }
    const item = itemState.get(active.itemId);
    if (item != null) {
      sortAfterTitleEdit(getStore(), item, active.info.itemPath);
      void savePending(item.id);
    }
  };

  const changeTarget = (info: TextEditInfo | null) => {
    if (active != null && info?.itemPath == active.info.itemPath && info.colNum == active.info.colNum && info.itemType == active.info.itemType) {
      return;
    }
    // Navigation may end an edit before the browser delivers compositionend.
    // Capture the current DOM once while the old host still exists.
    if (active != null) {
      active.isComposing = false;
      // Before the flush, so it sorts the new item to where its title puts it.
      itemState.releaseSortPositionHold(active.itemId);
    }
    flushActive();
    if (active != null) {
      const item = itemState.get(active.itemId);
      const element = document.getElementById(textEditElementId(active.info));
      if (item != null && element instanceof HTMLElement && active.info.itemType != ItemType.Search) {
        resyncPlainEditorDom(element, modelText(getStore(), item, active.info));
      }
      if (isClipboardTextCreateItem(item)) {
        finishPendingClipboardTextItem(getStore(), active.info.itemPath, active.lastText);
      }
      const ve = VesCache.current.readNode(active.info.itemPath);
      if (active.info.itemType == ItemType.Note && active.info.colNum == null && ve != null &&
          isEmptyNoteCleanupContext(ve)) {
        const selection = captureEditorSelection(getStore());
        const finishedVe = { ...ve, displayItem: { ...ve.displayItem } };
        // Let the overlay finish switching focus before removing the old editor's item. Tab may also create the next
        // cell synchronously; cleanup must see it so that the vacated cell keeps its column position.
        queueMicrotask(() => {
          if (!deleteEmptyNoteMaybe(getStore(), finishedVe, selection)) { return; }
          const save = pending.get(finishedVe.displayItem.id);
          if (save != null) { cancelTimer(save); }
          pending.delete(finishedVe.displayItem.id);
          updateStatus();
        });
      }
    }
    active = null;
    historyBefore = undefined;
    historyInputType = "";
    getStore().editorHistory.breakGroup();
    if (info == null) { return; }
    const itemId = VeFns.veidFromPath(info.itemPath).itemId;
    const item = itemState.get(itemId);
    if (item == null) { return; }
    active = {
      info: { ...info }, itemId,
      field: info.colNum != null ? `column:${info.colNum}` : info.itemType == ItemType.Password ? "text" : "title",
      selection: null, lastText: modelText(getStore(), item, info), typingFlags: 0, inputRevision: 0, isComposing: false,
    };
  };

  const flush = async (): Promise<boolean> => {
    captureActive();
    for (const save of pending.values()) { save.retryAttempt = 0; }
    await Promise.all([...pending.keys()].map(async id => {
      await savePending(id);
      // Also drain text entered while an earlier revision was in flight.
      while (pending.has(id) && !pending.get(id)!.failed) {
        await savePending(id);
      }
    }));
    return pending.size == 0;
  };

  return {
    activeSession: () => active,
    changeTarget,
    captureInput,
    beforeInput,
    beginComposition: (element, typingFlags) => {
      if (active == null || element.id != textEditElementId(active.info) || active.isComposing) { return; }
      beforeInput(element, "composition");
      active.typingFlags = typingFlags;
      active.isComposing = true;
      ++active.inputRevision;
    },
    endComposition: element => {
      if (active == null || element.id != textEditElementId(active.info) || !active.isComposing) { return null; }
      active.isComposing = false;
      return captureInput(element, active.typingFlags);
    },
    replaceNoteText: (start, end, text, typingFlags, label) => {
      const session = active;
      if (session == null || session.isComposing || session.info.itemType != ItemType.Note || session.info.colNum != null) { return null; }
      const item = itemState.get(session.itemId);
      if (item == null || !itemCanEdit(item)) { return null; }
      const note = asNoteItem(item);
      if (start < 0 || start > end || end > note.title.length) { return null; }
      const token = getStore().editorHistory.begin([note.id], label ?? (text == "\n" ? "Insert line break" : "Insert text"));
      const oldText = note.title;
      const prefix = oldText.substring(0, start);
      const suffix = oldText.substring(end);
      // Use the actual replacement range. A text diff cannot distinguish a paste
      // from its neighbours when they contain the same letters or words.
      const insertedMarks = text.length > 0 && typingFlags != 0
        ? [{ start: 0, end: text.length, flags: typingFlags }] : [];
      const prefixMarks = concatNoteInlineMarks(splitNoteInlineMarks(note.inlineMarks, oldText, start)[0], prefix, insertedMarks, text);
      note.inlineMarks = concatNoteInlineMarks(prefixMarks, prefix + text, splitNoteInlineMarks(note.inlineMarks, oldText, end)[1], suffix);
      // Paste inherits links using the same rule as typing, at the actual selection.
      const insertedUrl = noteUrlForInsertedText(note.urls, oldText, start, end);
      const insertedUrls = text.length > 0 && insertedUrl != null
        ? [{ start: 0, end: text.length, url: insertedUrl }] : [];
      const prefixUrls = concatNoteUrls(splitNoteUrls(note.urls, oldText, start)[0], prefix, insertedUrls, text);
      note.urls = concatNoteUrls(prefixUrls, prefix + text, splitNoteUrls(note.urls, oldText, end)[1], suffix);
      note.title = prefix + text + suffix;
      NoteFns.ensureTitleUrl(note);
      session.lastText = note.title;
      session.typingFlags = typingFlags;
      session.selection = { anchor: start + text.length, focus: start + text.length };
      markDirty(note);
      historyBefore = undefined;
      historyInputType = "";
      getStore().editorHistory.commit(token, historyCaret(session.info, start + text.length));
      return session;
    },
    flushActive,
    saveItem: (item, immediately = true) => {
      markDirty(item);
      if (item.itemType == ItemType.Note) { markDirty(item, "flags"); }
      if (immediately) { void savePending(item.id); }
    },
    preserveUnsavedFields: item => {
      const save = pending.get(item.id);
      if (save == null || save.item.itemType != item.itemType || save.item.origin != item.origin) { return; }
      // A page load can refresh items even while periodic container sync is paused.
      // Keep only the locally edited fields; accept unrelated server updates.
      for (const field of save.fields) {
        if (field == "flags") {
          asNoteItem(item).flags = asNoteItem(save.item).flags;
        } else if (field == "title") {
          asTitledItem(item).title = asTitledItem(save.item).title;
          if (item.itemType == ItemType.Note) {
            asNoteItem(item).inlineMarks = asNoteItem(save.item).inlineMarks.map(mark => ({ ...mark }));
            asNoteItem(item).urls = asNoteItem(save.item).urls.map(url => ({ ...url }));
          }
        } else if (field == "text") {
          asPasswordItem(item).text = asPasswordItem(save.item).text;
        } else if (field.startsWith("column:")) {
          const colNum = Number(field.substring("column:".length));
          const columns = item.itemType == ItemType.Page ? asPageItem(item).tableColumns : asTableItem(item).tableColumns;
          const oldColumns = item.itemType == ItemType.Page ? asPageItem(save.item).tableColumns : asTableItem(save.item).tableColumns;
          if (columns[colNum] && oldColumns[colNum]) { columns[colNum].name = oldColumns[colNum].name; }
        }
      }
      save.item = item;
    },
    flush,
    hasPending: (itemId: string) => pending.has(itemId),
    unsavedCount,
    failedSaveCount,
    pendingSaves,
    failedSaves,
    unsavedText,
    clear: () => {
      active = null;
      historyBefore = undefined;
      historyInputType = "";
      for (const save of pending.values()) { cancelTimer(save); }
      pending.clear();
      updateStatus();
    },
  };
}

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

import { StoreContextModel } from "../store/StoreProvider";
import { acceptClipboardTextForPendingTextItem } from "./text_clipboard_create";
import { edit_replaceNoteSelection, edit_structuralClipboardGuard, replaceLinearSelection, type LinearNoteSelection } from "./edit";
import { normalizeLineBreaks, singleLineTextForPaste } from "../util/editable_text";
import { ItemType } from "../items/base/item";
import { textEditElementId } from "./text_edit_session";
import { parsePastedLines, pasteFieldCell, pasteTableRows, pasteLinesTargetMaybe, showPasteMessage, spreadsheetRows } from "./paste_lines";
import { pasteBlocksIntoNote, pasteCopiedPiecesIntoNote, pasteParagraphsIntoNote } from "./paste_markdown";
import { copiedPiecesFromClipboard } from "./note_clipboard";
import { parsePastedHtmlBlocks } from "./paste_html";
import { pasteFilesMaybe } from "../upload";
import { noteTextForPaste } from "./note_line_breaks";


/**
 * Ctrl/Cmd+Shift+V is the browser's paste as plain text. Its paste event can't be told from an ordinary paste's, so the
 * key down is noted here, and the paste that follows within PLAIN_PASTE_WINDOW_MS takes it. The window is short so that
 * the shortcut pressed with nothing to paste doesn't apply to a later Ctrl+V.
 */
let plainPasteKeyDownMs: number | null = null;
const PLAIN_PASTE_WINDOW_MS = 1000;

/** Called on every key down, before any handler can stop it. */
export function pasteKeyDownListener(ev: KeyboardEvent): void {
  if (ev.code == "KeyV" && (ev.ctrlKey || ev.metaKey) && ev.shiftKey) { plainPasteKeyDownMs = performance.now(); }
}

function takePlainPasteRequest(): boolean {
  const requested = plainPasteKeyDownMs != null && performance.now() - plainPasteKeyDownMs < PLAIN_PASTE_WINDOW_MS;
  plainPasteKeyDownMs = null;
  return requested;
}

export function pasteHandler(store: StoreContextModel, ev: ClipboardEvent, capturedSelection?: LinearNoteSelection) {
  const plain = takePlainPasteRequest();
  if (ev.defaultPrevented) { return; }
  const target = ev.target;
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement ||
      !(target instanceof HTMLElement)) {
    return;
  }
  if (!target.isContentEditable) {
    // Rows first: a copy from a spreadsheet can have an image of the cells as well as their text.
    pasteLinesMaybe(store, ev);
    if (!ev.defaultPrevented) { pasteFilesMaybe(store, ev); }
    return;
  }
  const selection = capturedSelection ?? edit_structuralClipboardGuard(store, ev);
  if (selection === true) { return; }

  const clipboardData = ev.clipboardData;
  if (clipboardData == null) { return; }
  // Do not let HTML-only or image clipboard contents replace selected text.
  // Native inputs/textareas above continue to own their clipboard behaviour.
  ev.preventDefault();
  if (!clipboardData.types.includes("text/plain")) {
    if (clipboardData.files.length > 0) { showPasteMessage(store, "To paste a file or image, first stop editing (Esc)"); }
    return;
  }
  const clipboardText = clipboardData.getData("text/plain");
  if (clipboardText.length == 0) { return; }
  const editInfo = store.overlay.textEditInfo();
  const editingElement = editInfo == null ? null : document.getElementById(textEditElementId(editInfo));
  if (editInfo != null && editingElement != null &&
      (target.contains(editingElement) || editingElement.contains(target))) {
    // A clipboard-created text file receives the original bytes, not note/title normalization.
    if (acceptClipboardTextForPendingTextItem(store, editInfo.itemPath, clipboardText)) {
      return;
    }
    const destination = { element: editingElement, selection: selection || null };
    // A copy of notes from Infumap has all of them, which its html doesn't.
    const copiedPieces = plain ? null : copiedPiecesFromClipboard(clipboardData);
    if (copiedPieces != null && pasteCopiedPiecesIntoNote(store, destination, copiedPieces)) { return; }
    // A copy from a web page, Google Docs etc. has html too, with the structure its plain text has lost.
    const htmlBlocks = plain || !clipboardData.types.includes("text/html")
      ? null
      : parsePastedHtmlBlocks(clipboardData.getData("text/html"));
    if (htmlBlocks != null && pasteBlocksIntoNote(store, destination, htmlBlocks)) { return; }
    if (pasteParagraphsIntoNote(store, destination, normalizeLineBreaks(clipboardText), !plain)) { return; }
  }

  const noteText = noteTextForPaste(store, clipboardText, selection ? selection.startPath : undefined);
  // Only whitespace, which would otherwise replace a selection with nothing.
  if (noteText == "") { return; }
  if (selection) {
    if (noteText != null) { replaceLinearSelection(store, selection, noteText, "Paste"); }
    return;
  }
  if (noteText != null && edit_replaceNoteSelection(store, ev, noteText, "Paste")) { return; }
  const text = singleLineTextForPaste(clipboardText, editInfo?.itemType == ItemType.Password);
  if (text != "") { document.execCommand("insertText", false, text); }
}

/**
 * Outside a text editor, a line can fill a field cell. Other table pastes create one row per line. Anything else, including
 * clipboard contents with no plain text, is left alone and the event is not prevented.
 */
function pasteLinesMaybe(store: StoreContextModel, ev: ClipboardEvent): void {
  const clipboardData = ev.clipboardData;
  if (clipboardData == null || !clipboardData.types.includes("text/plain")) { return; }
  const target = pasteLinesTargetMaybe(store);
  if (target == null) { return; }
  const text = clipboardData.getData("text/plain");
  if (text.includes("\t")) {
    ev.preventDefault();
    const rows = spreadsheetRows(text);
    if (!rows) { showPasteMessage(store, "Check the quotes in the pasted spreadsheet."); return; }
    pasteTableRows(store, target, rows);
    return;
  }
  const lines = parsePastedLines(text);
  if (lines.length == 0) { return; }
  ev.preventDefault();
  if (lines.length == 1 && pasteFieldCell(store, target, lines[0])) { return; }
  pasteTableRows(store, target, lines.map(line => [line]));
}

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

import { asTabularItem } from "../items/base/tabular-item";
import { cellPlacement } from "./table_cell";
import { canChangeAttachments } from "./attachments";
import { CursorEventState } from "./state";
import { HitInfoFns } from "./hit";
import { ContainerItem, asContainerItem } from "../items/base/container-item";
import { itemCanEditChildren } from "../items/base/capabilities-item";
import { NoteFns, NoteItem } from "../items/note-item";
import { TableFns } from "../items/table-item";
import { arrangeNow } from "../layout/arrange";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { VesCache } from "../layout/ves-cache";
import { VeFns, VisualElement, VisualElementFlags, isTableView } from "../layout/visual-element";
import { server } from "../server";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import { normalizeLineBreaks } from "../util/editable_text";
import { Uid } from "../util/uid";
import { parentChainAllowsNewChild, scrollTableToIncludeNewItemRow } from "./create";
import { clearRowRangeSelectionMaybe } from "./row_selection";
import { locallyEditable } from "./structural_text_edit";


const BULLET_MARKER = /^[-*•]\s+(?=\S)/;
const NUMBERED_MARKER = /^\d+[.)]\s+(?=\S)/;

/** Pasting more lines than this asks first. */
export const CONFIRM_LINE_COUNT = 50;
/**
 * Pasting more lines than this is refused. Each note is its own add-item request, undo deletes them one at a time,
 * and the undo entry holds a snapshot of every note (undo history is capped at 8 MB).
 */
export const MAX_LINE_COUNT = 1000;

/**
 * Split pasted plain text into the titles of the notes to create, one per line.
 *
 * For a single column, trim lines and drop blank ones. Spreadsheet rows are parsed separately.
 *
 * List markers ("- ", "* ", "• ", or "1. ", "1) ") are removed only when there are at least two lines and every one of
 * them has the same kind of marker. A lone "1. Introduction", or a list of urls with one line that happens to start
 * with "- ", is text, and stripping it would lose what the user pasted.
 */
export function parsePastedLines(text: string): Array<string> {
  const lines = normalizeLineBreaks(text)
    .split("\n")
    .map(line => line.trim())
    .filter(line => line.length > 0);
  if (lines.length < 2) { return lines; }
  for (const marker of [BULLET_MARKER, NUMBERED_MARKER]) {
    if (lines.every(line => marker.test(line))) {
      return lines.map(line => line.replace(marker, ""));
    }
  }
  return lines;
}

/** Keep the original column index even for a missing cell. Spreadsheets quote
 * text containing tabs, newlines and double quotes. Reject an incomplete row
 * instead of quietly turning part of a quoted value into another field. */
export function spreadsheetRows(text: string): string[][] | null {
  const rows: string[][] = [];
  const input = normalizeLineBreaks(text);
  let row: string[] = [];
  let cell = "";
  let quoted = false;
  let closed = false;
  for (let i = 0; i < input.length; ++i) {
    const ch = input[i];
    if (quoted) {
      if (ch != '"') { cell += ch; }
      else if (input[i + 1] == '"') { cell += '"'; ++i; }
      else { quoted = false; closed = true; }
    } else if (ch == "\t" || ch == "\n") {
      row.push(cell);
      cell = "";
      closed = false;
      if (ch == "\n") { rows.push(row); row = []; }
    } else if (closed) { return null; }
    else if (ch == '"' && !cell) { quoted = true; }
    else { cell += ch; }
  }
  if (quoted) { return null; }
  if (row.length || cell || closed) { rows.push([...row, cell]); }
  return rows;
}

/** Where pasted lines go. */
export interface PasteLinesTarget {
  /** The table view the lines are pasted into. */
  tableVe: VisualElement,
  /** Gets the new notes as children. */
  parentContainer: ContainerItem,
  /** The child of parentContainer (a row's item, or its link) the new notes follow, or null to add them at the end. */
  afterItemId: Uid | null,
}

/**
 * Where to paste lines, from the keyboard focus. A focused table view (a table, or a page arranged as one) gets them at
 * the end. A focused row, or a cell of one, gets them after the row, in the container the row is a child of: that is
 * not the table when the row is in an expanded container.
 *
 * Null when there is nowhere to paste: no table or row is focused, text is being edited, a popup or another overlay is
 * open, undo or redo is running, or the container can't get new items. That includes a container the user doesn't own,
 * which is all of them while signed out (a public page): the server refuses to add children to it. And it includes
 * remote containers: the new notes would be saved to this server, and undo refuses structural changes to them.
 */
export function pasteLinesTargetMaybe(store: StoreContextModel): PasteLinesTarget | null {
  if (store.overlay.anOverlayIsVisible() || store.history.currentPopupSpec() != null || store.editorHistory.busy()) {
    return null;
  }
  const focusPath = store.history.getFocusPathMaybe();
  const focusVe = focusPath == null ? null : VesCache.current.readNode(focusPath);
  if (focusVe == null) { return null; }

  let target: PasteLinesTarget | null = null;
  if (isTableView(focusVe)) {
    target = { tableVe: focusVe, parentContainer: asContainerItem(focusVe.displayItem), afterItemId: null };
  } else if (focusVe.flags & VisualElementFlags.InsideTable) {
    const rowPath = focusVe.flags & VisualElementFlags.Attachment ? focusVe.parentPath : focusPath;
    const rowVe = rowPath == null ? null : VesCache.current.readNode(rowPath);
    const tableVe = rowVe?.parentPath == null ? null : VesCache.current.readNode(rowVe.parentPath);
    if (tableVe == null || !isTableView(tableVe)) { return null; }
    const row = TableFns.tableVisibleRows(store, tableVe).find(row => row.path == rowPath);
    if (row == null) { return null; }
    target = { tableVe, parentContainer: row.parentContainer, afterItemId: row.item.id };
  }
  if (target == null) { return null; }

  const parent = target.parentContainer;
  if (!locallyEditable(store, parent, itemCanEditChildren) || !parentChainAllowsNewChild(parent.id)) { return null; }
  return target;
}

/** One line aimed at a field cell in the focused table is a field value. Leave
 * multi-line and first-column pastes on the existing row insertion path. */
export function pasteFieldCell(store: StoreContextModel, target: PasteLinesTarget, line: string): boolean {
  const table = target.tableVe;
  const point = CursorEventState.getLatestDesktopPx(store);
  if (!TableFns.isInsideViewport(store, table, point)) { return false; }
  const hit = HitInfoFns.getTableContainerVe(HitInfoFns.hit(store, point, [], false));
  if (!hit || VeFns.veToPath(hit) != VeFns.veToPath(table)) { return false; }
  const { insertRow, attachmentPos } = TableFns.tableModifiableColRow(store, table, point);
  const column = attachmentPos + 1;
  if (column < 1 || !asTabularItem(table.displayItem).tableColumns[column]) { return false; }
  const row = TableFns.tableVisibleRowAt(store, table, insertRow);
  if (!row) { return false; }
  const holder = TableFns.tableAttachmentTargetAtRow(store, table, insertRow);
  if (!holder || !canChangeAttachments(store, holder) || !parentChainAllowsNewChild(holder.id)) {
    showPasteMessage(store, "This row cannot receive attachments.");
    return true;
  }
  const cell = TableFns.emptyCellAt(store, table, insertRow, column);
  if (cell?.kind != "field") {
    showPasteMessage(store, "Choose an empty cell or edit the existing value.");
    return true;
  }
  store.textEdit.flushActive();
  const placement = cellPlacement(holder, cell);
  const note = NoteFns.create(holder.ownerId, holder.id, RelationshipToParent.Attachment, line, placement.ordering);
  note.field = placement.field;
  NoteFns.ensureTitleUrl(note);
  const token = store.editorHistory.begin([holder.id, note.id], "Paste field");
  itemState.add(note);
  store.editorHistory.track(server.addItem(note, null));
  clearRowRangeSelectionMaybe(store);
  store.history.setFocus(VeFns.addVeidToPath({ itemId: note.id, linkIdMaybe: null }, row.path));
  arrangeNow(store, "paste-bound-cell");
  store.editorHistory.commit(token);
  return true;
}

/**
 * Add each row and its supplied fields in one undo step. Validate the whole
 * rectangle before adding the first row, including values in hidden columns.
 *
 * In a container sorted by title, the notes are added at the end of its orderings and the sort places them. Inserting
 * them after a row there would mean finding a gap between orderings that are not in the order of its children.
 */
export function pasteTableRows(store: StoreContextModel, target: PasteLinesTarget, rows: string[][]): boolean {
  if (!rows.length) { return false; }
  const columns = asTabularItem(target.tableVe.displayItem).tableColumns;
  const extra = rows.findIndex(row => row.slice(columns.length).some(value => value !== ""));
  if (extra >= 0) {
    showPasteMessage(store, 'Row ' + (extra + 1) + ' has values beyond the ' + columns.length + ' configured columns. Add fields first.');
    return false;
  }
  const count = rows.reduce((sum, row) => sum + 1 + row.slice(1).filter(Boolean).length, 0);
  if (count > MAX_LINE_COUNT) {
    showPasteMessage(store, "This paste would create " + count + " items. The limit is " + MAX_LINE_COUNT + ".");
    return false;
  }
  if (count > CONFIRM_LINE_COUNT && !window.confirm("Add " + rows.length + " rows (" + count + " items)?")) { return false; }

  const parentId = target.parentContainer.id;
  const tablePath = VeFns.veToPath(target.tableVe);
  const inOrderingOrder = itemState.childrenAreInOrderingOrder(parentId);
  const ownerId = store.user.getUser().userId;

  store.textEdit.flushActive();
  const token = store.editorHistory.begin([parentId], rows.length == 1 ? "Paste row" : `Paste ${rows.length} rows`);
  let afterId = inOrderingOrder ? target.afterItemId : null;
  let lastNote: NoteItem | null = null;
  for (const row of rows) {
    const ordering = afterId == null
      ? itemState.newOrderingAtEndOfChildren(parentId)
      : itemState.newOrderingDirectlyAfterChild(parentId, afterId);
    const note = NoteFns.create(ownerId, parentId, RelationshipToParent.Child, row[0], ordering);
    NoteFns.ensureTitleUrl(note);
    store.editorHistory.include(token, note.id);
    itemState.add(note);
    store.editorHistory.track(server.addItem(note, null));
    for (let column = 1; column < row.length; ++column) {
      if (row[column] === "") { continue; }
      const placement = cellPlacement(note, { kind: "field", name: columns[column].name });
      const value = NoteFns.create(ownerId, note.id, RelationshipToParent.Attachment, row[column], placement.ordering);
      value.field = placement.field;
      NoteFns.ensureTitleUrl(value);
      store.editorHistory.include(token, value.id);
      itemState.add(value);
      store.editorHistory.track(server.addItem(value, null));
    }
    if (inOrderingOrder) { afterId = note.id; }
    lastNote = note;
  }

  clearRowRangeSelectionMaybe(store);
  scrollTableToIncludeNewItemRow(store, target.tableVe, lastNote!, 0);
  store.history.setFocus(VeFns.addVeidToPath({ itemId: lastNote!.id, linkIdMaybe: null }, tablePath));
  arrangeNow(store, "paste-lines-create-notes");
  store.editorHistory.commit(token);
  return true;
}

export function showPasteMessage(store: StoreContextModel, text: string): void {
  const message = { text, type: TransientMessageType.Info };
  store.overlay.toolbarTransientMessage.set(message);
  setTimeout(() => {
    if (store.overlay.toolbarTransientMessage.get() === message) { store.overlay.toolbarTransientMessage.set(null); }
  }, 4500);
}

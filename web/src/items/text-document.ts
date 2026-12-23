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

import { arrangeNow, requestArrange } from "../layout/arrange";
import { switchToPage } from "../layout/navigation";
import { GRID_SIZE } from "../constants";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { PageFlags, TableFlags } from "./base/flags-item";
import { itemCanEdit } from "./base/capabilities-item";
import { isAnswerOrInAnswer } from "./work-item";
import { Item, ItemType } from "./base/item";
import { ItemFns } from "./base/item-polymorphism";
import { ItemIconMode, NoteFns, NoteItem } from "./note-item";
import {
  parseTextDocumentBlocks,
  type TextDocumentBlock,
  type TextDocumentDividerBlock,
  type TextDocumentInlineText,
  type TextDocumentLinkIconHint,
  type TextDocumentTableBlock,
  type TextDocumentTableRow,
  type TextDocumentTextBlock,
} from "./markdown-blocks";
import { DividerFns } from "./divider-item";
import { ArrangeAlgorithm, DEFAULT_DOCUMENT_WIDTH_BL, PageFns, PageItem, asPageItem, isPage } from "./page-item";
import { TableFns, TableItem } from "./table-item";
import { generatedColumnNames, TableColumn } from "./base/tabular-item";
import { asTextItem, isText, type ChatAttachmentSource, type TextItem } from "./text-item";
import { base64ArrayBuffer } from "../util/base64ArrayBuffer";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import { server, serverOrRemote } from "../server";
import { localFetch } from "../util/localSession";
import { newOrdering, newOrderingAtEnd } from "../util/ordering";
import { EMPTY_UID, Uid } from "../util/uid";
import { fetchRemoteFileText, openRemoteFileInNewTab } from "../util/remoteFile";

type TextDocumentGeneratedItems = {
  rootChildren: Array<Item>,
  tableChildrenByTableId: { [id: string]: Array<Item> },
  attachmentsByParentId: { [id: string]: Array<Item> },
  allItems: Array<Item>,
};

const readonlyCapabilities = { edit: false, move: false };
const readonlyCopyableCapabilities = { edit: false, move: false, copy: true };
const virtualSourceTextIdByPageId = new Map<Uid, Uid>();
const textContentPromises = new Map<string, Promise<string>>();
const MARKDOWN_DOCUMENT_PAGE_COLOR_INDEX = 6;
const MIN_GENERATED_TABLE_COLUMN_WIDTH_BL = 3;
const GENERATED_TABLE_TEXT_SCORE_CAP = 120;
const GENERATED_TABLE_LONG_WORD_SCORE_CAP = 40;
const MARKDOWN_LINK_ICON_EMOJI = "\u{1f517}";

function integerColumnWidthsGr(totalWidthGr: number, columnCount: number): Array<number> {
  const safeColumnCount = Math.max(1, columnCount);
  const integerTotalWidthGr = Math.max(1, Math.round(totalWidthGr));
  const baseWidthGr = Math.floor(integerTotalWidthGr / safeColumnCount);
  const remainderGr = integerTotalWidthGr - baseWidthGr * safeColumnCount;
  return Array.from({ length: safeColumnCount }, (_, i) => baseWidthGr + (i < remainderGr ? 1 : 0));
}

function weightedIntegerColumnWidthsGr(totalWidthGr: number, weights: Array<number>, minWidthGr: number): Array<number> {
  if (weights.length == 0) { return []; }

  const integerTotalWidthGr = Math.max(1, Math.round(totalWidthGr));
  const safeWeights = weights.map(w => Number.isFinite(w) && w > 0 ? w : 1);
  const totalWeight = safeWeights.reduce((sum, w) => sum + w, 0);
  if (totalWeight <= 0) { return integerColumnWidthsGr(integerTotalWidthGr, weights.length); }

  const integerMinWidthGr = Math.max(0, Math.round(minWidthGr));
  const effectiveMinWidthGr = Math.min(integerMinWidthGr, Math.floor(integerTotalWidthGr / weights.length));
  const remainingWidthGr = integerTotalWidthGr - effectiveMinWidthGr * weights.length;
  const exactWidthsGr = safeWeights.map(w => effectiveMinWidthGr + remainingWidthGr * w / totalWeight);
  const integerWidthsGr = exactWidthsGr.map(Math.floor);
  const remainderGr = integerTotalWidthGr - integerWidthsGr.reduce((sum, w) => sum + w, 0);
  const fractionalOrder = exactWidthsGr
    .map((widthGr, i) => ({ i, fraction: widthGr - Math.floor(widthGr) }))
    .sort((a, b) => b.fraction - a.fraction || a.i - b.i);
  for (let i = 0; i < remainderGr; ++i) {
    integerWidthsGr[fractionalOrder[i % fractionalOrder.length].i] += 1;
  }

  return integerWidthsGr;
}

function setTransientMessage(store: StoreContextModel, text: string, type: TransientMessageType): void {
  store.overlay.toolbarTransientMessage.set({ text, type });
  setTimeout(() => { store.overlay.toolbarTransientMessage.set(null); }, 1500);
}

function markClientOnly(item: Item): void {
  item.clientOnly = true;
}

function stableUid(input: string): Uid {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  let h3 = 0x85ebca6b;
  let h4 = 0xc2b2ae35;
  for (let i = 0; i < input.length; ++i) {
    const c = input.charCodeAt(i);
    h1 = Math.imul(h1 ^ c, 0x01000193);
    h2 = Math.imul(h2 ^ c, 0x85ebca6b);
    h3 = Math.imul(h3 ^ c, 0xc2b2ae35);
    h4 = Math.imul(h4 ^ c, 0x27d4eb2d);
  }
  const hex = (n: number) => (n >>> 0).toString(16).padStart(8, "0");
  return `${hex(h1)}${hex(h2)}${hex(h3)}${hex(h4)}`;
}

function sourceKey(textItem: TextItem): string {
  if (textItem.chatAttachmentSource != null) {
    return chatAttachmentSourceKey(textItem.chatAttachmentSource);
  }
  return `${textItem.origin ?? ""}|${textItem.id}`;
}

/** Keyed by the attachment, not the item, so items showing the same attachment share its text. */
function chatAttachmentSourceKey(source: ChatAttachmentSource): string {
  return `chat-attachment|${source.origin ?? ""}|${source.queryItemId}|${source.attachmentId}`;
}

export function textDocumentUrl(textItem: TextItem): string {
  if (textItem.origin == null) {
    return `/${textItem.id}`;
  }
  return `/remote/${encodeURIComponent(textItem.origin)}/${textItem.id}`;
}

async function fetchLocalFileText(itemId: string): Promise<string> {
  const response = await localFetch(`/files/${itemId}`, { method: "GET" });
  if (!response.ok || response.status !== 200) {
    throw new Error(`Text file fetch failed: ${response.status}`);
  }
  return response.text();
}

export async function fetchTextItemContent(textItem: TextItem): Promise<string> {
  if (!canOpenTextItem(textItem)) { throw new Error("This text item cannot be opened."); }
  if (textItem.clientText != null) { return textItem.clientText; }
  const key = sourceKey(textItem);
  const existing = textContentPromises.get(key);
  if (existing) { return existing; }

  const attachment = textItem.chatAttachmentSource;
  const promise = (attachment != null
    ? server.loadChatAttachment(attachment.queryItemId, attachment.attachmentId, attachment.origin)
    : textItem.origin == null
      ? fetchLocalFileText(textItem.id)
      : fetchRemoteFileText(textItem.origin, textItem.id))
    .catch((e) => {
      textContentPromises.delete(key);
      throw e;
    });
  textContentPromises.set(key, promise);
  return promise;
}

/** Makes a chat attachment's text available before the server has it, as for a message just sent. */
export function seedChatAttachmentContent(source: ChatAttachmentSource, text: string): void {
  textContentPromises.set(chatAttachmentSourceKey(source), Promise.resolve(text));
}

/**
 * The base64 content to add an item with, if it is a text item whose text is only in the client: a copy of a chat
 * attachment, or an item with `clientText`. It becomes an ordinary text item with its own content; otherwise null. The
 * copy no longer refers to the chat afterwards.
 */
export async function clientTextCopyData(item: Item): Promise<string | null> {
  if (!isText(item)) { return null; }
  const textItem = asTextItem(item);
  if (textItem.chatAttachmentSource == null && textItem.clientText == null) { return null; }
  const text = await fetchTextItemContent(textItem);
  delete textItem.chatAttachmentSource;
  delete textItem.clientText;
  // Copied, because base64ArrayBuffer encodes the whole buffer.
  return base64ArrayBuffer(new TextEncoder().encode(text).slice().buffer);
}

// Older transcripts can contain private tool results, including in a cached file response.
export function canOpenTextItem(textItem: TextItem): boolean {
  return textItem.mimeType != "application/x-infumap-chat";
}

export function isMarkdownTextItem(textItem: TextItem): boolean {
  const mimeType = (textItem.mimeType ?? "").toLowerCase();
  const title = textItem.title.toLowerCase();
  return mimeType == "text/markdown" ||
    title.endsWith(".md") ||
    title.endsWith(".markdown");
}


function applyTextItemDocumentOptions(page: PageItem, textItem: TextItem): void {
  if (textItem.documentWidthBl != null) {
    page.docWidthBl = textItem.documentWidthBl;
  }
  if (textItem.documentShowTitle === true) {
    page.flags &= ~PageFlags.HideDocumentTitle;
  } else {
    page.flags |= PageFlags.HideDocumentTitle;
  }
}

function createTextDocumentPage(
  textItem: TextItem,
  virtual: boolean,
  overrides: {
    ownerId?: Uid,
    parentId?: Uid,
    relationshipToParent?: string,
    ordering?: Uint8Array,
  } = {},
): PageItem {
  const page = PageFns.create(
    overrides.ownerId ?? textItem.ownerId,
    overrides.parentId ?? textItem.parentId ?? EMPTY_UID,
    overrides.relationshipToParent ?? textItem.relationshipToParent,
    textItem.title,
    overrides.ordering ?? (virtual ? textItem.ordering : newOrdering()),
  );
  page.id = virtual
    ? stableUid(`text-document-page:${textItem.id}`)
    : page.id;
  if (virtual) {
    markClientOnly(page);
    page.capabilities = readonlyCapabilities;
    if (isMarkdownTextItem(textItem)) { page.backgroundColorIndex = MARKDOWN_DOCUMENT_PAGE_COLOR_INDEX; }
  } else {
    page.capabilities = null;
  }
  page.arrangeAlgorithm = ArrangeAlgorithm.Document;
  page.childrenLoaded = true;
  page.orderChildrenBy = "";
  page.flags &= ~PageFlags.HideDocumentTitle;
  page.spatialPositionGr = textItem.spatialPositionGr;
  page.spatialWidthGr = textItem.spatialWidthGr;
  applyTextItemDocumentOptions(page, textItem);
  return page;
}

function applyMarkdownLinkIconHint(
  note: NoteItem,
  text: { linkIconHints: Array<TextDocumentLinkIconHint> },
): void {
  if (!text.linkIconHints.some(hint => hint.start == 0 && hint.start < hint.end)) { return; }
  note.emoji = MARKDOWN_LINK_ICON_EMOJI;
  note.iconMode = ItemIconMode.Symbol;
}

function createNoteForBlock(
  virtualSource: TextItem | null,
  ownerId: Uid,
  pageId: Uid,
  block: TextDocumentTextBlock,
  ordering: Uint8Array,
): NoteItem {
  const note = NoteFns.create(ownerId, pageId, RelationshipToParent.Child, block.title, ordering);
  note.inlineMarks = block.inlineMarks;
  note.urls = block.urls;
  applyMarkdownLinkIconHint(note, block);
  if (virtualSource != null) {
    markClientOnly(note);
    note.id = stableUid(`text-document-block:${virtualSource.id}:${block.kind}:${block.start}:${block.end}:${block.ordinal}`);
    note.capabilities = readonlyCopyableCapabilities;
  }
  note.flags = block.noteFlags;
  return note;
}

function tableColumnForBlock(block: TextDocumentTableBlock, index: number, name: string, widthGr: number): TableColumn {
  const column: TableColumn = { name, widthGr };
  const alignment = block.alignments[index];
  if (alignment == "center" || alignment == "right") { column.align = alignment; }
  return column;
}

function createNoteForTableRow(
  virtualSource: TextItem | null,
  ownerId: Uid,
  tableId: Uid,
  block: TextDocumentTableBlock,
  row: TextDocumentTableRow,
  ordering: Uint8Array,
): NoteItem {
  const firstCell = row.cells[0] ?? { title: "", inlineMarks: [], urls: [], linkIconHints: [] };
  const note = NoteFns.create(ownerId, tableId, RelationshipToParent.Child, firstCell.title, ordering);
  note.inlineMarks = firstCell.inlineMarks;
  note.urls = firstCell.urls;
  applyMarkdownLinkIconHint(note, firstCell);
  if (virtualSource != null) {
    markClientOnly(note);
    note.id = stableUid(`text-document-table-row:${virtualSource.id}:${block.start}:${row.start}:${row.end}:${row.ordinal}`);
    note.capabilities = readonlyCopyableCapabilities;
  }
  return note;
}

function createNoteForTableCell(
  virtualSource: TextItem | null,
  ownerId: Uid,
  rowId: Uid,
  block: TextDocumentTableBlock,
  row: TextDocumentTableRow,
  cellIndex: number,
  cell: TextDocumentInlineText,
  ordering: Uint8Array,
): NoteItem {
  const note = NoteFns.create(ownerId, rowId, RelationshipToParent.Attachment, cell.title, ordering);
  note.inlineMarks = cell.inlineMarks;
  note.urls = cell.urls;
  applyMarkdownLinkIconHint(note, cell);
  if (virtualSource != null) {
    markClientOnly(note);
    note.id = stableUid(`text-document-table-cell:${virtualSource.id}:${block.start}:${row.start}:${row.end}:${row.ordinal}:${cellIndex}`);
    note.capabilities = readonlyCopyableCapabilities;
  }
  return note;
}

function createDividerForBlock(
  virtualSource: TextItem | null,
  ownerId: Uid,
  pageId: Uid,
  pageWidthBl: number,
  block: TextDocumentDividerBlock,
  ordering: Uint8Array,
): Item {
  const divider = DividerFns.create(ownerId, pageId, RelationshipToParent.Child, ordering, "horizontal");
  if (virtualSource != null) {
    markClientOnly(divider);
    divider.id = stableUid(`text-document-divider:${virtualSource.id}:${block.start}:${block.end}:${block.ordinal}`);
    divider.capabilities = readonlyCopyableCapabilities;
  }
  divider.spatialWidthGr = Math.max(1, pageWidthBl) * GRID_SIZE;
  divider.spatialHeightGr = GRID_SIZE;
  return divider;
}

function generatedTableWidthGr(documentWidthBl: number): number {
  const widthBl = Number.isFinite(documentWidthBl)
    ? Math.max(1, documentWidthBl)
    : DEFAULT_DOCUMENT_WIDTH_BL;
  return Math.max(1, Math.round(widthBl * GRID_SIZE));
}

function tableCellTextWidthScore(text: string): number {
  const normalized = text.replace(/\s+/g, " ").trim();
  if (normalized == "") { return 0; }

  const longestWordLength = normalized
    .split(/\s+/g)
    .reduce((longest, word) => Math.max(longest, word.length), 0);
  const cappedTextLength = Math.min(normalized.length, GENERATED_TABLE_TEXT_SCORE_CAP);
  const cappedLongestWordLength = Math.min(longestWordLength, GENERATED_TABLE_LONG_WORD_SCORE_CAP);
  return cappedTextLength * 0.7 + cappedLongestWordLength * 1.3;
}

function tableColumnTextWeight(block: TextDocumentTableBlock, columnIndex: number): number {
  const scores = [tableCellTextWidthScore(block.columns[columnIndex] ?? "")];
  for (const row of block.rows) {
    scores.push(tableCellTextWidthScore(row.cells[columnIndex]?.title ?? ""));
  }

  const nonEmptyScores = scores.filter(score => score > 0);
  if (nonEmptyScores.length == 0) { return 1; }

  const maxScore = Math.max(...nonEmptyScores);
  const averageScore = nonEmptyScores.reduce((sum, score) => sum + score, 0) / nonEmptyScores.length;
  return Math.pow(maxScore * 0.75 + averageScore * 0.25, 0.8);
}

function generatedTableColumnWidthsGr(totalWidthGr: number, block: TextDocumentTableBlock): Array<number> {
  const weights = block.columns.map((_, i) => tableColumnTextWeight(block, i));
  return weightedIntegerColumnWidthsGr(
    totalWidthGr,
    weights,
    MIN_GENERATED_TABLE_COLUMN_WIDTH_BL * GRID_SIZE,
  );
}

function createTableForBlock(
  virtualSource: TextItem | null,
  ownerId: Uid,
  parentId: Uid,
  tableWidthGr: number,
  block: TextDocumentTableBlock,
  ordering: Uint8Array,
): TableItem {
  const table = TableFns.create(ownerId, parentId, RelationshipToParent.Child, "", ordering);
  // Preserve the row order of the source Markdown in both the preview and the editable copy.
  table.orderChildrenBy = "";
  if (virtualSource != null) {
    markClientOnly(table);
    table.id = stableUid(`text-document-table:${virtualSource.id}:${block.start}:${block.end}:${block.ordinal}`);
    table.capabilities = readonlyCopyableCapabilities;
  }
  const columnWidthsGr = generatedTableColumnWidthsGr(tableWidthGr, block);
  table.tableColumns = generatedColumnNames(block.columns).map((name, i) => tableColumnForBlock(block, i, name, columnWidthsGr[i]));
  table.numberOfVisibleColumns = table.tableColumns.length;
  table.flags |= TableFlags.ShowColHeader | TableFlags.HideTitle | TableFlags.WrapRows;
  table.spatialWidthGr = tableWidthGr;
  // Sized to its rows once they are created (TableFns.fitGeneratedTableHeight).
  table.childrenLoaded = true;
  return table;
}

/** A table for a markdown table block: a row note per row, with the cells after the first as its attachments. */
function createTableItemsForBlock(
  virtualSource: TextItem | null,
  ownerId: Uid,
  parentId: Uid,
  tableWidthGr: number,
  block: TextDocumentTableBlock,
  ordering: Uint8Array,
): { table: TableItem, rows: Array<{ item: Item, attachments: Array<Item> }> } {
  const table = createTableForBlock(virtualSource, ownerId, parentId, tableWidthGr, block, ordering);
  const rows: Array<{ item: Item, attachments: Array<Item> }> = [];
  const rowOrderings: Array<Uint8Array> = [];
  for (const row of block.rows) {
    const rowOrdering = newOrderingAtEnd(rowOrderings);
    rowOrderings.push(rowOrdering);
    const rowNote = createNoteForTableRow(virtualSource, ownerId, table.id, block, row, rowOrdering);

    const attachments: Array<Item> = [];
    const attachmentOrderings: Array<Uint8Array> = [];
    for (let i = 1; i < table.tableColumns.length; ++i) {
      const cell = row.cells[i];
      if (!cell || !cell.title.trim()) { continue; }
      const ordering = newOrderingAtEnd(attachmentOrderings);
      attachmentOrderings.push(ordering);
      const note = createNoteForTableCell(virtualSource, ownerId, rowNote.id, block, row, i, cell, ordering);
      note.field = table.tableColumns[i].name;
      attachments.push(note);
    }
    rows.push({ item: rowNote, attachments });
  }
  TableFns.fitGeneratedTableHeight(table, rows);
  return { table, rows };
}

/**
 * The items of a new table for a markdown table block, tableWidthGr wide and as tall as its rows, up to a limit. The
 * table comes first, and each row before its attachments.
 */
export function createMarkdownTableItems(
  ownerId: Uid,
  parentId: Uid,
  tableWidthGr: number,
  block: TextDocumentTableBlock,
  ordering: Uint8Array,
): Array<Item> {
  const { table, rows } = createTableItemsForBlock(null, ownerId, parentId, tableWidthGr, block, ordering);
  return [table, ...rows.flatMap(row => [row.item, ...row.attachments])];
}

function createTextDocumentItems(
  virtualSource: TextItem | null,
  ownerId: Uid,
  page: PageItem,
  blocks: Array<TextDocumentBlock>,
): TextDocumentGeneratedItems {
  const result: TextDocumentGeneratedItems = {
    rootChildren: [],
    tableChildrenByTableId: {},
    attachmentsByParentId: {},
    allItems: [],
  };
  const rootOrderings: Array<Uint8Array> = [];
  for (const block of blocks) {
    const ordering = newOrderingAtEnd(rootOrderings);
    rootOrderings.push(ordering);

    if (block.kind == "divider") {
      const divider = createDividerForBlock(virtualSource, ownerId, page.id, page.docWidthBl, block, ordering);
      result.rootChildren.push(divider);
      result.allItems.push(divider);
      continue;
    }

    if (block.kind != "table") {
      const note = createNoteForBlock(virtualSource, ownerId, page.id, block, ordering);
      result.rootChildren.push(note);
      result.allItems.push(note);
      continue;
    }

    const { table, rows } = createTableItemsForBlock(
      virtualSource, ownerId, page.id, generatedTableWidthGr(page.docWidthBl), block, ordering);
    result.rootChildren.push(table);
    result.allItems.push(table);
    result.tableChildrenByTableId[table.id] = rows.map(row => row.item);
    for (const row of rows) {
      result.allItems.push(row.item, ...row.attachments);
      result.attachmentsByParentId[row.item.id] = row.attachments;
    }
  }
  return result;
}

function toVirtualServerObject(item: Item): object {
  const result = ItemFns.toObject(item) as any;
  if (item.clientOnly === true) {
    result.clientOnly = true;
  }
  if (item.capabilities != null) {
    result.capabilities = item.capabilities;
  }
  return result;
}

function toVirtualServerObjects(items: Array<Item>): Array<object> {
  return items.map(toVirtualServerObject);
}

function toVirtualServerObjectMap(itemsByParentId: { [id: string]: Array<Item> }): { [id: string]: Array<object> } {
  const result: { [id: string]: Array<object> } = {};
  for (const parentId of Object.keys(itemsByParentId)) {
    result[parentId] = toVirtualServerObjects(itemsByParentId[parentId]);
  }
  return result;
}

function upsertVirtualPageShell(textItem: TextItem): PageItem {
  const page = createTextDocumentPage(textItem, true);
  const storedPage = asPageItem(itemState.upsertItemFromServerObject(toVirtualServerObject(page), null));
  storedPage.childrenLoaded = true;
  storedPage.computed_children = [];
  storedPage.computed_attachments = [];
  storedPage.capabilities = readonlyCapabilities;
  virtualSourceTextIdByPageId.set(storedPage.id, textItem.id);
  return storedPage;
}

function upsertVirtualProjection(textItem: TextItem, blocks: Array<TextDocumentBlock>): PageItem {
  const storedPage = upsertVirtualPageShell(textItem);

  const generated = createTextDocumentItems(textItem, textItem.ownerId, storedPage, blocks);
  const attachmentServerObjectsByParentId = toVirtualServerObjectMap(generated.attachmentsByParentId);
  itemState.applyContainerSnapshotFromServerObjects(storedPage.id, toVirtualServerObjects(generated.rootChildren), {}, null);
  for (const tableId of Object.keys(generated.tableChildrenByTableId)) {
    itemState.applyContainerSnapshotFromServerObjects(
      tableId,
      toVirtualServerObjects(generated.tableChildrenByTableId[tableId]),
      attachmentServerObjectsByParentId,
      null,
    );
    const table = itemState.getAsContainerItem(tableId);
    if (table != null) {
      table.childrenLoaded = true;
    }
  }
  storedPage.childrenLoaded = true;
  return storedPage;
}

async function projectVirtualTextDocument(textItem: TextItem): Promise<() => PageItem> {
  const text = await fetchTextItemContent(textItem);
  return () => upsertVirtualProjection(textItem, parseTextDocumentBlocks(text, isMarkdownTextItem(textItem)));
}

export function createPendingTextDocumentPage(
  textItem: TextItem,
  ownerId: Uid,
  parentId: Uid,
  ordering: Uint8Array,
): PageItem {
  const page = createTextDocumentPage(textItem, false, {
    ownerId,
    parentId,
    relationshipToParent: RelationshipToParent.Child,
    ordering,
  });
  page.capabilities = null;
  page.backgroundColorIndex = 0;
  page.childrenLoaded = true;
  page.computed_children = [];
  page.computed_attachments = [];
  return page;
}

export async function createMaterializedTextDocumentItems(textItem: TextItem, page: PageItem): Promise<Array<Item>> {
  const text = await fetchTextItemContent(textItem);
  const blocks = parseTextDocumentBlocks(text, isMarkdownTextItem(textItem));
  return createTextDocumentItems(null, page.ownerId, page, blocks).allItems;
}

export function isVirtualTextDocumentPage(pageId: Uid): boolean {
  return virtualSourceTextIdByPageId.has(pageId);
}

export function sourceTextItemForVirtualTextDocumentPage(pageId: Uid): TextItem | null {
  const sourceTextId = virtualSourceTextIdByPageId.get(pageId);
  if (sourceTextId == null) { return null; }
  const source = itemState.get(sourceTextId);
  if (source == null || source.itemType != ItemType.Text) { return null; }
  return source as TextItem;
}

/**
 * The text item whose title a virtual document page's title edits, if it can be edited. The page itself is read-only
 * (its content is a projection of the text item's), but its title is the text item's, so it is edited there. Not for a
 * client-only source, such as a chat attachment or a chat turn as markdown, which has nowhere to save it.
 */
export function titleEditableSourceForVirtualTextDocumentPage(pageId: Uid): TextItem | null {
  const source = sourceTextItemForVirtualTextDocumentPage(pageId);
  if (source == null || source.clientOnly || source.chatAttachmentSource != null || !itemCanEdit(source) || isAnswerOrInAnswer(source)) { return null; }
  return source;
}

export function isMarkdownTextDocumentPage(pageId: Uid): boolean {
  const source = sourceTextItemForVirtualTextDocumentPage(pageId);
  return source != null && isMarkdownTextItem(source);
}

export function openTextItemFileInNewTab(store: StoreContextModel, textItem: TextItem): void {
  if (!canOpenTextItem(textItem)) { return; }
  if (textItem.chatAttachmentSource != null) {
    // A chat attachment is not a file on the server: open its text from here.
    void fetchTextItemContent(textItem)
      .then(text => {
        const url = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
        window.open(url, "_blank", "noopener");
        window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
      })
      .catch(e => {
        console.error(`Could not open chat attachment '${textItem.chatAttachmentSource?.attachmentId}':`, e);
        setTransientMessage(store, "could not open the attachment", TransientMessageType.Error);
      });
    return;
  }
  if (textItem.origin == null) {
    window.open('/files/' + textItem.id, '_blank', 'noopener');
    return;
  }
  void openRemoteFileInNewTab(textItem.origin, textItem.id)
    .catch((e) => {
      console.error(`Could not open remote text file '${textItem.id}' from '${textItem.origin}':`, e);
      setTransientMessage(store, "could not open text file", TransientMessageType.Error);
    });
}

export function persistVirtualTextDocumentPageOptions(store: StoreContextModel, page: PageItem): void {
  const source = sourceTextItemForVirtualTextDocumentPage(page.id);
  if (source == null || isAnswerOrInAnswer(source)) { return; }
  source.documentWidthBl = page.docWidthBl;
  source.documentShowTitle = !(page.flags & PageFlags.HideDocumentTitle);
  void serverOrRemote.updateItem(source)
    .catch((e) => {
      console.error("Failed to persist text document page options:", e);
      setTransientMessage(store, "could not save text document settings", TransientMessageType.Error);
    });
}

export async function prepareTextDocumentProjection(store: StoreContextModel, textItem: TextItem, navigationRequestId: number): Promise<PageItem | null> {
  if (!canOpenTextItem(textItem)) { return null; }
  const project = await projectVirtualTextDocument(textItem);
  if (!store.history.isNavigationRequestCurrent(navigationRequestId)) { return null; }
  return project();
}

const pendingVirtualPageTextIds = new Set<Uid>();
const failedVirtualPageTextIds = new Set<Uid>();

/**
 * The virtual document page for textItem, if it exists and is current (its content may not be loaded yet).
 */
function currentVirtualTextDocumentPageMaybe(textItem: TextItem): PageItem | null {
  const pageId = stableUid(`text-document-page:${textItem.id}`);
  if (virtualSourceTextIdByPageId.get(pageId) != textItem.id) { return null; }
  const page = itemState.get(pageId);
  if (page == null || !isPage(page) || asPageItem(page).title != textItem.title) { return null; }
  return asPageItem(page);
}

/**
 * The virtual document page for textItem, for use where arrange needs the page but can't await it.
 * Analogous to a page whose children are not loaded yet: if necessary the page is created synchronously
 * (so it can be rendered immediately), and its content is projected in the background, requesting an
 * arrange when done.
 */
export function virtualTextDocumentPage(store: StoreContextModel, textItem: TextItem): PageItem {
  let page = currentVirtualTextDocumentPageMaybe(textItem);
  if (page == null) {
    const shell = createTextDocumentPage(textItem, true);
    page = asPageItem(itemState.upsertItemFromServerObject(toVirtualServerObject(shell), null));
    page.capabilities = readonlyCapabilities;
    page.childrenLoaded = false;
    virtualSourceTextIdByPageId.set(page.id, textItem.id);
  }
  if (!page.childrenLoaded) {
    loadVirtualTextDocumentPageContentMaybe(store, textItem);
  }
  return page;
}

function loadVirtualTextDocumentPageContentMaybe(store: StoreContextModel, textItem: TextItem): void {
  if (pendingVirtualPageTextIds.has(textItem.id) || failedVirtualPageTextIds.has(textItem.id)) { return; }
  pendingVirtualPageTextIds.add(textItem.id);
  projectVirtualTextDocument(textItem)
    .then(project => {
      project();
      requestArrange(store, "text-document-virtual-page-ready");
    })
    .catch(e => {
      failedVirtualPageTextIds.add(textItem.id);
      console.error("Failed to project text document:", e);
    })
    .finally(() => {
      pendingVirtualPageTextIds.delete(textItem.id);
    });
}

export async function openTextDocumentProjection(store: StoreContextModel, textItem: TextItem, updateHistory: boolean = true, clearHistory: boolean = false): Promise<void> {
  const navigationRequestId = store.history.beginNavigationRequest();
  let navigationApplied = false;
  try {
    const page = await prepareTextDocumentProjection(store, textItem, navigationRequestId);
    if (page == null) { return; }
    const pageVeid = { itemId: page.id, linkIdMaybe: null };
    navigationApplied = true;
    if (clearHistory) {
      store.history.setHistoryToSinglePage(pageVeid, undefined, textItem.id);
    } else if (store.history.currentPageVeid()?.itemId != page.id) {
      store.history.pushPageVeid(pageVeid, undefined, textItem.id);
    } else {
      store.history.setFocus(store.history.currentPagePath()!);
    }
    const url = textDocumentUrl(textItem);
    store.history.writeBrowserEntry(url, updateHistory && window.location.pathname != url ? "push" : "restore");
    store.currentUrlPath.set(updateHistory ? url : window.location.pathname);
    store.overlay.setTextEditInfo(store.history, null, true);
    arrangeNow(store, "text-document-open");
  } catch (e) {
    if (!navigationApplied && !store.history.isNavigationRequestCurrent(navigationRequestId)) { return; }
    console.error("Failed to open text document projection:", e);
    setTransientMessage(store, "could not open text document", TransientMessageType.Error);
  }
}

export async function materializeTextDocumentPage(store: StoreContextModel, textItem: TextItem): Promise<Uid | null> {
  const ordering = textItem.relationshipToParent == RelationshipToParent.Child
    ? itemState.newOrderingDirectlyAfterChild(textItem.parentId, textItem.id)
    : textItem.relationshipToParent == RelationshipToParent.Attachment
      ? itemState.newOrderingAtEndOfAttachments(textItem.parentId)
      : newOrdering();
  const page = createTextDocumentPage(textItem, false);
  page.relationshipToParent = textItem.relationshipToParent;
  page.parentId = textItem.parentId;
  page.ordering = ordering;
  // Directly after the text item, so in its band if it is pinned.
  page.pinnedTo = textItem.relationshipToParent == RelationshipToParent.Child ? textItem.pinnedTo : null;
  page.capabilities = null;

  const generatedItems = await createMaterializedTextDocumentItems(textItem, page);
  itemState.add(page);
  for (const item of generatedItems) {
    itemState.add(item);
  }
  requestArrange(store, "text-document-materialize-local");

  try {
    await server.addItem(page, null);
    for (const item of generatedItems) {
      await server.addItem(item, null);
    }
    requestArrange(store, "text-document-materialize-complete");
    return page.id;
  } catch (e) {
    console.error("Failed to materialize text document:", e);
    for (const item of generatedItems.reverse()) {
      itemState.delete(item.id);
    }
    itemState.delete(page.id);
    requestArrange(store, "text-document-materialize-rollback");
    throw e;
  }
}

export async function materializeTextDocumentPageAndOpen(store: StoreContextModel, textItem: TextItem): Promise<Uid | null> {
  store.history.beginNavigationRequest();
  try {
    const pageId = await materializeTextDocumentPage(store, textItem);
    if (pageId != null && isPage(itemState.get(pageId))) {
      switchToPage(store, { itemId: pageId, linkIdMaybe: null }, true, false, false);
      setTransientMessage(store, "document page created", TransientMessageType.Info);
    }
    return pageId;
  } catch (e) {
    console.error("Failed to create document page from text item:", e);
    setTransientMessage(store, "could not create document page", TransientMessageType.Error);
    return null;
  }
}

export async function materializeVirtualTextDocumentPage(store: StoreContextModel, virtualPageId: Uid): Promise<Uid | null> {
  const virtualPage = itemState.get(virtualPageId);
  if (virtualPage != null && isPage(virtualPage)) {
    persistVirtualTextDocumentPageOptions(store, asPageItem(virtualPage));
  }
  const source = sourceTextItemForVirtualTextDocumentPage(virtualPageId);
  if (source == null) { return null; }
  return materializeTextDocumentPageAndOpen(store, source);
}

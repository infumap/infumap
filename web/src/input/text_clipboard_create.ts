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

import { finishClipboardCell } from "./table_cell";
import { requestArrange } from "../layout/arrange";
import { VeFns } from "../layout/visual-element";
import { server } from "../server";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import { base64ArrayBuffer } from "../util/base64ArrayBuffer";
import { setCaretPosition } from "../util/caret";
import { currentUnixTimeSeconds } from "../util/lang";
import { EMPTY_CONTENT_EDITABLE_PLACEHOLDER, trimNewline } from "../util/string";
import { asTextItem, isClipboardTextCreateItem, TextItem } from "../items/text-item";
import { ItemFns } from "../items/base/item-polymorphism";

export const MAX_CLIPBOARD_TEXT_BYTES = 1024 * 1024;

const encoder = new TextEncoder();

function exactArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

function clipboardBytesIfAllowed(text: string): Uint8Array | null {
  if (text.length == 0) {
    return null;
  }
  const bytes = encoder.encode(text);
  if (bytes.byteLength > MAX_CLIPBOARD_TEXT_BYTES) {
    return null;
  }
  return bytes;
}

function titleElementId(itemPath: string): string {
  return itemPath + ":title";
}

function focusTitleForClipboardText(itemPath: string): void {
  requestAnimationFrame(() => {
    const el = document.getElementById(titleElementId(itemPath));
    if (!(el instanceof HTMLElement)) { return; }
    el.focus();
    setCaretPosition(el, 0);
  });
}

function clearPlaceholderTitleElement(itemPath: string): void {
  const el = document.getElementById(titleElementId(itemPath));
  if (!(el instanceof HTMLElement)) { return; }
  el.textContent = EMPTY_CONTENT_EDITABLE_PLACEHOLDER;
  el.classList.remove("italic", "text-neutral-500");
  setCaretPosition(el, 0);
}

export function acceptClipboardTextForPendingTextItem(
  store: StoreContextModel,
  itemPath: string,
  text: string,
): boolean {
  const item = itemState.get(VeFns.veidFromPath(itemPath).itemId);
  if (!isClipboardTextCreateItem(item)) {
    return false;
  }
  const textItem = asTextItem(item);
  if (textItem.clipboardTextCreateState != "awaiting-paste") {
    return false;
  }

  const bytes = clipboardBytesIfAllowed(text);
  if (bytes == null) {
    return true;
  }

  store.overlay.pasteTextHintPath.set(null);
  const now = currentUnixTimeSeconds();
  textItem.clipboardTextContent = text;
  textItem.clipboardTextCreateState = "editing-title";
  textItem.title = "";
  textItem.originalCreationDate = now;
  textItem.lastModifiedDate = now;
  textItem.mimeType = "text/plain";
  textItem.fileSizeBytes = bytes.byteLength;

  clearPlaceholderTitleElement(itemPath);
  requestArrange(store, "clipboard-text-accepted");
  focusTitleForClipboardText(itemPath);
  return true;
}

export function finishPendingClipboardTextItem(
  store: StoreContextModel,
  itemPath: string,
  titleText: string,
): boolean {
  const item = itemState.get(VeFns.veidFromPath(itemPath).itemId);
  if (!isClipboardTextCreateItem(item)) {
    return false;
  }

  const textItem = asTextItem(item);
  store.overlay.pasteTextHintPath.set(null);
  if (textItem.clipboardTextCreateState == "persisting") {
    return true;
  }

  if (textItem.clipboardTextCreateState == "awaiting-paste" || textItem.clipboardTextContent == null) {
    itemState.delete(textItem.id);
    finishClipboardCell(textItem, false);
    requestArrange(store, "clipboard-text-discard");
    return true;
  }

  finishClipboardCell(textItem, true);
  const bytes = encoder.encode(textItem.clipboardTextContent);
  textItem.title = trimNewline(titleText);
  textItem.fileSizeBytes = bytes.byteLength;
  textItem.mimeType = "text/plain";
  textItem.lastModifiedDate = currentUnixTimeSeconds();
  textItem.clipboardTextCreateState = "persisting";

  const base64Data = base64ArrayBuffer(exactArrayBuffer(bytes));
  void server.addItem(textItem, base64Data)
    .then(returnedItem => {
      const currentItem = itemState.get(textItem.id);
      if (currentItem != null && isClipboardTextCreateItem(currentItem)) {
        const persistedItem = asTextItem(ItemFns.fromObject(returnedItem, null));

        // Keep the existing object alive: a drag that started while this request
        // was in flight still holds a reference to it. Replacing it here would
        // make the drag update a stale object and persist the pre-drag location.
        currentItem.origin = persistedItem.origin;
        currentItem.capabilities = persistedItem.capabilities;
        currentItem.originalCreationDate = persistedItem.originalCreationDate;
        currentItem.mimeType = persistedItem.mimeType;
        currentItem.fileSizeBytes = persistedItem.fileSizeBytes;
        delete currentItem.clientOnly;
        delete currentItem.clipboardTextCreateState;
        delete currentItem.clipboardTextContent;

        // Updates are intentionally skipped while the add request is in flight.
        // Flush the live object now so any move or edit made during that window is
        // persisted after the item exists, using the server-authoritative data
        // fields returned by add-item.
        void server.updateItem(currentItem)
          .catch(error => console.warn("Failed to persist changes made while creating clipboard text item:", error));
      }
      requestArrange(store, "clipboard-text-persisted");
    })
    .catch(error => {
      console.warn("Failed to create text item from clipboard:", error);
      textItem.clipboardTextCreateState = "editing-title";
      requestArrange(store, "clipboard-text-persist-failed");
    });

  return true;
}

export function finishActivePendingClipboardTextItem(store: StoreContextModel): boolean {
  const textEditInfo = store.overlay.textEditInfo();
  if (textEditInfo == null) {
    return false;
  }

  const editingDomId = textEditInfo.colNum != null
    ? textEditInfo.itemPath + ":col" + textEditInfo.colNum
    : titleElementId(textEditInfo.itemPath);
  const editingDomEl = document.getElementById(editingDomId);
  const titleText = editingDomEl instanceof HTMLInputElement
    ? editingDomEl.value
    : editingDomEl instanceof HTMLElement
      ? editingDomEl.innerText
      : "";
  return finishPendingClipboardTextItem(store, textEditInfo.itemPath, titleText);
}

export function prepareNewTextItemForClipboardCreate(textItem: TextItem): void {
  textItem.clientOnly = true;
  textItem.clipboardTextCreateState = "awaiting-paste";
  textItem.clipboardTextContent = null;
}

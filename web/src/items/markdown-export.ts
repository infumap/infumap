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

import { commitActiveTextEdit } from "../input/edit";
import { commitActiveToolbarTitleEdit } from "../input/toolbar_title";
import { server } from "../server";
import { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import { Item } from "./base/item";
import { isComposite } from "./composite-item";
import { ArrangeAlgorithm, asPageItem, isPage } from "./page-item";
import { isTable } from "./table-item";


/**
 * Whether the item can be copied or downloaded as Markdown: a document page, a composite or a table, stored on this
 * server and owned by the user, since the server renders it from what it has stored. Not a page made in the browser
 * to show a text file as a document, or an item from another server.
 */
export function itemHasMarkdownExport(store: StoreContextModel, item: Item): boolean {
  if (item.clientOnly === true || item.origin != null || item.ownerId != store.user.getUserMaybe()?.userId) {
    return false;
  }
  return isComposite(item) || isTable(item) ||
    (isPage(item) && asPageItem(item).arrangeAlgorithm == ArrangeAlgorithm.Document);
}

/** Copies the item's Markdown to the clipboard. */
export async function copyItemMarkdown(store: StoreContextModel, item: Item): Promise<void> {
  const exported = await fetchItemMarkdown(store, item);
  if (exported == null) { return; }
  try {
    await navigator.clipboard.writeText(exported.markdown);
    showMessage(store, "copied as Markdown", TransientMessageType.Info);
  } catch (e) {
    console.error("Could not write Markdown to the clipboard:", e);
    showMessage(store, "could not copy to the clipboard", TransientMessageType.Error);
  }
}

/** Downloads the item's Markdown as a .md file named after its title. */
export async function downloadItemMarkdown(store: StoreContextModel, item: Item): Promise<void> {
  const exported = await fetchItemMarkdown(store, item);
  if (exported == null) { return; }
  const url = URL.createObjectURL(new Blob([exported.markdown], { type: "text/markdown;charset=utf-8" }));
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = markdownFileName(exported.title, isComposite(item) ? "composite" : "untitled");
  anchor.rel = "noopener";
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

async function fetchItemMarkdown(store: StoreContextModel, item: Item): Promise<{ title: string, markdown: string } | null> {
  // Commands run in order, so committing first means an edit in progress is saved before the server renders.
  commitActiveToolbarTitleEdit(store);
  commitActiveTextEdit(store);
  try {
    const response = await server.getItemMarkdown(item.id);
    return { title: response.title, markdown: withWebLinks(response.markdown) };
  } catch (e) {
    console.error(`Could not get item '${item.id}' as Markdown:`, e);
    showMessage(store, "could not get the Markdown", TransientMessageType.Error);
    return null;
  }
}

/**
 * The server writes links to items as infumap:// links, which mean nothing outside Infumap. Outside it, the item's web
 * address opens it (after signing in). Links the user wrote in notes are written the same way and are rewritten too.
 */
export function withWebLinks(markdown: string): string {
  return markdown.replace(/infumap:\/\/([0-9a-f]{32})\b/g, (_, id: string) => `${window.location.origin}/${id}`);
}

/**
 * A file name for the title: characters file systems refuse become "_", and runs of whitespace one space. The title
 * is the file name, not a heading in the file, because a .md file opened in Infumap takes its title from its name.
 */
export function markdownFileName(title: string, fallback: string): string {
  const name = title.replace(/[\\/:*?"<>|\u0000-\u001f\u007f]/g, "_").replace(/\s+/g, " ").trim().slice(0, 120).trim();
  return `${name.length == 0 ? fallback : name}.md`;
}

function showMessage(store: StoreContextModel, text: string, type: TransientMessageType): void {
  const message = { text, type };
  store.overlay.toolbarTransientMessage.set(message);
  window.setTimeout(() => {
    if (store.overlay.toolbarTransientMessage.get() === message) { store.overlay.toolbarTransientMessage.set(null); }
  }, 2000);
}

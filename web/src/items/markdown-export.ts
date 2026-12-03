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
import { whenLocalMutationsSettled } from "../server";
import { StoreContextModel } from "../store/StoreProvider";
import { Item } from "./base/item";
import { isComposite } from "./composite-item";
import { ArrangeAlgorithm, asPageItem, isPage } from "./page-item";
import { isTable } from "./table-item";


/**
 * Whether the item can be shown as Markdown: a document page, a composite or a table, stored on this server and owned
 * by the user, since the server renders it from what it has stored. Not a page made in the browser to show a text
 * file as a document, or an item from another server.
 */
export function itemHasMarkdownExport(store: StoreContextModel, item: Item): boolean {
  if (item.clientOnly === true || item.origin != null || item.ownerId != store.user.getUserMaybe()?.userId) {
    return false;
  }
  return isComposite(item) || isTable(item) ||
    (isPage(item) && asPageItem(item).arrangeAlgorithm == ArrangeAlgorithm.Document);
}

/**
 * Opens the item's Markdown as plain text in a new tab. One entry instead of separate copy and download entries: the
 * text is seen at once, and the browser copies it (select all) or saves it (named after the item by the server).
 */
export async function openItemMarkdown(store: StoreContextModel, item: Item): Promise<void> {
  // An edit in progress is saved by a queued command, and the tab's request does not go through the queue, so it
  // waits for the save. The tab is opened now, while this is still the click, or the browser blocks it as a popup.
  commitActiveToolbarTitleEdit(store);
  commitActiveTextEdit(store);
  const url = `/files/${item.id}/markdown`;
  const tab = window.open("", "_blank");
  if (tab == null) {
    window.open(url, "_blank", "noopener");
    return;
  }
  tab.opener = null;
  await whenLocalMutationsSettled();
  tab.location.href = url;
}

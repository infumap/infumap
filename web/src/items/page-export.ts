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
import { isPage } from "./page-item";


/**
 * Whether the item can be exported: a page stored on this server and owned by the user, since the server builds the
 * export from what it has stored.
 */
export function itemHasPageExport(store: StoreContextModel, item: Item): boolean {
  if (item.clientOnly === true || item.origin != null || item.ownerId != store.user.getUserMaybe()?.userId) {
    return false;
  }
  return isPage(item);
}

/**
 * Downloads the page as a zip: its Markdown and the images and files it shows. The server streams it and names it
 * after the page (from Content-Disposition), so a plain link download is enough: no blob is built in the browser,
 * which a page of photos would make gigabytes large.
 */
export async function downloadPageExport(store: StoreContextModel, item: Item): Promise<void> {
  // An edit in progress is saved by a queued command, and the download does not go through the queue, so it waits
  // for the save.
  commitActiveToolbarTitleEdit(store);
  commitActiveTextEdit(store);
  await whenLocalMutationsSettled();
  const link = document.createElement("a");
  link.href = `/files/${item.id}/export.zip`;
  link.download = "";
  document.body.appendChild(link);
  link.click();
  link.remove();
}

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

import { requestArrange } from "../layout/arrange";
import { initiateLoadChildItemsMaybe, initiateLoadItemMaybe } from "../layout/load";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { VeFns } from "../layout/visual-element";
import { server, type SearchResult, type SearchResponse } from "../server";
import { itemState } from "../store/ItemState";
import type { StoreContextModel } from "../store/StoreProvider";
import { TransientMessageType } from "../store/StoreProvider_Overlay";
import type { SearchRequest } from "../store/StoreProvider_Search";
import { SEARCH_WORKSPACE_UID } from "../util/uid";
import { asContainerItem, isContainer } from "./base/container-item";

function removeResultsPage(store: StoreContextModel): void {
  const { layout } = store.search;
  if (layout.pageId == null) { return; }
  itemState.pruneRelationshipSubtreeIfCurrent(layout.pageId, SEARCH_WORKSPACE_UID, RelationshipToParent.Child);
  layout.pageId = null;
  layout.linkIds = [];
}

export function discardSearch(store: StoreContextModel): void {
  removeResultsPage(store);
  store.search.clear();
  requestArrange(store, "search-clear-results");
}

async function warmResultItemDetails(store: StoreContextModel, resultItemId: string): Promise<void> {
  await initiateLoadItemMaybe(store, resultItemId);

  const targetItem = itemState.get(resultItemId);
  if (!targetItem) {
    return;
  }

  if (isContainer(targetItem) && !asContainerItem(targetItem).childrenLoaded) {
    await initiateLoadChildItemsMaybe(store, VeFns.veidFromItems(targetItem, null));
  }
}

function warmSearchResults(store: StoreContextModel, result: SearchResult[]): void {
  const resultIds = [...new Set(result
    .map(r => r.path[r.path.length - 1]?.id)
    .filter((id): id is string => !!id))];
  void Promise.all(resultIds.map(id => warmResultItemDetails(store, id)));
}

export async function runSearch(store: StoreContextModel, text: string): Promise<void> {
  if (!text) { discardSearch(store); return; }
  // Send even an unavailable collection. The server returns no matches and the picker explains why.
  const request = store.search.begin(text, store.general.searchScope());
  requestArrange(store, "search-start");
  await fetchSearchPage(store, request);
}

/** Keyboard and button activation share the same request and pending state. */
export async function loadMoreSearchResults(store: StoreContextModel): Promise<boolean> {
  const request = store.search.beginMore();
  return request != null && fetchSearchPage(store, request);
}

async function fetchSearchPage(store: StoreContextModel, request: SearchRequest): Promise<boolean> {
  let response: SearchResponse;
  try {
    response = await server.search(null, request.text, request.page, request.scope);
  } catch (error) {
    if (!store.search.finish(request, null)) { return false; }
    if (request.page == 1) {
      removeResultsPage(store);
      requestArrange(store, "search-failed");
    }
    const message = { text: error instanceof Error ? error.message : String(error), type: TransientMessageType.Error };
    store.overlay.toolbarTransientMessage.set(message);
    window.setTimeout(() => {
      if (store.overlay.toolbarTransientMessage.get() === message) { store.overlay.toolbarTransientMessage.set(null); }
    }, 1500);
    return false;
  }

  if (!store.search.finish(request, response)) { return false; }
  if (!store.search.session()?.results.length) { removeResultsPage(store); }
  requestArrange(store, "search-results");
  warmSearchResults(store, response.results);
  return true;
}

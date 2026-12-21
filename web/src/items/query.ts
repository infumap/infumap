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
import { initiateLoadChildItemsMaybe, initiateLoadItemMaybe } from "../layout/load";
import { RelationshipToParent } from "../layout/relationship-to-parent";
import { VisualElementPath, VeFns } from "../layout/visual-element";
import { server, type ChatSkillMention } from "../server";
import { itemState } from "../store/ItemState";
import { StoreContextModel } from "../store/StoreProvider";
import type { SearchSession } from "../store/StoreProvider_PerItem";
import type { ChatDraftAttachment } from "./chat-attachment";
import { asContainerItem, isContainer } from "./base/container-item";
import type { Uid } from "../util/uid";
import { PinnedTo } from "./base/item";
import {
  clearQueryChat,
  ensureTemporaryQueryChatPage,
  canContinueQueryChat,
  submitQueryChatMessage,
} from "./chat";
import {
  QueryItem,
  getQueryRuntime,
  setQueryMode,
  setQuerySearchFocusedResultIndex,
  setQuerySearchArrangeAlgorithm,
  setQueryText,
  updateQueryRuntime,
} from "./query-item";

export interface QuerySearchOptions {
  shouldApply?: () => boolean,
}

export function clearQuerySearchSelection(store: StoreContextModel, queryItem: QueryItem): void {
  setQuerySearchFocusedResultIndex(store, queryItem, -1);
}

function setSearchSession(store: StoreContextModel, queryItem: QueryItem, session: SearchSession | null): void {
  const empty = session == null || session.results.length == 0;
  const pageId = getQueryRuntime(store, queryItem).search.resultsPageId;
  if (empty && pageId != null) {
    itemState.pruneRelationshipSubtreeIfCurrent(pageId, queryItem.id, RelationshipToParent.Child);
  }
  updateQueryRuntime(store, queryItem, current => ({
    ...current,
    search: empty ? { session, resultsPageId: null, resultLinkIds: [] } : { ...current.search, session },
  }));
}

export function clearQuerySearch(store: StoreContextModel, queryItem: QueryItem, arrangeReason?: string): void {
  setSearchSession(store, queryItem, null);
  setQueryMode(store, queryItem, null);
  clearQuerySearchSelection(store, queryItem);
  if (arrangeReason != null) {
    requestArrange(store, arrangeReason);
  }
}

export function resetQuerySearchSession(store: StoreContextModel, queryItem: QueryItem, arrangeReason?: string): void {
  clearQuerySearch(store, queryItem);
  setQueryText(store, queryItem, "");
  if (arrangeReason != null) {
    requestArrange(store, arrangeReason);
  }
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

function warmQuerySearchResults(store: StoreContextModel, result: Array<{ path: Array<{ id: string }> }>): void {
  const resultIds = [...new Set(result
    .map(r => r.path[r.path.length - 1]?.id)
    .filter((id): id is string => !!id))];
  void Promise.all(resultIds.map(id => warmResultItemDetails(store, id)));
}

export async function runQuerySearch(
  store: StoreContextModel,
  queryItem: QueryItem,
  text: string,
  options: QuerySearchOptions,
): Promise<boolean> {
  if (text == "") {
    clearQuerySearch(store, queryItem, "search-clear-results");
    return true;
  }

  // An unavailable collection is sent anyway: the server finds nothing, never everything, and the scope control
  // says why.
  const scope = store.general.searchScope();
  setQueryMode(store, queryItem, "search");
  setQuerySearchArrangeAlgorithm(store, queryItem, store.general.searchResultsArrangeAlgorithm());
  requestArrange(store, "query-search-start");

  const response = await server.search(null, text, 1, scope).catch(error => {
    // Keep the previous results visible while loading, but don't leave them under a failed query.
    if (!options.shouldApply || options.shouldApply()) {
      clearQuerySearch(store, queryItem, "search-failed");
    }
    throw error;
  });
  if (options.shouldApply && !options.shouldApply()) {
    return false;
  }

  setSearchSession(store, queryItem, { text, scope, page: 1, ...response });
  setQuerySearchFocusedResultIndex(store, queryItem, -1);
  requestArrange(store, "search-results");
  warmQuerySearchResults(store, response.results);
  return true;
}

export async function loadMoreQuerySearchResults(
  store: StoreContextModel,
  queryItem: QueryItem,
  options: QuerySearchOptions = {},
): Promise<boolean> {
  const session = getQueryRuntime(store, queryItem).search.session;
  if (!session?.hasMore) { return false; }

  const page = session.page + 1;
  const response = await server.search(null, session.text, page, session.scope);
  if ((options.shouldApply && !options.shouldApply()) || getQueryRuntime(store, queryItem).search.session !== session) {
    return false;
  }

  setSearchSession(store, queryItem, {
    ...session, page, results: [...session.results, ...response.results], hasMore: response.hasMore,
  });
  requestArrange(store, "search-more-results");
  warmQuerySearchResults(store, response.results);
  return true;
}

/** Returns false if the message was not recorded, and should be given back to the user as a draft. */
export async function startQueryChat(
  store: StoreContextModel,
  queryItem: QueryItem,
  initialText: string,
  queryItemPath: VisualElementPath,
  attachments: Array<ChatDraftAttachment> = [],
  skillMentions: Array<ChatSkillMention> = [],
  sentFromPageId: Uid | null = null,
): Promise<boolean> {
  clearQueryChat(store, queryItem);
  ensureTemporaryQueryChatPage(store, queryItem);

  setQueryMode(store, queryItem, "chat");
  store.history.setFocus(queryItemPath);
  store.overlay.autoFocusChatInput.set(true);
  arrangeNow(store, "query-start-chat");
  return await submitQueryChatMessage(store, queryItem, initialText, attachments, skillMentions, sentFromPageId);
}

/** Whether a query item is an existing conversation rather than New Chat. */
export function isQueryChatHistoryEntry(store: StoreContextModel, queryItem: QueryItem): boolean {
  return canContinueQueryChat(store, queryItem) && queryItem.pinnedTo != PinnedTo.Top;
}

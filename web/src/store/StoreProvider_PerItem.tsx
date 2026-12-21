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

import { EMPTY_VEID, Veid } from "../layout/visual-element";
import { BooleanSignal, InfuSignal, NumberSignal, createBooleanSignal, createInfuSignal, createNumberSignal } from "../util/signals";
import { createChatDraft } from "../items/chat-draft";
import type { GenerationSettings } from "../items/generation";
import type { LoadChatAttachment, SearchResult } from "../server";
import { EVERYTHING_SCOPE, appliedProfileRef, cloneQueryConfiguration, type AppliedProfile, type InitialQuerySetup, type QueryChatFixedSetup, type QueryConfiguration } from "../items/query-configuration";
import type { ArrangeAlgorithm } from "../items/page-item";
import type { Uid } from "../util/uid";

export type QueryMode = "search" | "chat" | null;
export type ChatCapability = string;

export interface QueryChatActivityToolCall {
  callId: string,
  name: string,
  source?: string,
  status: "running" | "complete" | "awaiting_approval",
  summary: string | null,
  arguments?: unknown,
  query?: string,
  url?: string,
  durationMs?: number,
  resultPreview?: unknown,
  /** What a write would do, from a plan made without writing; only while it waits for approval. */
  preview?: unknown,
}

export type ReviewApproval = "required" | "approved" | "declined" | "timed_out" | "unavailable";

export interface PrivacyReview {
  round: number,
  durationMs: number,
  request: { model: string, messages: Array<{ role: string, content: string }> } | null,
  httpStatus?: number | null,
  response?: unknown,
  error?: string | null,
  calls: Array<{
    callId: string,
    decision: "allow" | "ask" | "deny",
    reason: string,
    approval: ReviewApproval | null,
  }>,
}

export interface ChatResponseInfo {
  provider: string,
  model: string,
  effort: string | null,
  contextLength: number | null,
  finishReason: string | null,
  promptTokens: number | null,
  cachedTokens: number | null,
  completionTokens: number | null,
  generation?: GenerationSettings,
  reasoningTokens: number | null,
  prefillTps: number | null,
  generationTps: number | null,
  firstTokenMs: number | null,
  firstAnswerMs: number | null,
  lastTokenMs: number | null,
  durationMs: number | null,
}

export interface QueryChatActivityModelRound {
  info?: ChatResponseInfo,
  privacyReview?: PrivacyReview,
  number: number,
  reasoning: string,
  answer: string,
  toolCalls: Array<QueryChatActivityToolCall>,
  complete: boolean,
}

export interface QueryChatCompletedActivity {
  requestId: string,
  assistantRootIds: Array<Uid>,
  /** The user's message the turn answers. */
  promptText: string,
  assistantText: string,
  rounds: Array<QueryChatActivityModelRound>,
  startedAt: number,
  completedAt: number,
}

export type QueryChatLoadState = "unloaded" | "loading" | "loaded" | "failed";

export interface QueryRuntime {
  draft: ReturnType<typeof createChatDraft>,
  mode: QueryMode,
  text: string,
  configuration: QueryConfiguration,
  /** False until a complete profile or recorded configuration is applied. */
  configurationInitialized: boolean,
  appliedProfile: AppliedProfile | null,
  /** Items chosen in the chat as its scope, in the order added. Applying a profile leaves them unchanged. */
  scopeItemIds: Array<Uid>,
  search: {
    resultsPageId: Uid | null,
    resultLinkIds: Array<Uid>,
  },
  chat: {
    pageId: Uid | null,
    composerHeightPx: number | null,
    activityHeightPx: number | null,
    rootItemIds: Array<Uid>,
    /** Roots that note an unsuccessful turn's outcome, rather than being a user or assistant turn. */
    outcomeRootIds: Array<Uid>,
    /** Failed turns retained in model history, keyed by the outcome note, even when there were no reads. */
    recoveredToolCalls: Record<Uid, Array<QueryChatActivityToolCall>>,
    /**
     * The transcript revision to send with the next turn. The server's transcript holds the model history; the client
     * keeps none.
     */
    revision: number,
    /** Whether the transcript has been loaded into the chat view since the chat was last cleared. */
    loadState: QueryChatLoadState,
    /** Covers preparation and streaming, independent of whether the composer is mounted. */
    requestId: Uid | null,
    /** A transcript load observed a response owned by another view or client. */
    runningElsewhere: boolean,
    completedActivities: Array<QueryChatCompletedActivity>,
    /** The recorded request and its attachments, keyed by the "You" composite, including unsuccessful turns. */
    userTurns: Record<Uid, { requestId: string, attachments: Array<LoadChatAttachment> }>,
    contextTokens: number | null,
    contextTokensExact: boolean,
    /** Set by the chat's first turn, after which scope and tools can't change. */
    fixedSetup: QueryChatFixedSetup | null,
  },
}

export interface PerItemStoreContextModel {
  getSelectedListPageItem: (listPageVeid: Veid) => Veid,
  setSelectedListPageItem: (listPageVeid: Veid, selectedVeid: Veid) => void,

  getFocusedListPageItem: (listPageVeid: Veid) => Veid,
  setFocusedListPageItem: (listPageVeid: Veid, focusedVeid: Veid) => void,
  clearFocusedListPageItem: (listPageVeid: Veid) => void,

  getTableScrollYPos: (veid: Veid) => number,
  setTableScrollYPos: (veid: Veid, pos: number) => void,

  /** The scroll position of a fixed height note's text, in lines of its text. */
  getNoteScrollYPos: (veid: Veid) => number,
  setNoteScrollYPos: (veid: Veid, pos: number) => void,

  getPageScrollXProp: (veid: Veid) => number,
  setPageScrollXProp: (veid: Veid, prop: number) => void,

  getPageScrollYProp: (veid: Veid) => number,
  setPageScrollYProp: (veid: Veid, prop: number) => void,

  /** The scroll position of a pinned top / bottom band of a list page, as for the list itself (getPageScrollYProp). */
  getListPageBandScrollYProp: (veid: Veid, band: "top" | "bottom") => number,
  setListPageBandScrollYProp: (veid: Veid, band: "top" | "bottom", prop: number) => void,

  getCompositeIsCollapsed: (veid: Veid) => boolean,
  setCompositeIsCollapsed: (veid: Veid, collapsed: boolean) => void,

  getSearchQuery: (itemId: string) => string,
  setSearchQuery: (itemId: string, query: string) => void,

  getQueryMode: (itemId: string) => QueryMode,
  setQueryMode: (itemId: string, mode: QueryMode) => void,

  getQueryRuntime: (itemId: string) => QueryRuntime,
  updateQueryRuntime: (itemId: string, update: (runtime: QueryRuntime) => QueryRuntime) => QueryRuntime,

  getSearchResults: (itemId: string) => Array<SearchResult> | null,
  setSearchResults: (itemId: string, results: Array<SearchResult> | null) => void,

  getSearchHasMoreResults: (itemId: string) => boolean,
  setSearchHasMoreResults: (itemId: string, hasMore: boolean) => void,

  getSearchLoadedPageCount: (itemId: string) => number,
  setSearchLoadedPageCount: (itemId: string, pageCount: number) => void,


  getSearchFocusedResultIndex: (itemId: string) => number,
  setSearchFocusedResultIndex: (itemId: string, index: number) => void,

  getSearchArrangeAlgorithm: (itemId: string) => ArrangeAlgorithm | null,
  setSearchArrangeAlgorithm: (itemId: string, arrangeAlgorithm: ArrangeAlgorithm) => void,

  clear: () => void,
}

export function makePerItemStore(
  initialSetup: () => InitialQuerySetup | null = () => null,
): PerItemStoreContextModel {
  // TODO (LOW): Unsure if lots of these signals, after lots of navigation, will create a perf issue. possibly
  // want to keep the number under control on page changes (delete those with value 0).
  const tableScrollPositions = new Map<string, NumberSignal>();
  const noteScrollPositions = new Map<string, NumberSignal>();
  const pageScrollXPxs = new Map<string, NumberSignal>();
  const pageScrollYPxs = new Map<string, NumberSignal>();
  const listPageBandScrollYProps = new Map<string, NumberSignal>();
  const compositeCollapsedStates = new Map<string, BooleanSignal>();
  const selectedItems = new Map<string, InfuSignal<Veid>>();
  const focusedItems = new Map<string, InfuSignal<Veid>>();
  const queryRuntimes = new Map<string, InfuSignal<QueryRuntime>>();
  const searchResults = new Map<string, InfuSignal<Array<SearchResult> | null>>();
  const searchHasMoreResults = new Map<string, InfuSignal<boolean>>();
  const searchLoadedPageCounts = new Map<string, NumberSignal>();
  const searchFocusedResultIndexes = new Map<string, NumberSignal>();
  const searchArrangeAlgorithms = new Map<string, InfuSignal<ArrangeAlgorithm>>();

  const veidKey = (veid: Veid): string =>
    veid.itemId + (veid.linkIdMaybe == null ? "" : "[" + veid.linkIdMaybe + "]");

  const newQueryRuntime = (): QueryRuntime => {
    const setup = initialSetup();
    return {
      draft: createChatDraft(),
      mode: null,
      text: "",
      configuration: setup == null
        ? { scope: EVERYTHING_SCOPE, model: null, capabilities: [], privacyMode: "guarded" }
        : cloneQueryConfiguration(setup.configuration),
      configurationInitialized: setup != null,
      appliedProfile: appliedProfileRef(setup?.profile ?? null),
      scopeItemIds: [],
      search: {
        resultsPageId: null,
        resultLinkIds: [],
      },
      chat: {
        pageId: null,
        composerHeightPx: null,
        activityHeightPx: null,
        rootItemIds: [],
        outcomeRootIds: [],
        recoveredToolCalls: {},
        revision: 0,
        loadState: "unloaded",
        requestId: null,
        runningElsewhere: false,
        completedActivities: [],
        userTurns: {},
        contextTokens: null,
        contextTokensExact: false,
        fixedSetup: null,
      },
    };
  };

  const getQueryRuntimeSignal = (itemId: string): InfuSignal<QueryRuntime> => {
    if (!queryRuntimes.get(itemId)) {
      queryRuntimes.set(itemId, createInfuSignal<QueryRuntime>(newQueryRuntime()));
    }
    return queryRuntimes.get(itemId)!;
  };

  const getQueryRuntime = (itemId: string): QueryRuntime =>
    getQueryRuntimeSignal(itemId).get();

  const updateQueryRuntime = (itemId: string, update: (runtime: QueryRuntime) => QueryRuntime): QueryRuntime => {
    const signal = getQueryRuntimeSignal(itemId);
    const next = update(signal.get());
    signal.set(next);
    return next;
  };

  const getTableScrollYPos = (veid: Veid): number => {
    const key = veidKey(veid);
    if (!tableScrollPositions.get(key)) {
      tableScrollPositions.set(key, createNumberSignal(0.0));
    }
    return tableScrollPositions.get(key)!.get();
  };

  const setTableScrollYPos = (veid: Veid, pos: number): void => {
    const key = veidKey(veid);
    if (!tableScrollPositions.get(key)) {
      tableScrollPositions.set(key, createNumberSignal(pos));
      return;
    }
    tableScrollPositions.get(key)!.set(pos);
  };

  const getNoteScrollYPos = (veid: Veid): number => {
    const key = veidKey(veid);
    if (!noteScrollPositions.get(key)) {
      noteScrollPositions.set(key, createNumberSignal(0.0));
    }
    return noteScrollPositions.get(key)!.get();
  };

  const setNoteScrollYPos = (veid: Veid, pos: number): void => {
    const key = veidKey(veid);
    if (!noteScrollPositions.get(key)) {
      noteScrollPositions.set(key, createNumberSignal(pos));
      return;
    }
    noteScrollPositions.get(key)!.set(pos);
  };

  const getPageScrollXProp = (veid: Veid): number => {
    const key = veidKey(veid);
    if (!pageScrollXPxs.get(key)) {
      pageScrollXPxs.set(key, createNumberSignal(0.0));
    }
    return pageScrollXPxs.get(key)!.get();
  };

  const setPageScrollXProp = (veid: Veid, prop: number): void => {
    const key = veidKey(veid);
    if (!pageScrollXPxs.get(key)) {
      pageScrollXPxs.set(key, createNumberSignal(prop));
      return;
    }
    pageScrollXPxs.get(key)!.set(prop);
  };

  const getPageScrollYProp = (veid: Veid): number => {
    const key = veidKey(veid);
    if (!pageScrollYPxs.get(key)) {
      pageScrollYPxs.set(key, createNumberSignal(0.0));
    }
    return pageScrollYPxs.get(key)!.get();
  };

  const setPageScrollYProp = (veid: Veid, prop: number): void => {
    const key = veidKey(veid);
    if (!pageScrollYPxs.get(key)) {
      pageScrollYPxs.set(key, createNumberSignal(prop));
      return;
    }
    pageScrollYPxs.get(key)!.set(prop);
  };

  const getListPageBandScrollYProp = (veid: Veid, band: "top" | "bottom"): number => {
    const key = veidKey(veid) + "/" + band;
    if (!listPageBandScrollYProps.get(key)) {
      listPageBandScrollYProps.set(key, createNumberSignal(0.0));
    }
    return listPageBandScrollYProps.get(key)!.get();
  };

  const setListPageBandScrollYProp = (veid: Veid, band: "top" | "bottom", prop: number): void => {
    const key = veidKey(veid) + "/" + band;
    if (!listPageBandScrollYProps.get(key)) {
      listPageBandScrollYProps.set(key, createNumberSignal(prop));
      return;
    }
    listPageBandScrollYProps.get(key)!.set(prop);
  };

  const getCompositeIsCollapsed = (veid: Veid): boolean => {
    const key = veidKey(veid);
    if (!compositeCollapsedStates.get(key)) {
      compositeCollapsedStates.set(key, createBooleanSignal(false));
    }
    return compositeCollapsedStates.get(key)!.get();
  };

  const setCompositeIsCollapsed = (veid: Veid, collapsed: boolean): void => {
    const key = veidKey(veid);
    if (!compositeCollapsedStates.get(key)) {
      compositeCollapsedStates.set(key, createBooleanSignal(collapsed));
      return;
    }
    compositeCollapsedStates.get(key)!.set(collapsed);
  };

  const getSearchQuery = (itemId: string): string => {
    return getQueryRuntime(itemId).text;
  };

  const setSearchQuery = (itemId: string, query: string): void => {
    updateQueryRuntime(itemId, runtime => ({ ...runtime, text: query }));
  };

  const getQueryMode = (itemId: string): QueryMode => {
    return getQueryRuntime(itemId).mode;
  };

  const setQueryMode = (itemId: string, mode: QueryMode): void => {
    updateQueryRuntime(itemId, runtime => ({ ...runtime, mode }));
  };

  const getSearchResults = (itemId: string): Array<SearchResult> | null => {
    if (!searchResults.get(itemId)) {
      searchResults.set(itemId, createInfuSignal<Array<SearchResult> | null>(null));
    }
    return searchResults.get(itemId)!.get();
  };

  const setSearchResults = (itemId: string, results: Array<SearchResult> | null): void => {
    if (!searchResults.get(itemId)) {
      searchResults.set(itemId, createInfuSignal<Array<SearchResult> | null>(results));
      return;
    }
    searchResults.get(itemId)!.set(results);
  };

  const getSearchHasMoreResults = (itemId: string): boolean => {
    if (!searchHasMoreResults.get(itemId)) {
      searchHasMoreResults.set(itemId, createInfuSignal<boolean>(false));
    }
    return searchHasMoreResults.get(itemId)!.get();
  };

  const setSearchHasMoreResults = (itemId: string, hasMore: boolean): void => {
    if (!searchHasMoreResults.get(itemId)) {
      searchHasMoreResults.set(itemId, createInfuSignal<boolean>(hasMore));
      return;
    }
    searchHasMoreResults.get(itemId)!.set(hasMore);
  };

  const getSearchLoadedPageCount = (itemId: string): number => {
    if (!searchLoadedPageCounts.get(itemId)) {
      searchLoadedPageCounts.set(itemId, createNumberSignal(0));
    }
    return searchLoadedPageCounts.get(itemId)!.get();
  };

  const setSearchLoadedPageCount = (itemId: string, pageCount: number): void => {
    if (!searchLoadedPageCounts.get(itemId)) {
      searchLoadedPageCounts.set(itemId, createNumberSignal(pageCount));
      return;
    }
    searchLoadedPageCounts.get(itemId)!.set(pageCount);
  };

  const getSearchFocusedResultIndex = (itemId: string): number => {
    if (!searchFocusedResultIndexes.get(itemId)) {
      searchFocusedResultIndexes.set(itemId, createNumberSignal(-1));
    }
    return searchFocusedResultIndexes.get(itemId)!.get();
  };

  const setSearchFocusedResultIndex = (itemId: string, index: number): void => {
    if (!searchFocusedResultIndexes.get(itemId)) {
      searchFocusedResultIndexes.set(itemId, createNumberSignal(index));
      return;
    }
    searchFocusedResultIndexes.get(itemId)!.set(index);
  };

  const getSearchArrangeAlgorithm = (itemId: string): ArrangeAlgorithm | null => {
    return searchArrangeAlgorithms.get(itemId)?.get() ?? null;
  };

  const setSearchArrangeAlgorithm = (itemId: string, arrangeAlgorithm: ArrangeAlgorithm): void => {
    if (!searchArrangeAlgorithms.get(itemId)) {
      searchArrangeAlgorithms.set(itemId, createInfuSignal<ArrangeAlgorithm>(arrangeAlgorithm));
      return;
    }
    searchArrangeAlgorithms.get(itemId)!.set(arrangeAlgorithm);
  };

  const getSelectedListPageItem = (listPageVeid: Veid): Veid => {
    const key = veidKey(listPageVeid);
    if (!selectedItems.get(key)) {
      selectedItems.set(key, createInfuSignal<Veid>(EMPTY_VEID));
    }
    return selectedItems.get(key)!.get();
  };

  const setSelectedListPageItem = (listPageVeid: Veid, selectedVeid: Veid): void => {
    const key = veidKey(listPageVeid);
    if (!selectedItems.get(key)) {
      selectedItems.set(key, createInfuSignal<Veid>(selectedVeid));
      return;
    }
    selectedItems.get(key)!.set(selectedVeid);
  };

  const getFocusedListPageItem = (listPageVeid: Veid): Veid => {
    const key = veidKey(listPageVeid);
    if (!focusedItems.get(key)) {
      focusedItems.set(key, createInfuSignal<Veid>(EMPTY_VEID));
    }
    return focusedItems.get(key)!.get();
  };

  const setFocusedListPageItem = (listPageVeid: Veid, focusedVeid: Veid): void => {
    const key = veidKey(listPageVeid);
    if (!focusedItems.get(key)) {
      focusedItems.set(key, createInfuSignal<Veid>(focusedVeid));
      return;
    }
    focusedItems.get(key)!.set(focusedVeid);
  };

  const clearFocusedListPageItem = (listPageVeid: Veid): void => {
    const key = veidKey(listPageVeid);
    if (focusedItems.get(key)) {
      focusedItems.get(key)!.set(EMPTY_VEID);
    }
  };

  function clear() {
    tableScrollPositions.clear();
    noteScrollPositions.clear();
    pageScrollXPxs.clear();
    pageScrollYPxs.clear();
    listPageBandScrollYProps.clear();
    compositeCollapsedStates.clear();
    selectedItems.clear();
    focusedItems.clear();
    queryRuntimes.clear();
    searchResults.clear();
    searchHasMoreResults.clear();
    searchLoadedPageCounts.clear();
    searchFocusedResultIndexes.clear();
    searchArrangeAlgorithms.clear();
  }

  return ({
    getSelectedListPageItem, setSelectedListPageItem,
    getFocusedListPageItem, setFocusedListPageItem, clearFocusedListPageItem,
    getTableScrollYPos, setTableScrollYPos,
    getNoteScrollYPos, setNoteScrollYPos,
    getPageScrollXProp, setPageScrollXProp,
    getPageScrollYProp, setPageScrollYProp,
    getListPageBandScrollYProp, setListPageBandScrollYProp,
    getCompositeIsCollapsed, setCompositeIsCollapsed,
    getSearchQuery, setSearchQuery,
    getQueryMode, setQueryMode,
    getQueryRuntime, updateQueryRuntime,
    getSearchResults, setSearchResults,
    getSearchHasMoreResults, setSearchHasMoreResults,
    getSearchLoadedPageCount, setSearchLoadedPageCount,
    getSearchFocusedResultIndex, setSearchFocusedResultIndex,
    getSearchArrangeAlgorithm, setSearchArrangeAlgorithm,
    clear
  });
}

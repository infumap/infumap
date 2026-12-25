/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { batch, createSignal } from "solid-js";
import type { ScopeRef } from "../items/query-configuration";
import type { SearchResponse, SearchStatus } from "../server";
import type { Uid } from "../util/uid";

/** The text and scope that produced these pages can differ from the current input and scope picker. */
export interface SearchRequest {
  text: string,
  scope: ScopeRef,
  page: number,
}

type SearchSession = SearchRequest & SearchResponse;

// A negative index clears the row highlight while the More button has keyboard focus.
export const SEARCH_MORE_BUTTON_FOCUS_INDEX = -2;

/** Search has one client-only workspace, retained across navigation and cleared on logout. */
export function makeSearchStore() {
  const [text, setText] = createSignal("");
  const [session, setSession] = createSignal<SearchSession | null>(null);
  const [focusedIndex, setFocusedIndex] = createSignal(-1);
  const [showScores, setShowScores] = createSignal(false);
  const [pending, setPending] = createSignal<SearchRequest | null>(null);
  // Only the empty Search view subscribes. Unmounting or switching accounts invalidates
  // the callback captured by an in-flight sync, even if Search has already reopened.
  let statusSubscriber: ((status: SearchStatus) => void) | null = null;
  const subscribeStatus = (receive: (status: SearchStatus) => void) => {
    const subscriber = (status: SearchStatus) => {
      if (statusSubscriber === subscriber) { receive(status); }
    };
    statusSubscriber = subscriber;
    return () => {
      if (statusSubscriber === subscriber) { statusSubscriber = null; }
    };
  };

  let moreReturnIndex = -1;
  const focusMore = (fromIndex: number) => {
    moreReturnIndex = fromIndex;
    setFocusedIndex(SEARCH_MORE_BUTTON_FOCUS_INDEX);
  };

  const begin = (text: string, scope: ScopeRef) => setPending({ text, scope, page: 1 });
  const beginMore = () => {
    const current = session();
    if (!current?.hasMore || pending()) { return null; }
    return setPending({ text: current.text, scope: current.scope, page: current.page + 1 });
  };

  // Identity distinguishes consecutive submissions of identical text. Leaving the view or logging out
  // invalidates pending work, including errors, before it can affect a later search.
  const finish = (request: SearchRequest, response: SearchResponse | null): boolean => {
    if (pending() !== request) { return false; }
    // The temporary links, catalog details and keyboard focus all use the same visible result index.
    if (response) { response = { ...response, results: response.results.filter(result => result.path.at(-1)?.id) }; }
    batch(() => {
      setPending(null);
      if (request.page == 1) {
        setFocusedIndex(-1);
        setSession(response ? { ...request, ...response } : null);
      } else if (response) {
        // A failed More leaves the last successful page and its focus intact for retry.
        const results = [...session()!.results, ...response.results];
        setSession({ ...request, results, hasMore: response.hasMore });
      }
    });
    return true;
  };

  // Arrange reuses the temporary page and its links. Only the session drives the view.
  const layout = { pageId: null as Uid | null, linkIds: [] as Uid[] };
  const clear = () => batch(() => {
    setShowScores(false);
    setPending(null);
    moreReturnIndex = -1;
    setText("");
    setSession(null);
    setFocusedIndex(-1);
    layout.pageId = null;
    layout.linkIds = [];
  });

  return {
    text, setText, session, pending, begin, beginMore, finish, cancelPending: () => setPending(null),
    focusedIndex, setFocusedIndex, focusMore, moreReturnIndex: () => moreReturnIndex, showScores, setShowScores,
    subscribeStatus, statusSubscriber: () => statusSubscriber,
    layout, clear,
  };
}

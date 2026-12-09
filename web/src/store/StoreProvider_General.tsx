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

import { Accessor, createSignal } from "solid-js";
import { ChatBackends, post, server } from "../server";
import { EVERYTHING_SCOPE, cloneQueryConfiguration, parseScopeRef, scopeRefsEqual, type InitialQuerySetup, type ScopeRef } from "../items/query-configuration";
import { makeQueryProfilesStore, type QueryProfilesStore } from "./StoreProvider_QueryProfiles";
import type { Uid } from "../util/uid";


const LOCALSTORAGE_KEY_NAME = "infudata";

const RECENT_NETWORK_REQUEST_TTL_MS = 9000;
const NETWORK_BUSY_DELAY_MS = 300;

interface InstallationState {
  hasRootUser: boolean,
  enableSignup: boolean,
  /** Root is the only user and nobody can sign up, so login asks only for the password. */
  passwordOnlyLogin: boolean,
}

interface LocalStorageData {
  prefer2fa?: boolean,
  searchResultsArrangeAlgorithm?: string,
  /** By account id. An account without an entry searches everything. */
  searchScopes?: { [accountId: string]: ScopeRef },
  /** Scope page ids remembered before collections, by account id. Read as an unavailable scope until replaced. */
  searchScopeIds?: { [accountId: string]: Uid },
}

export type QueryInputMode = "search" | "chat";

export type NetworkRequestKind = "write" | "read" | "sync" | "chat";

export type SyncPausedReason = "text-edit";

export interface NetworkRequestInfo {
  requestId: number,
  command: string,
  kind: NetworkRequestKind,
  description: string,
  itemId?: string,
  host?: string | null,
  /** Unset while the request is queued. */
  startedMs?: number,
  endedMs?: number,
  /** Set on finished requests that did not fail. */
  outcome?: "done" | "cancelled",
}

export type NetworkFailureReason = "unreachable" | "auth" | "not-found" | "server" | "client" | "unknown";

/**
 * A failed request, merged with earlier failures of the same request (see networkProblemKey). A read, sync or chat
 * problem clears when the same request later succeeds. A write problem means a change was reverted to the server's
 * version, which a later success does not undo, so it stays until dismissed.
 */
export interface NetworkProblem {
  key: string,
  kind: NetworkRequestKind,
  description: string,
  itemId?: string,
  host?: string | null,
  reason: NetworkFailureReason,
  message: string,
  firstMs: number,
  lastMs: number,
  count: number,
}

export type NetworkProblemReport = Omit<NetworkProblem, "firstMs" | "lastMs" | "count">;

export interface SessionEnded {
  /**
   * Set when a different user has since logged in, e.g. in another tab: tabs share the session cookie, so this
   * tab's requests now go as that user, and logging in again as this tab's user would end their session.
   */
  otherUsername: string | null,
}

export function networkProblemKey(request: NetworkRequestInfo): string {
  return `${request.host ?? ""}|${request.command}|${request.itemId ?? ""}`;
}

export interface GeneralStoreContextModel {
  installationState: Accessor<InstallationState | null>,
  retrieveInstallationState: () => Promise<void>,
  clearInstallationState: () => void,

  chatBackends: Accessor<ChatBackends | null>,
  chatBackendsError: Accessor<string | null>,
  chatBackendsRefreshing: Accessor<boolean>,
  retrieveChatBackends: () => Promise<void>,
  refreshChatBackends: () => Promise<void>,

  /** Null until the profiles, and when there is no default profile also the chat catalog, have loaded. */
  initialQuerySetup: Accessor<InitialQuerySetup | null>,
  queryProfiles: QueryProfilesStore,

  prefer2fa: () => boolean,
  setPrefer2fa: (prefer2fa: boolean) => void,

  searchResultsArrangeAlgorithm: () => string,
  setSearchResultsArrangeAlgorithm: (arrangeAlgorithm: string) => void,

  /**
   * The scope search uses, remembered per account in this browser. Kept apart from the query configuration, which
   * comes from the chat profile, so that a new query and a reload search where the last search did.
   */
  searchScope: () => ScopeRef,
  setSearchScope: (scope: ScopeRef) => void,

  queryInputMode: () => QueryInputMode,
  setQueryInputMode: (mode: QueryInputMode) => void,

  /** Called by the request queues whenever a listed (non-sync) request starts or the last one finishes. */
  setNetworkActive: (active: boolean) => void,
  /** True once a listed request has been running for NETWORK_BUSY_DELAY_MS, so short ones don't flicker. */
  networkBusy: Accessor<boolean>,
  inProgressNetworkRequests: Accessor<NetworkRequestInfo[]>,
  setInProgressNetworkRequests: (requests: NetworkRequestInfo[]) => void,
  recentNetworkRequests: Accessor<NetworkRequestInfo[]>,
  addRecentNetworkRequest: (request: NetworkRequestInfo) => void,
  queuedNetworkRequests: Accessor<NetworkRequestInfo[]>,
  setQueuedNetworkRequests: (requests: NetworkRequestInfo[]) => void,
  networkProblems: Accessor<NetworkProblem[]>,
  recordNetworkProblem: (problem: NetworkProblemReport) => void,
  /** Clears the read, sync and chat problems with this key, after the request succeeded. */
  resolveNetworkProblems: (key: string) => void,
  dismissNetworkProblem: (key: string) => void,
  dismissAllNetworkProblems: () => void,
  /** False after a request to the local server could not reach it, until one does. */
  serverReachable: Accessor<boolean>,
  setServerReachable: (reachable: boolean) => void,
  /** The session ended, but unsaved text kept the user from being logged out. */
  sessionEnded: Accessor<SessionEnded | null>,
  setSessionEnded: (ended: SessionEnded | null) => void,
  clearNetworkHistory: () => void,

  /** Background container sync is not listed as requests; these summarize it instead. */
  lastSyncOkMs: Accessor<number | null>,
  consecutiveSyncFailures: Accessor<number>,
  recordSyncResult: (ok: boolean) => void,
  syncPausedReason: Accessor<SyncPausedReason | null>,
  setSyncPausedReason: (reason: SyncPausedReason | null) => void,
}


export function makeGeneralStore(accountId: () => Uid | null): GeneralStoreContextModel {
  const [localStorageDataString, setLocalStorageDataString] = createSignal<string | null>(window.localStorage.getItem(LOCALSTORAGE_KEY_NAME), { equals: false });

  const [installationState, setInstallationState] = createSignal<InstallationState | null>(null, { equals: false });

  const [chatBackends, setChatBackends] = createSignal<ChatBackends | null>(null, { equals: false });
  const [chatBackendsError, setChatBackendsError] = createSignal<string | null>(null);
  const [chatBackendsRefreshing, setChatBackendsRefreshing] = createSignal<boolean>(false);
  let inProgressChatBackendsRequest: Promise<void> | null = null;

  const [networkBusy, setNetworkBusy] = createSignal<boolean>(false);
  // Kept apart from the signal, so that a call from a computation doesn't subscribe it to networkBusy.
  let networkBusyValue = false;
  let networkBusyTimeoutId: number | null = null;
  const setNetworkActive = (active: boolean) => {
    if (active) {
      if (networkBusyTimeoutId == null && !networkBusyValue) {
        networkBusyTimeoutId = window.setTimeout(() => {
          networkBusyTimeoutId = null;
          networkBusyValue = true;
          setNetworkBusy(true);
        }, NETWORK_BUSY_DELAY_MS);
      }
      return;
    }
    if (networkBusyTimeoutId != null) {
      window.clearTimeout(networkBusyTimeoutId);
      networkBusyTimeoutId = null;
    }
    networkBusyValue = false;
    setNetworkBusy(false);
  };
  const queryProfiles = makeQueryProfilesStore(accountId);
  // Profiles are optional. New queries start with the first one; without any, they start from the configuration the
  // server derives from its current catalog, so a server configured after an account was created is picked up.
  const initialQuerySetup = (): InitialQuerySetup | null => {
    if (queryProfiles.collection() == null) { return null; }
    const profile = queryProfiles.defaultProfile();
    if (profile != null) { return { configuration: profile.configuration, profile }; }
    const catalog = chatBackends();
    return catalog == null ? null : { configuration: cloneQueryConfiguration(catalog.defaultConfiguration), profile: null };
  };

  const [inProgressNetworkRequests, setInProgressNetworkRequests] = createSignal<NetworkRequestInfo[]>([], { equals: false });
  const [recentNetworkRequests, setRecentNetworkRequests] = createSignal<NetworkRequestInfo[]>([], { equals: false });
  const [queuedNetworkRequests, setQueuedNetworkRequests] = createSignal<NetworkRequestInfo[]>([], { equals: false });
  const [networkProblems, setNetworkProblems] = createSignal<NetworkProblem[]>([]);
  const [serverReachable, setServerReachable] = createSignal<boolean>(true);
  const [sessionEnded, setSessionEnded] = createSignal<SessionEnded | null>(null, {
    equals: (a, b) => a?.otherUsername === b?.otherUsername && (a == null) == (b == null),
  });
  const [lastSyncOkMs, setLastSyncOkMs] = createSignal<number | null>(null);
  const [consecutiveSyncFailures, setConsecutiveSyncFailures] = createSignal<number>(0);
  const [syncPausedReason, setSyncPausedReason] = createSignal<SyncPausedReason | null>(null);
  const [queryInputMode, setQueryInputModeSignal] = createSignal<QueryInputMode>("search");
  const recentNetworkRequestTimeouts = new Map<number, number>();

  const normalizeSearchResultsArrangeAlgorithm = (arrangeAlgorithm: string | null | undefined): string =>
    arrangeAlgorithm == "grid" ? "grid" : "catalog";
  const normalizeQueryInputMode = (mode: string | null | undefined): QueryInputMode =>
    mode == "chat" ? "chat" : "search";

  const readLocalStorageData = (): LocalStorageData => {
    const lcDs = localStorageDataString();
    if (lcDs == null) { return {}; }
    const parsed = JSON.parse(lcDs);
    return parsed != null && typeof parsed == "object" ? parsed : {};
  };

  const writeLocalStorageData = (data: LocalStorageData): void => {
    const lcDs = JSON.stringify(data);
    window.localStorage.setItem(LOCALSTORAGE_KEY_NAME, lcDs);
    setLocalStorageDataString(lcDs);
  };

  const addRecentNetworkRequest = (request: NetworkRequestInfo): void => {
    setRecentNetworkRequests((current) => [request, ...current]);
    const timeoutId = window.setTimeout(() => {
      recentNetworkRequestTimeouts.delete(request.requestId);
      setRecentNetworkRequests((current) => current.filter((existing) => existing.requestId !== request.requestId));
    }, RECENT_NETWORK_REQUEST_TTL_MS);
    recentNetworkRequestTimeouts.set(request.requestId, timeoutId);
  };

  const recordNetworkProblem = (problem: NetworkProblemReport) => {
    const nowMs = Date.now();
    setNetworkProblems((current) => {
      const existing = current.find(p => p.key == problem.key);
      if (existing == null) {
        return [...current, { ...problem, firstMs: nowMs, lastMs: nowMs, count: 1 }];
      }
      return current.map(p => p === existing
        ? { ...problem, firstMs: existing.firstMs, lastMs: nowMs, count: existing.count + 1 }
        : p);
    });
  };

  const resolveNetworkProblems = (key: string) => {
    // Called on every successful request, so leave the signal alone when there is nothing to clear.
    if (!networkProblems().some(p => p.key == key && p.kind != "write")) { return; }
    setNetworkProblems((current) => current.filter(p => p.key != key || p.kind == "write"));
  };

  const dismissNetworkProblem = (key: string) => {
    setNetworkProblems((current) => current.filter(p => p.key != key));
  };

  const dismissAllNetworkProblems = () => {
    setNetworkProblems([]);
  };

  const recordSyncResult = (ok: boolean) => {
    if (ok) {
      setLastSyncOkMs(Date.now());
      setConsecutiveSyncFailures(0);
      setSyncPausedReason(null);
    } else {
      setConsecutiveSyncFailures(consecutiveSyncFailures() + 1);
    }
  };

  const clearNetworkHistory = () => {
    recentNetworkRequestTimeouts.forEach((timeoutId) => window.clearTimeout(timeoutId));
    recentNetworkRequestTimeouts.clear();
    setInProgressNetworkRequests([]);
    setRecentNetworkRequests([]);
    setQueuedNetworkRequests([]);
    setNetworkProblems([]);
    setServerReachable(true);
    setSessionEnded(null);
    setLastSyncOkMs(null);
    setConsecutiveSyncFailures(0);
    setSyncPausedReason(null);
    setNetworkActive(false);
  };

  const retrieveInstallationState = async () => {
    try {
      setInstallationState(await post(null, "/admin/installation-state", {}));
    } catch (e) {
      console.error("An error occurred retrieving installation state. " + e);
      setInstallationState(null);
    }
  }
  const clearInstallationState = () => { setInstallationState(null); }

  /** One fetch at a time; concurrent callers share it. A failure leaves the last good list in place. */
  const fetchChatBackends = async (): Promise<void> => {
    if (inProgressChatBackendsRequest != null) { return inProgressChatBackendsRequest; }
    setChatBackendsRefreshing(true);
    inProgressChatBackendsRequest = (async () => {
      try {
        const backends = await server.chatBackends();
        setChatBackends(backends);
        setChatBackendsError(null);
      } catch (e) {
        console.error("An error occurred retrieving chat backends. " + e);
        setChatBackendsError("Could not load the list of chat models.");
      } finally {
        inProgressChatBackendsRequest = null;
        setChatBackendsRefreshing(false);
      }
    })();
    return inProgressChatBackendsRequest;
  }

  /**
   * The chat backends and models this server offers, fetched once and then kept, because the server
   * caches the underlying model list anyway.
   */
  const retrieveChatBackends = async () => {
    if (chatBackends() != null) { return; }
    return fetchChatBackends();
  }

  /**
   * Fetches again even when a list is already held, which re-probes the tool servers: the server
   * side caches an unreachable one for only a few seconds, so one that has since come up shows up.
   */
  const refreshChatBackends = async () => fetchChatBackends();

  const prefer2fa = () => {
    return readLocalStorageData().prefer2fa ?? false;
  }
  const setPrefer2fa = (prefer2fa: boolean) => {
    writeLocalStorageData({ ...readLocalStorageData(), prefer2fa });
  }
  const searchResultsArrangeAlgorithm = () => {
    return normalizeSearchResultsArrangeAlgorithm(readLocalStorageData().searchResultsArrangeAlgorithm);
  };
  const setSearchResultsArrangeAlgorithm = (arrangeAlgorithm: string) => {
    const normalizedArrangeAlgorithm = normalizeSearchResultsArrangeAlgorithm(arrangeAlgorithm);
    if (searchResultsArrangeAlgorithm() == normalizedArrangeAlgorithm) {
      return;
    }
    writeLocalStorageData({
      ...readLocalStorageData(),
      searchResultsArrangeAlgorithm: normalizedArrangeAlgorithm,
    });
  };
  const searchScope = (): ScopeRef => {
    const id = accountId();
    if (id == null) { return EVERYTHING_SCOPE; }
    const data = readLocalStorageData();
    const saved = data.searchScopes?.[id];
    if (saved != null) { return parseScopeRef(saved); }
    // Not reinterpreted as a collection with the same id: that page may have had an Exclude container.
    return typeof data.searchScopeIds?.[id] == "string" ? { kind: "unavailable" } : EVERYTHING_SCOPE;
  };
  const setSearchScope = (scope: ScopeRef) => {
    const id = accountId();
    if (id == null || scopeRefsEqual(searchScope(), scope)) { return; }
    const data = readLocalStorageData();
    const searchScopes = { ...data.searchScopes };
    const searchScopeIds = { ...data.searchScopeIds };
    delete searchScopeIds[id];
    if (scope.kind == "everything") { delete searchScopes[id]; }
    else { searchScopes[id] = scope; }
    writeLocalStorageData({ ...data, searchScopes, searchScopeIds });
  };
  const setQueryInputMode = (mode: QueryInputMode) => {
    setQueryInputModeSignal(normalizeQueryInputMode(mode));
  };

  return {
    installationState, retrieveInstallationState, clearInstallationState,
    chatBackends, chatBackendsError, chatBackendsRefreshing, retrieveChatBackends, refreshChatBackends,
    initialQuerySetup, queryProfiles,
    prefer2fa, setPrefer2fa,
    searchResultsArrangeAlgorithm, setSearchResultsArrangeAlgorithm,
    searchScope, setSearchScope,
    queryInputMode, setQueryInputMode,
    setNetworkActive, networkBusy,
    inProgressNetworkRequests, setInProgressNetworkRequests,
    recentNetworkRequests, addRecentNetworkRequest,
    queuedNetworkRequests, setQueuedNetworkRequests,
    networkProblems, recordNetworkProblem, resolveNetworkProblems, dismissNetworkProblem, dismissAllNetworkProblems,
    serverReachable, setServerReachable, sessionEnded, setSessionEnded,
    clearNetworkHistory,
    lastSyncOkMs, consecutiveSyncFailures, recordSyncResult, syncPausedReason, setSyncPausedReason,
  };
}

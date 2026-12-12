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

import {
  GET_ITEMS_MODE__CHILDREN_AND_THEIR_ATTACHMENTS_ONLY,
  GET_ITEMS_MODE__ITEM_AND_ATTACHMENTS_ONLY,
  hasPendingLocalMutations,
  networkFailureReason,
  recordLoadedContainerVersion,
  remote,
  server,
} from "../server";
import { SOLO_ITEM_HOLDER_PAGE_UID, Uid } from "../util/uid";
import { StoreContextModel } from "../store/StoreProvider";
import { asContainerItem, isContainer } from "../items/base/container-item";
import { isAttachmentsItem } from "../items/base/attachments-item";
import { asLinkItem, isLink, LinkFns } from "../items/link-item";
import { ItemFns } from "../items/base/item-polymorphism";
import { itemState } from "../store/ItemState";
import { requestArrange } from "./arrange";
import { PageFns } from "../items/page-item";
import { Veid, VeFns } from "./visual-element";
import { TabularFns } from "../items/base/tabular-item";
import { VesCache } from "./ves-cache";
import { VisualElementSignal } from "../util/signals";
import { RemoteSessions } from "../store/RemoteSessions";
import { createSignal } from "solid-js";
import { NetworkFailureReason } from "../store/StoreProvider_General";


export function clearLoadState() {
  for (let key in childrenLoadInitiatedOrComplete) {
    if (childrenLoadInitiatedOrComplete.hasOwnProperty(key)) {
      delete childrenLoadInitiatedOrComplete[key];
    }
  }
  for (let key in childLoadInFlight) {
    if (childLoadInFlight.hasOwnProperty(key)) {
      delete childLoadInFlight[key];
    }
  }
  for (let key in childLoadFailures) {
    if (childLoadFailures.hasOwnProperty(key)) {
      delete childLoadFailures[key];
    }
  }
  for (let key in childLoadRetryTimeout) {
    if (childLoadRetryTimeout.hasOwnProperty(key)) {
      window.clearTimeout(childLoadRetryTimeout[key]);
      delete childLoadRetryTimeout[key];
    }
  }
  for (let key in childLoadDeferredRetryTimeout) {
    if (childLoadDeferredRetryTimeout.hasOwnProperty(key)) {
      window.clearTimeout(childLoadDeferredRetryTimeout[key]);
      delete childLoadDeferredRetryTimeout[key];
    }
  }
  for (let key in itemLoadInitiatedOrComplete) {
    if (itemLoadInitiatedOrComplete.hasOwnProperty(key)) {
      delete itemLoadInitiatedOrComplete[key];
    }
  }
  for (let key in itemLoadInFlight) {
    if (itemLoadInFlight.hasOwnProperty(key)) {
      delete itemLoadInFlight[key];
    }
  }
  itemLoadFromRemoteStatus = {};
  for (let key in itemLoadLastSessionId) {
    if (itemLoadLastSessionId.hasOwnProperty(key)) {
      delete itemLoadLastSessionId[key];
    }
  }
}

export function markChildrenLoadAsInitiatedOrComplete(containerId: Uid) {
  childrenLoadInitiatedOrComplete[containerId] = true;
}


const childrenLoadInitiatedOrComplete: { [id: Uid]: boolean } = {};
const childLoadInFlight: { [id: Uid]: Promise<void> } = {};

export interface ChildLoadFailure {
  reason: NetworkFailureReason,
  /** 0 for the first failure, counting failed retries after that. */
  attempt: number,
  /** When the load may be retried. Null if it is not retried, because trying again can't help. */
  retryAtMs: number | null,
}

/** Kept until the load succeeds, so the failure is still shown while it is retried. */
const childLoadFailures: { [id: Uid]: ChildLoadFailure } = {};
const childLoadRetryTimeout: { [id: Uid]: number } = {};
const CHILD_LOAD_RETRY_FIRST_DELAY_MS = 2000;
const CHILD_LOAD_RETRY_MAX_DELAY_MS = 30000;
const CHILD_LOAD_RETRYABLE_FAIL_REASONS = new Set<NetworkFailureReason>(["unreachable", "server", "unknown"]);
/** Bumped when a children load settles, so that childrenAreKnown and childLoadFailure are reactive. */
const [childLoadSettledCount, setChildLoadSettledCount] = createSignal(0);
const childLoadDeferredRetryTimeout: { [id: Uid]: number } = {};
const CHILD_LOAD_DEFERRED_RETRY_MS = 250;

/**
 * A container's loaded children replace what is held locally. While an item is moved, it is placed in whatever
 * container it is over and nothing is sent until the drop, so the loaded children would leave it out, and lose it.
 * After the drop, the move is a pending mutation until it is saved.
 */
function shouldDeferAuthoritativeChildLoad(store: StoreContextModel): boolean {
  return store.overlay.textEditInfo() != null || hasPendingLocalMutations() || store.anItemIsMoving.get();
}

function scheduleDeferredChildLoadRetry(store: StoreContextModel, containerVeid: Veid): void {
  if (childLoadDeferredRetryTimeout[containerVeid.itemId] != null) {
    return;
  }

  childLoadDeferredRetryTimeout[containerVeid.itemId] = window.setTimeout(() => {
    delete childLoadDeferredRetryTimeout[containerVeid.itemId];
    if (childrenLoadInitiatedOrComplete[containerVeid.itemId]) {
      return;
    }
    if (shouldDeferAuthoritativeChildLoad(store)) {
      scheduleDeferredChildLoadRetry(store, containerVeid);
      return;
    }
    void initiateLoadChildItemsMaybe(store, containerVeid);
  }, CHILD_LOAD_DEFERRED_RETRY_MS);
}

/**
 * Whether the children of a container are known: loaded, or created locally. Not while they are being fetched, or
 * if fetching them failed, when the container may have children that are not held. Reactive.
 */
export function childrenAreKnown(containerId: Uid): boolean {
  childLoadSettledCount();
  const container = itemState.get(containerId);
  if (container != null && isContainer(container) && asContainerItem(container).childrenLoaded) { return true; }
  return !!childrenLoadInitiatedOrComplete[containerId] &&
    childLoadInFlight[containerId] == null &&
    childLoadDeferredRetryTimeout[containerId] == null &&
    childLoadFailures[containerId] == null;
}

/** Why loading the children of a container failed, or null if it did not. Reactive. */
export function childLoadFailure(containerId: Uid): ChildLoadFailure | null {
  childLoadSettledCount();
  return childLoadFailures[containerId] ?? null;
}

/** The children of a container were loaded other than by initiateLoadChildItemsMaybe: by container sync. */
export function childrenLoadedBySync(containerId: Uid): void {
  if (childLoadFailures[containerId] == null) { return; }
  delete childLoadFailures[containerId];
  window.clearTimeout(childLoadRetryTimeout[containerId]);
  delete childLoadRetryTimeout[containerId];
  childrenLoadInitiatedOrComplete[containerId] = true;
  setChildLoadSettledCount(c => c + 1);
}

/** A removed container must neither retry its old load nor count as loaded if it reappears. */
export function forgetContainerLoad(id: Uid): void {
  delete childrenLoadInitiatedOrComplete[id];
  delete childLoadFailures[id];
  window.clearTimeout(childLoadRetryTimeout[id]);
  delete childLoadRetryTimeout[id];
  window.clearTimeout(childLoadDeferredRetryTimeout[id]);
  delete childLoadDeferredRetryTimeout[id];
  delete itemLoadInitiatedOrComplete[id];
  delete childLoadInFlight[id];
  delete itemLoadInFlight[id];
}

/**
 * A failed load is retried by the arrange after the delay, so only containers that are still visible are retried.
 * Until then, initiateLoadChildItemsMaybe does nothing for it.
 */
function recordChildLoadFailure(store: StoreContextModel, containerId: Uid, reason: NetworkFailureReason): void {
  childrenLoadInitiatedOrComplete[containerId] = false;
  const attempt = (childLoadFailures[containerId]?.attempt ?? -1) + 1;
  if (!CHILD_LOAD_RETRYABLE_FAIL_REASONS.has(reason)) {
    childLoadFailures[containerId] = { reason, attempt, retryAtMs: null };
    return;
  }
  const delayMs = Math.min(CHILD_LOAD_RETRY_FIRST_DELAY_MS * 2 ** attempt, CHILD_LOAD_RETRY_MAX_DELAY_MS);
  childLoadFailures[containerId] = { reason, attempt, retryAtMs: Date.now() + delayMs };
  window.clearTimeout(childLoadRetryTimeout[containerId]);
  childLoadRetryTimeout[containerId] = window.setTimeout(() => {
    delete childLoadRetryTimeout[containerId];
    requestArrange(store, "retry-load-child-items");
  }, delayMs);
}

export const initiateLoadChildItemsMaybe = (store: StoreContextModel, containerVeid: Veid): Promise<void> => {

  if (containerVeid.itemId == SOLO_ITEM_HOLDER_PAGE_UID) { return Promise.resolve(); }

  if (childrenLoadInitiatedOrComplete[containerVeid.itemId]) {
    PageFns.setDefaultListPageSelectedItemMaybe(store, containerVeid);
    return childLoadInFlight[containerVeid.itemId] ?? Promise.resolve();
  }

  const container = itemState.get(containerVeid.itemId)!;
  if (isContainer(container) && container.clientOnly === true) {
    childrenLoadInitiatedOrComplete[containerVeid.itemId] = true;
    asContainerItem(container).childrenLoaded = true;
    PageFns.setDefaultListPageSelectedItemMaybe(store, containerVeid);
    return Promise.resolve();
  }

  const failure = childLoadFailures[containerVeid.itemId];
  if (failure != null && (failure.retryAtMs == null || Date.now() < failure.retryAtMs)) {
    return Promise.resolve();
  }

  // Not fetched while an item is moved, as it would be on every arrange of the drag, only to be deferred.
  if (store.anItemIsMoving.get()) {
    scheduleDeferredChildLoadRetry(store, containerVeid);
    return Promise.resolve();
  }

  childrenLoadInitiatedOrComplete[containerVeid.itemId] = true;
  const origin = container.origin;

  const fetchPromise = origin == null
    ? server.fetchItems(`${containerVeid.itemId}`, GET_ITEMS_MODE__CHILDREN_AND_THEIR_ATTACHMENTS_ONLY)
    : remote.fetchItems(origin, `${containerVeid.itemId}`, GET_ITEMS_MODE__CHILDREN_AND_THEIR_ATTACHMENTS_ONLY);

  const loadPromise: Promise<void> = fetchPromise
    .then(result => {
      if (childLoadInFlight[containerVeid.itemId] !== loadPromise) { return; }

      if (result != null) {
        if (shouldDeferAuthoritativeChildLoad(store)) {
          childrenLoadInitiatedOrComplete[containerVeid.itemId] = false;
          scheduleDeferredChildLoadRetry(store, containerVeid);
          return;
        }
        try {
          itemState.applyContainerSnapshotFromServerObjects(containerVeid.itemId, result.children, result.attachments, origin);
          if (origin == null) { recordLoadedContainerVersion(containerVeid.itemId, result); }
        } catch (e: any) {
          throw new Error(`itemState.applyContainerSnapshotFromServerObjects failed: ${e}`);
        }
        PageFns.setDefaultListPageSelectedItemMaybe(store, containerVeid);
        TabularFns.validateNumberOfVisibleColumnsMaybe(containerVeid.itemId);
        asContainerItem(itemState.get(containerVeid.itemId)!).childrenLoaded = true;
        delete childLoadFailures[containerVeid.itemId];
        requestArrange(store, "load-child-items");
      } else {
        recordChildLoadFailure(store, containerVeid.itemId, "unknown");
        console.error(`No items were fetched for '${containerVeid.itemId}'.`);
      }
    })
    .catch((e: any) => {
      if (childLoadInFlight[containerVeid.itemId] !== loadPromise) { return; }
      recordChildLoadFailure(store, containerVeid.itemId, networkFailureReason(e));
      console.error(`Error occurred fetching items for '${containerVeid.itemId}': ${e.message}.`);
    })
    .finally(() => {
      if (childLoadInFlight[containerVeid.itemId] !== loadPromise) { return; }
      delete childLoadInFlight[containerVeid.itemId];
      setChildLoadSettledCount(c => c + 1);
    });

  childLoadInFlight[containerVeid.itemId] = loadPromise;
  return loadPromise;
}


export enum InitiateLoadResult {
  InitiatedOrComplete,
  Failed,
  Success,
};

const itemLoadInitiatedOrComplete: { [id: Uid]: boolean } = {};
const itemLoadInFlight: { [id: Uid]: Promise<InitiateLoadResult> } = {};
/** Group id -> the page holding it, from the last load of the group id. */
const groupPageIds = new Map<Uid, Uid>();

/** The page holding the group, if `id` was loaded and turned out to be a group rather than an item. */
export function groupPageIdMaybe(id: Uid): Uid | null {
  return groupPageIds.get(id) ?? null;
}

export const initiateLoadItemMaybe = (store: StoreContextModel, id: string, containerToSortId?: Uid): Promise<InitiateLoadResult> => {
  if (itemLoadInitiatedOrComplete[id]) { return itemLoadInFlight[id] ?? Promise.resolve(InitiateLoadResult.InitiatedOrComplete); }
  if (itemState.get(id) != null) { return Promise.resolve(InitiateLoadResult.InitiatedOrComplete); }
  itemLoadInitiatedOrComplete[id] = true;

  const loadPromise: Promise<InitiateLoadResult> = server.fetchItems(id, GET_ITEMS_MODE__ITEM_AND_ATTACHMENTS_ONLY)
    .then(result => {
      if (itemLoadInFlight[id] !== loadPromise) { return InitiateLoadResult.Failed; }

      if (result != null && result.groupId != null) {
        // A group is not an item: the server sent its page. Groups change as members move, so this is not cached.
        delete itemLoadInitiatedOrComplete[id];
        const pageId = (result.item as any).id as Uid;
        groupPageIds.set(id, pageId);
        if (itemState.get(pageId) == null) {
          itemState.setItemFromServerObject(result.item, null);
          requestArrange(store, "load-item");
        }
      } else if (result != null) {
        itemState.setItemFromServerObject(result.item, null);
        if (isAttachmentsItem(itemState.get(id)!)) {
          itemState.applyAttachmentItemsSnapshotFromServerObjects(id, result.attachments[id] ?? [], null);
        } else {
          itemState.sortLinkedContainers(new Set([id]));
        }
        if (containerToSortId) {
          const parentForSort = itemState.get(containerToSortId);
          if (parentForSort) {
            if (isContainer(parentForSort)) { itemState.sortChildren(containerToSortId); }
            else if (isAttachmentsItem(parentForSort)) { itemState.sortAttachments(containerToSortId); }
          }
        }
        requestArrange(store, "load-item");
      } else {
        console.error(`Empty result fetching '${id}'.`);
      }
      return InitiateLoadResult.Success;
    })
    .catch((e: any) => {
      console.error(`Error occurred fetching item '${id}': ${e.message}.`);
      return InitiateLoadResult.Failed;
    })
    .finally(() => {
      if (itemLoadInFlight[id] === loadPromise) { delete itemLoadInFlight[id]; }
    });

  itemLoadInFlight[id] = loadPromise;
  return loadPromise;
}


export enum RemoteLoadStatus {
  Pending = "pending",
  Success = "success",
  AuthRequired = "auth-required",
  Failed = "failed"
}
export let itemLoadFromRemoteStatus: { [id: Uid]: RemoteLoadStatus } = {};
export let itemLoadLastSessionId: { [id: Uid]: string } = {};
export let linkIdToRemoteInfo: { [linkId: Uid]: { itemId: string, baseUrl: string } } = {};

export const initiateLoadItemFromRemoteMaybe = (store: StoreContextModel, itemId: string, baseUrl: string, resolveId: string, containerToSortId?: Uid, forceRetry?: boolean) => {
  linkIdToRemoteInfo[resolveId] = { itemId, baseUrl };
  const currentStatus = itemLoadFromRemoteStatus[itemId];
  if (!forceRetry) {
    if (currentStatus === RemoteLoadStatus.Pending ||
      currentStatus === RemoteLoadStatus.Success) {
      return;
    }
    if (currentStatus === RemoteLoadStatus.AuthRequired ||
      currentStatus === RemoteLoadStatus.Failed) {
      return;
    }
  } else {
    if (currentStatus === RemoteLoadStatus.Pending) { return; }
    if (currentStatus === RemoteLoadStatus.Failed) { return; }
  }
  itemLoadFromRemoteStatus[itemId] = RemoteLoadStatus.Pending;

  const session = RemoteSessions.get(baseUrl);
  if (session) {
    try {
      const sessionData = JSON.parse(session.sessionDataString);
      if (sessionData.sessionId) {
        itemLoadLastSessionId[itemId] = sessionData.sessionId;
      }
    } catch (_e) { }
  }

  remote.fetchItems(baseUrl, itemId, GET_ITEMS_MODE__ITEM_AND_ATTACHMENTS_ONLY)
    .then(result => {
      if (itemLoadFromRemoteStatus[itemId] !== RemoteLoadStatus.Pending) { return; };

      if (result != null) {
        itemLoadFromRemoteStatus[itemId] = RemoteLoadStatus.Success;
        itemState.setItemFromServerObject(result.item, baseUrl);
        // Clear the children load cache so that initiateLoadChildItemsMaybe will fetch children
        // for this newly loaded remote item when needed.
        delete childrenLoadInitiatedOrComplete[itemId];
        const linkItemMaybe = itemState.get(resolveId);
        if (linkItemMaybe) {
          const linkItem = asLinkItem(linkItemMaybe);
          linkItem.linkToResolvedId = ItemFns.fromObject(result.item, baseUrl).id;
          linkItem.linkRequiresRemoteLogin = null;
        }
        if (isAttachmentsItem(itemState.get(itemId)!)) {
          itemState.applyAttachmentItemsSnapshotFromServerObjects(itemId, result.attachments[itemId] ?? [], baseUrl);
        } else {
          itemState.sortLinkedContainers(new Set([itemId]));
        }
        if (containerToSortId) {
          const parentForSort = itemState.get(containerToSortId);
          if (parentForSort) {
            if (isContainer(parentForSort)) { itemState.sortChildren(containerToSortId); }
            else if (isAttachmentsItem(parentForSort)) { itemState.sortAttachments(containerToSortId); }
          }
        }
        requestArrange(store, "remote-load-item-success");
      } else {
        console.error(`Empty result fetching '${itemId}' from ${baseUrl}.`);
        const linkItemMaybe = itemState.get(resolveId);
        if (linkItemMaybe) {
          asLinkItem(linkItemMaybe).linkRequiresRemoteLogin = null;
        }
        itemLoadFromRemoteStatus[itemId] = RemoteLoadStatus.Failed;
        requestArrange(store, "remote-load-item-empty");
      }
    })
    .catch((e: any) => {
      const linkItemMaybe = itemState.get(resolveId);
      const isAuthError = e.message && e.message.includes("Reason: auth");

      if (isAuthError) {
        itemLoadFromRemoteStatus[itemId] = RemoteLoadStatus.AuthRequired;
        if (linkItemMaybe) {
          asLinkItem(linkItemMaybe).linkRequiresRemoteLogin = baseUrl;
        }
      } else {
        itemLoadFromRemoteStatus[itemId] = RemoteLoadStatus.Failed;
        if (linkItemMaybe) {
          asLinkItem(linkItemMaybe).linkRequiresRemoteLogin = null;
        }
      }
      console.error(`Error occurred fetching item '${itemId}' from '${baseUrl}': ${e.message}.`);
      requestArrange(store, "remote-load-item-failed");
    });
}

export const retryLoadItemFromRemote = (store: StoreContextModel, resolveId: string) => {
  const linkItemMaybe = itemState.get(resolveId);
  if (!linkItemMaybe) { return; }
  const linkItem = asLinkItem(linkItemMaybe);
  if (!linkItem.linkTo.startsWith("http")) { return; }
  const lastIdx = linkItem.linkTo.lastIndexOf('/');
  if (lastIdx == -1) { return; }
  const baseUrl = linkItem.linkTo.substring(0, lastIdx);
  const id = linkItem.linkTo.substring(lastIdx + 1);
  initiateLoadItemFromRemoteMaybe(store, id, baseUrl, linkItem.id, linkItem.parentId, true);
}

const findVisualElementsByLinkId = (linkId: Uid): Array<VisualElementSignal> => {
  const result: Array<VisualElementSignal> = [];
  try {
    const linkItem = itemState.get(linkId);
    if (!linkItem || !isLink(linkItem)) { return result; }
    const linkToId = LinkFns.getLinkToId(asLinkItem(linkItem));

    const pathsForLinkItem = VesCache.index.getPathsForDisplayId(linkId);
    for (const path of pathsForLinkItem) {
      const ves = VesCache.render.getNode(path);
      if (ves) {
        const ve = ves.get();
        if ((ve.linkItemMaybe && ve.linkItemMaybe.id === linkId) ||
          (ve.actualLinkItemMaybe && ve.actualLinkItemMaybe.id === linkId)) {
          if (!result.find(r => r === ves)) {
            result.push(ves);
          }
        }
      }
    }

    const veid = { itemId: linkToId, linkIdMaybe: linkId };
    const ves = VesCache.render.find(veid);
    for (const v of ves) {
      const ve = v.get();
      if ((ve.linkItemMaybe && ve.linkItemMaybe.id === linkId) ||
        (ve.actualLinkItemMaybe && ve.actualLinkItemMaybe.id === linkId)) {
        if (!result.find(r => r === v)) {
          result.push(v);
        }
      }
    }
  } catch (_e) {
  }
  return result;
};

export const retryVisibleLinksForHost = (store: StoreContextModel, host: string) => {
  const normalizedHost = (() => {
    try {
      return new URL(host).origin;
    } catch (_e) {
      return host;
    }
  })();

  for (const [linkId, remoteInfo] of Object.entries(linkIdToRemoteInfo)) {
    const linkItemMaybe = itemState.get(linkId);
    if (!linkItemMaybe || !isLink(linkItemMaybe)) { continue; }

    const linkItem = asLinkItem(linkItemMaybe);
    if (!linkItem.linkTo.startsWith("http")) { continue; }

    const lastIdx = linkItem.linkTo.lastIndexOf('/');
    if (lastIdx == -1) { continue; }
    const baseUrl = linkItem.linkTo.substring(0, lastIdx);
    const normalizedBaseUrl = (() => {
      try {
        return new URL(baseUrl).origin;
      } catch (_e) {
        return baseUrl;
      }
    })();

    if (normalizedBaseUrl !== normalizedHost) { continue; }

    const status = itemLoadFromRemoteStatus[remoteInfo.itemId];
    if (status === RemoteLoadStatus.AuthRequired || status === RemoteLoadStatus.Failed) {
      const parentItem = itemState.get(linkItem.parentId);
      if (parentItem && isContainer(parentItem)) {
        const containerItem = asContainerItem(parentItem);
        if (containerItem.childrenLoaded) {
          const ves = findVisualElementsByLinkId(linkId);
          if (ves.length > 0) {
            initiateLoadItemFromRemoteMaybe(store, remoteInfo.itemId, remoteInfo.baseUrl, linkId, linkItem.parentId, true);
          }
        }
      }
    }
  }
}

export const retryLinkIfVisible = (store: StoreContextModel, linkId: Uid): boolean => {
  const remoteInfo = linkIdToRemoteInfo[linkId];
  if (!remoteInfo) { return false; }

  const status = itemLoadFromRemoteStatus[remoteInfo.itemId];
  if (status !== RemoteLoadStatus.AuthRequired && status !== RemoteLoadStatus.Failed) { return false; }

  const linkItemMaybe = itemState.get(linkId);
  if (!linkItemMaybe || !isLink(linkItemMaybe)) { return false; }

  const linkItem = asLinkItem(linkItemMaybe);
  const ves = findVisualElementsByLinkId(linkId);
  if (ves.length > 0) {
    initiateLoadItemFromRemoteMaybe(store, remoteInfo.itemId, remoteInfo.baseUrl, linkId, linkItem.parentId, true);
    return true;
  }
  return false;
}

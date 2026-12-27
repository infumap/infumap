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

import { Component, Match, onCleanup, onMount, Show, Switch } from 'solid-js';
import { deferredAuthComponent } from './deferred';
import { Main } from './Main';
import { useStore } from '../store/StoreProvider';
import { navigateBack, navigateToSearch, SEARCH_PATH, switchToItem, switchToNonPage, switchToPage } from '../layout/navigation';
import { isEmptyVeid, VeFns, type Veid } from '../layout/visual-element';
import { ArrangeAlgorithm, asPageItem, isPage } from '../items/page-item';
import { isUid, POPUP_LINK_UID } from '../util/uid';
import { arrangeNow } from '../layout/arrange';
import { itemState } from '../store/ItemState';
import { GET_ITEMS_MODE__ITEM_ATTACHMENTS_CHILDREN_AND_THEIR_ATTACHMENTS, remote, requestContainerSyncSoon, server } from '../server';
import { asTextItem, isText } from '../items/text-item';
import { prepareTextDocumentProjection } from '../items/text-document';
import { searchResultForPath } from '../items/search-results';
import { TransientMessageType } from '../store/StoreProvider_Overlay';
import { isAttachmentsItem } from '../items/base/attachments-item';
import { asContainerItem, isContainer } from '../items/base/container-item';
import { markChildrenLoadAsInitiatedOrComplete } from '../layout/load';
import { Toolbar_TransientMessage } from './toolbar/Toolbar_TransientMessage';


const Login = deferredAuthComponent("Login");
const SignUp = deferredAuthComponent("SignUp");

const App: Component = () => {
  const store = useStore();

  const pathContainsItem = (path: string | null, itemId: string): boolean => {
    let currentPath: string | null = path;
    while (currentPath) {
      if (VeFns.itemIdFromPath(currentPath) === itemId) {
        return true;
      }
      currentPath = VeFns.parentPath(currentPath);
      if (currentPath === "") {
        break;
      }
    }
    return false;
  };

  const pathContainsPopupTarget = (path: string, popupVeid: Veid): boolean => {
    let currentPath: string | null = path;
    while (currentPath) {
      const veid = VeFns.veidFromPath(currentPath);
      if (veid.itemId === popupVeid.itemId &&
        (veid.linkIdMaybe === popupVeid.linkIdMaybe || veid.linkIdMaybe === POPUP_LINK_UID)) {
        return true;
      }
      currentPath = VeFns.parentPath(currentPath);
      if (currentPath === "") {
        break;
      }
    }
    return false;
  };

  const resolveFocusAfterPageBack = (focusPath: string | null, poppedPageVeid?: Veid | null): string | null => {
    const currentPageVeid = store.history.currentPageVeid();
    const currentPagePath = store.history.currentPagePath();
    if (!focusPath || !currentPageVeid || !currentPagePath) {
      return currentPagePath;
    }

    if (focusPath === currentPagePath) {
      return currentPagePath;
    }

    const popupSpec = store.history.currentPopupSpec();
    if (popupSpec != null && pathContainsPopupTarget(focusPath, popupSpec.actualVeid)) {
      return focusPath;
    }

    // A search result remains the return target even after opening that very page as the root.
    const result = searchResultForPath(store, focusPath);
    if (result && result.index == store.search.focusedIndex()) { return focusPath; }

    if (poppedPageVeid != null && pathContainsItem(focusPath, poppedPageVeid.itemId)) {
      return currentPagePath;
    }

    const currentPageItem = itemState.get(currentPageVeid.itemId);
    if (!currentPageItem || !isPage(currentPageItem)) {
      return currentPagePath;
    }

    const currentPage = asPageItem(currentPageItem);
    if (currentPage.arrangeAlgorithm !== ArrangeAlgorithm.List) {
      return currentPagePath;
    }

    const selectedVeid = store.perItem.getSelectedListPageItem(currentPageVeid);
    if (isEmptyVeid(selectedVeid)) {
      return currentPagePath;
    }

    const selectedItem = itemState.get(selectedVeid.itemId);
    if (!selectedItem) {
      return currentPagePath;
    }

    if (pathContainsItem(focusPath, selectedVeid.itemId)) {
      return focusPath;
    }

    return currentPagePath;
  };

  const replaceWithLogin = (path: string): string => {
    store.history.writeBrowserEntry(`/login?redirect=${encodeURIComponent(path)}`, "replace", false);
    return "/login";
  };

  // Resolve these paths before username lookup on both initial load and browser traversal.
  // Chats has a page ID, so opening its shortcut should leave just that page in history.
  const resolveBrowserPath = (): string => {
    const path = window.location.pathname;
    if (path != SEARCH_PATH && path != "/chats") { return path; }
    const user = store.user.getUserMaybe();
    if (!user) { return replaceWithLogin(path); }
    if (path == SEARCH_PATH) { return path; }
    const chatsPath = `/${user.queriesPageId}`;
    store.history.writeBrowserEntry(chatsPath, "replace", false);
    return chatsPath;
  };

  onMount(async () => {
    store.history.initializeBrowserEntry();
    await store.user.hydrateFromServer();
    store.currentUrlPath.set(resolveBrowserPath());
    await store.general.retrieveInstallationState();
    window.addEventListener('popstate', windowPopStateListener);
  });

  onCleanup(() => {
    window.removeEventListener('popstate', windowPopStateListener);
  });

  const loadHistoryItem = async (requestItemId: string, origin: string | null, navigationRequestId: number): Promise<string | null> => {
    const mode = GET_ITEMS_MODE__ITEM_ATTACHMENTS_CHILDREN_AND_THEIR_ATTACHMENTS;
    const result = origin == null
      ? await server.fetchItems(requestItemId, mode)
      : await remote.fetchItems(origin, requestItemId, mode);
    if (!store.history.isNavigationRequestCurrent(navigationRequestId)) { return null; }

    const itemId = (result.item as { id: string }).id;
    const existingItem = itemState.get(itemId);
    if (!existingItem || existingItem.origin !== origin) {
      const item = itemState.upsertItemFromServerObject(result.item, origin);
      if (isAttachmentsItem(item)) {
        itemState.applyAttachmentItemsSnapshotFromServerObjects(itemId, result.attachments[itemId] ?? [], origin);
      }
      if (isContainer(item)) {
        itemState.applyContainerSnapshotFromServerObjects(itemId, result.children, result.attachments, origin);
        asContainerItem(item).childrenLoaded = true;
        markChildrenLoadAsInitiatedOrComplete(itemId);
      }
    }
    return itemId;
  };

  const showHistoryLoadError = (urlPath: string, origin: string | null, error: unknown): void => {
    console.error(`Could not restore '${urlPath}'.`, error);
    const message = error instanceof Error ? error.message : String(error);
    let text = "Could not load this page. Check your connection and try again.";
    if (message.includes("Reason: auth")) {
      if (origin == null && store.user.getUserMaybe() == null) {
        // Replace the inaccessible destination so Forward history remains available.
        store.currentUrlPath.set(replaceWithLogin(urlPath));
        text = "Sign in to open this page";
      } else {
        text = "You do not have access to this page";
      }
    } else if (message.includes("Reason: not-found")) {
      text = "This page could not be found. It may have been deleted.";
    }
    store.overlay.toolbarTransientMessage.set({ text, type: TransientMessageType.Error });
  };

  const windowPopStateListener = async (e: PopStateEvent) => {
    if (store.history.finishBrowserTraversal(e.state)) { return; }
    if (store.history.shouldClosePopupOnBrowserBack(e.state)) {
      await navigateBack(store);
      return;
    }
    const navigationRequestId = store.history.beginNavigationRequest();
    const departedPageVeid = store.history.currentPageVeid();
    const direction = store.history.activateBrowserEntry(e.state);
    store.overlay.clear();

    if (direction == null) {
      store.overlay.toolbarTransientMessage.set({
        text: "This history entry has no valid ID. Reload to open this page.",
        type: TransientMessageType.Error,
      });
      return;
    }
    const p = resolveBrowserPath();
    if (p == "/login" || p == "/signup" || p == "/setup") {
      // The browser has already changed entries; restoring a route must not push one.
      store.history.writeBrowserEntry(p, "restore", false);
      store.currentUrlPath.set(p);
      return;
    }

    let navigationApplied = false;
    const restoreSavedPage = (): boolean => {
      if (!store.history.restoreBrowserEntry()) { return false; }
      navigationApplied = true;
      if (direction == "back") {
        const focusCandidate =
          store.history.getFocusPathMaybe() ??
          store.history.currentPopupSpec()?.vePath ??
          store.history.currentPagePath();
        const restoredFocusPath = resolveFocusAfterPageBack(focusCandidate, departedPageVeid);
        if (restoredFocusPath != null) {
          store.history.setFocus(restoredFocusPath);
        }
      }
      arrangeNow(store, "popstate-restore-entry");
      store.currentUrlPath.set(p);
      requestContainerSyncSoon(store);
      return true;
    };

    let origin: string | null = null;
    let itemId: string | null;
    try {
      if (restoreSavedPage()) { return; }
      if (p == SEARCH_PATH && store.user.getUserMaybe()) {
        navigateToSearch(store, true);
        return;
      }
      const parts = p.split("/");
      let urlItemId = parts[parts.length - 1];
      if (parts.length >= 4 && parts[1] == "remote") {
        origin = decodeURIComponent(parts[2]);
        urlItemId = parts[3];
      }

      if (parts.length == 2 && urlItemId != "" && !isUid(urlItemId)) {
        const userMaybe = store.user.getUserMaybe();
        itemId = userMaybe && userMaybe.username.toLowerCase() == urlItemId.toLowerCase()
          ? userMaybe.homePageId
          : await loadHistoryItem(urlItemId, null, navigationRequestId);
        if (itemId == null) { return; }
      } else if (isUid(urlItemId) || urlItemId == "") {
        itemId = urlItemId == "" ? store.user.getUserMaybe()?.homePageId ?? null : urlItemId;
      } else {
        store.currentUrlPath.set(p);
        return;
      }

      const cachedItem = itemId == null ? null : itemState.get(itemId);
      if (!cachedItem || cachedItem.origin !== origin) {
        itemId = await loadHistoryItem(itemId ?? "", origin, navigationRequestId);
        if (itemId == null) { return; }
      }

      if (!store.history.isNavigationRequestCurrent(navigationRequestId) || itemId == null) { return; }
      const item = itemState.get(itemId)!;
      const textPage = isText(item)
        ? await prepareTextDocumentProjection(store, asTextItem(item), navigationRequestId)
        : null;
      if (!store.history.isNavigationRequestCurrent(navigationRequestId)) { return; }
      if (restoreSavedPage()) { return; }

      // A reload can retain the entry ID without retaining its in-memory context.
      // Rebuild that entry from its URL, starting a new breadcrumb chain.
      navigationApplied = true;
      if (textPage != null) {
        store.history.setHistoryToSinglePage({ itemId: textPage.id, linkIdMaybe: null }, undefined, itemId);
        store.history.writeBrowserEntry(p, "restore");
        arrangeNow(store, "popstate-load-text-document");
        requestContainerSyncSoon(store);
      } else if (isPage(item)) {
        switchToPage(store, { itemId, linkIdMaybe: null }, false, true, false);
      } else {
        switchToItem(store, itemId, true, false);
      }
      // Preserve username aliases and remote URLs exactly as traversed.
      store.currentUrlPath.set(p);
    } catch (error) {
      if (!navigationApplied && !store.history.isNavigationRequestCurrent(navigationRequestId)) { return; }
      showHistoryLoadError(p, origin, error);
    }
  }

  const fallback = () => <div>waiting ...</div>;

  const fallback2 = () => {
    switchToNonPage(store, "/setup");
    return <></>;
  };

  const LoginPath: Component = () =>
    <Show when={store.general.installationState() != null} fallback={fallback()}>
      <Show when={store.general.installationState()?.hasRootUser} fallback={fallback2()}>
        <Login />
      </Show>
    </Show>;

  const signupDisabledFallback = () => {
    switchToNonPage(store, "/login");
    return <></>;
  };

  const SignUpPath: Component = () =>
    <Show when={store.general.installationState() != null} fallback={fallback()}>
      <Show when={store.general.installationState()?.hasRootUser} fallback={fallback2()}>
        <Show when={store.general.installationState()?.enableSignup} fallback={signupDisabledFallback()}>
          <SignUp />
        </Show>
      </Show>
    </Show>;

  const MainPath: Component = () =>
    <Show when={store.general.installationState() != null} fallback={fallback()}>
      <Show when={store.general.installationState()?.hasRootUser} fallback={fallback2()}>
        <Main />
      </Show>
    </Show>;

  const SetupPath: Component = () =>
    <Show when={store.general.installationState() != null} fallback={fallback()}>
      <SignUp />
    </Show>;

  // Reminder: When adding a route here, also update generate_dist_handlers.py or serve.rs
  return (
    <>
      <Switch>
        <Match when={store.currentUrlPath.get() == "/login"}><LoginPath /></Match>
        <Match when={store.currentUrlPath.get() == "/signup"}><SignUpPath /></Match>
        <Match when={store.currentUrlPath.get() == "/setup"}><SetupPath /></Match>
        <Match when={true}><MainPath /></Match>
      </Switch>
      <Show when={store.overlay.toolbarTransientMessage.get() != null}>
        <Toolbar_TransientMessage />
      </Show>
    </>
  );
};

export default App;

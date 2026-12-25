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

import { Component, For, Show, createEffect, createMemo, onMount } from "solid-js";
import { ArrangeAlgorithm } from "../../items/page-item";
import { SearchResultCaption } from "./SearchResultActions";
import { getChatRuntime } from "../../items/chat-runtime";
import { searchResultPopup } from "../../items/search-results";
import { catalogLocations, searchGridCaptionHeightPx, searchMatchRow, searchResultLocation } from "../../util/search-results";
import { VeFns } from "../../layout/visual-element";
import { VisualElement_Desktop } from "../VisualElement";
import { VisualElement_DesktopShadowLayer } from "../VisualElementShadow";
import { useStore } from "../../store/StoreProvider";
import { VesCache } from "../../layout/ves-cache";
import { PageVisualElementProps } from "./Page";
import { itemCanEdit } from "../../items/base/capabilities-item";
import { ClientOnlyItemKind } from "../../items/base/item";
import { queryChatExpandedActivityHeightPx } from "../../items/query-chat-activity-ui";
import { desktopStackRootStyle, miniatureChildItemRadiusStyle, scrollGestureStyleForArrangeAlgorithm } from "./helper";
import { PageGroupBoxes } from "./PageGroupBoxes";
import { LinearSelectionGapCover, linearSelectionGapAfterBoundsPx } from "./LinearSelectionGapCover";
import { createDocumentTextContainerHandlers } from "./document-text-container";


// REMINDER: it is not valid to access VesCache in the item components (will result in heisenbugs)

const CHAT_FOLLOW_LATEST_THRESHOLD_PX = 8;

/**
 * The chat transcript (a read-only document page) or search results (a grid or catalog page) of a query, filling the
 * query's workspace below its search box. Unlike a translucent page, which also shows its children inside another
 * item, this is not a preview: it has no chrome, and its contents are interactive.
 */
export const Page_QueryWorkspace: Component<PageVisualElementProps> = (props: PageVisualElementProps) => {
  const store = useStore();

  let scrollDiv: HTMLDivElement | undefined;
  let updatingScrollTop = false;
  let previousChildAreaHeightPx: number | null = null;
  let previousActivityHeightPx = 0;
  let latestScrollTopPx = 0;
  let followingLatestChatTurn = true;

  const pageFns = () => props.pageFns;
  const isChat = () => pageFns().pageItem().clientOnlyKind == ClientOnlyItemKind.QueryChatPage;
  const pageChildren = () => VesCache.render.getChildren(VeFns.veToPath(props.visualElement))();
  const isCatalog = () => pageFns().pageItem().arrangeAlgorithm == ArrangeAlgorithm.Catalog;
  const captionLayout = createMemo(() => isCatalog() ? {
    catalog: true, columns: 1, left: pageFns().catalogContentLeftPx(), top: pageFns().catalogPageTopPaddingPx(),
    height: pageFns().catalogLayout().captionHeightPx,
  } : {
    catalog: false, columns: pageFns().pageItem().gridNumberOfColumns,
    left: pageFns().gridPagePaddingPx(), top: pageFns().gridPageTopPaddingPx(),
    height: searchGridCaptionHeightPx(store.smallScreenMode()),
  });
  const locations = createMemo(() => {
    if (!pageFns().hasCatalogResultContext()) { return []; }
    const results = store.search.session()?.results ?? [];
    return isCatalog() ? catalogLocations(results) : results.map(searchResultLocation);
  });

  // As for a read-only document page shown as the root (e.g. a markdown file), so that text selection runs across
  // paragraphs and table cells, copies with the document's structure, and extends with the keyboard.
  const readOnlyDocumentTextSelectionIsActive = () =>
    pageFns().isDocumentPage() && !itemCanEdit(pageFns().pageItem());
  const { keyUpHandler, keyDownHandler, inputListener, beforeInputListener } =
    createDocumentTextContainerHandlers(store, () => props.visualElement, readOnlyDocumentTextSelectionIsActive);

  const maxScrollYPx = () => Math.max(0, pageFns().childAreaBoundsPx().h - pageFns().boundsPx().h);

  let openedChat: string | null = null;
  createEffect(() => {
    if (!isChat()) { return; }
    const id = pageFns().pageItem().parentId;
    if (openedChat == id) { return; }
    const source = searchResultPopup(store);
    if (!source || source.result.path.at(-1)?.id != id) { return; }
    const chat = getChatRuntime(store, id).transcript;
    if (chat.loadState != "loaded" || !pageChildren().length) { return; }
    openedChat = id;
    const answers = new Map(chat.turnActivities.map(turn => [turn.assistantRootIds[0], turn.assistantText]));
    const rows = pageChildren().map(child => child.get());
    const index = searchMatchRow(source.result, source.query, rows.map(row => {
      const id = row.displayItem.id;
      return chat.userTurns[id]?.text ?? answers.get(id) ?? "";
    }), source.fragmentOrdinal);
    const max = maxScrollYPx();
    if (index >= 0 && max > 0) {
      // Only override follow-latest on opening a match. Scrolling to the bottom re-enables it as usual.
      followingLatestChatTurn = false;
      const top = rows[index].boundsPx.y - pageFns().boundsPx().h / 4;
      store.perItem.setPageScrollYProp(VeFns.veidFromVe(props.visualElement), Math.min(1, Math.max(0, top / max)));
    }
  });

  onMount(() => {
    const veid = VeFns.veidFromVe(props.visualElement);
    const scrollXPx = store.perItem.getPageScrollXProp(veid) *
      (pageFns().childAreaBoundsPx().w - pageFns().boundsPx().w);
    const scrollYProp = isChat() && followingLatestChatTurn
      ? 1
      : store.perItem.getPageScrollYProp(veid);
    const scrollYPx = scrollYProp * maxScrollYPx();
    if (isChat() && followingLatestChatTurn) {
      store.perItem.setPageScrollYProp(veid, 1);
    }
    scrollDiv!.scrollTop = scrollYPx;
    scrollDiv!.scrollLeft = scrollXPx;
    latestScrollTopPx = scrollYPx;
  });

  createEffect(() => {
    if (!pageFns().childAreaBoundsPx()) { return; }

    updatingScrollTop = true;
    if (scrollDiv) {
      const pageVeid = VeFns.veidFromVe(props.visualElement);
      const maxPx = maxScrollYPx();
      // Read on every run, whichever branch is taken below: Solid tracks only what a run reads, so a run that skipped
      // it would stop this effect following later scroll changes (e.g. arrow keys moving the focus through search
      // results after more of them were loaded).
      const scrollYProp = store.perItem.getPageScrollYProp(pageVeid);
      const heightPx = pageFns().childAreaBoundsPx().h;
      const catalogGrew = pageFns().hasCatalogResultContext() &&
        previousChildAreaHeightPx != null && heightPx > previousChildAreaHeightPx;
      // Response info grows below its heading, first by an estimate and then by the measured height.
      // Following the bottom or scaling the scroll offset would move the heading on both passes.
      let activityResized = false;
      if (isChat() && heightPx != previousChildAreaHeightPx) {
        const activityHeightPx = queryChatExpandedActivityHeightPx(pageFns().pageItem().parentId);
        activityResized = previousChildAreaHeightPx != null && activityHeightPx != previousActivityHeightPx;
        previousActivityHeightPx = activityHeightPx;
        if (activityResized) { followingLatestChatTurn = latestScrollTopPx >= maxPx; }
      }

      if (isChat() && followingLatestChatTurn) {
        scrollDiv.scrollTop = maxPx;
        latestScrollTopPx = maxPx;
        // The scroll signal has equals: false and this effect reads it above, so an unconditional write here re-runs
        // the effect forever (stack overflow in Solid's runUpdates).
        if (scrollYProp != 1) { store.perItem.setPageScrollYProp(pageVeid, 1); }
      } else if (catalogGrew || activityResized) {
        const preservedScrollTopPx = Math.min(latestScrollTopPx, maxPx);
        scrollDiv.scrollTop = preservedScrollTopPx;
        latestScrollTopPx = preservedScrollTopPx;
        store.perItem.setPageScrollYProp(pageVeid, maxPx > 0 ? preservedScrollTopPx / maxPx : 0);
      } else {
        const nextScrollTopPx = scrollYProp * maxPx;
        scrollDiv.scrollTop = nextScrollTopPx;
        latestScrollTopPx = nextScrollTopPx;
      }
      scrollDiv.scrollLeft =
        store.perItem.getPageScrollXProp(pageVeid) *
        (pageFns().childAreaBoundsPx().w - pageFns().boundsPx().w);
    }
    previousChildAreaHeightPx = pageFns().childAreaBoundsPx().h;

    setTimeout(() => {
      updatingScrollTop = false;
    }, 0);
  });

  const scrollHandler = (_ev: Event) => {
    if (!scrollDiv || updatingScrollTop) { return; }

    if (isChat()) {
      const distanceFromBottomPx = Math.max(0, scrollDiv.scrollHeight - scrollDiv.clientHeight - scrollDiv.scrollTop);
      // Any upward scroll that leaves the bottom stops following. A threshold alone does not work: each scroll event
      // re-runs the layout effect (the scroll signal has equals: false), which snaps back to the bottom while
      // following, and trackpad gestures start with deltas smaller than the threshold, so they could never escape.
      // Being exactly at the bottom keeps following, so a browser clamp after the content shrinks doesn't count.
      if (distanceFromBottomPx < 1) {
        followingLatestChatTurn = true;
      } else if (scrollDiv.scrollTop < latestScrollTopPx) {
        followingLatestChatTurn = false;
      } else {
        followingLatestChatTurn = distanceFromBottomPx <= CHAT_FOLLOW_LATEST_THRESHOLD_PX;
      }
    }

    const maxPx = maxScrollYPx();
    if (maxPx > 0) {
      latestScrollTopPx = scrollDiv.scrollTop;
      store.perItem.setPageScrollYProp(VeFns.veidFromVe(props.visualElement), scrollDiv.scrollTop / maxPx);
    } else {
      latestScrollTopPx = 0;
    }
  };

  return (
    <div class="absolute"
      style={`left: ${pageFns().boundsPx().x}px; top: ${pageFns().boundsPx().y}px; ` +
        `width: ${pageFns().boundsPx().w}px; height: ${pageFns().boundsPx().h}px; ` +
        `${desktopStackRootStyle(props.visualElement)}`}>
      <div ref={scrollDiv}
        class="absolute"
        style={`left: 0px; top: 0px; ` +
          `width: ${pageFns().boundsPx().w}px; height: ${pageFns().boundsPx().h}px; ` +
          `background-color: #ffffff; ` +
          `overflow-y: ${pageFns().boundsPx().h < pageFns().childAreaBoundsPx().h ? "auto" : "hidden"}; ` +
          `overflow-x: ${pageFns().boundsPx().w < pageFns().childAreaBoundsPx().w ? "auto" : "hidden"}; ` +
          `${scrollGestureStyleForArrangeAlgorithm(pageFns().pageItem().arrangeAlgorithm)}` +
          `z-index: 1;`}
        onscroll={scrollHandler}>
        <div class="absolute"
          style={`left: ${pageFns().isDocumentPage() ? pageFns().documentContentLeftPx() : 0}px; top: 0px; ` +
            `width: ${pageFns().childAreaBoundsPx().w}px; height: ${pageFns().childAreaBoundsPx().h}px; ` +
            `outline: 0px solid transparent; ` +
            `${miniatureChildItemRadiusStyle(store, pageFns().boundsPx().w)}`}
          contentEditable={readOnlyDocumentTextSelectionIsActive()}
          data-infumap-read-only-document={readOnlyDocumentTextSelectionIsActive() ? "" : undefined}
          onBeforeInput={beforeInputListener}
          onKeyUp={keyUpHandler}
          onKeyDown={keyDownHandler}
          onInput={inputListener}>
          <PageGroupBoxes childVes={pageChildren()} childAreaBoundsPx={pageFns().childAreaBoundsPx()} pageItemId={props.visualElement.displayItem.id} />
          <VisualElement_DesktopShadowLayer visualElementSignals={pageChildren()} />
          <For each={pageChildren()}>{(childVes, index) => {
            const gapAfterBoundsPx = () => linearSelectionGapAfterBoundsPx(
              childVes.get().boundsPx,
              pageChildren()[index() + 1]?.get().boundsPx ?? null,
              pageFns().childAreaBoundsPx().w,
            );
            return (
              <>
                <VisualElement_Desktop visualElement={childVes.get()} suppressLocalShadow={true} />
                <Show when={pageFns().hasCatalogResultContext()}>
                  <SearchResultCaption resultVe={childVes.get()} index={index()} pageVe={props.visualElement}
                    location={locations()[index()]} layout={captionLayout()} />
                </Show>
                <LinearSelectionGapCover
                  enabled={readOnlyDocumentTextSelectionIsActive}
                  inheritCursor={readOnlyDocumentTextSelectionIsActive}
                  boundsPx={gapAfterBoundsPx} />
              </>
            );
          }}</For>
          {pageFns().renderCatalogFooterHostMaybe()}
          {pageFns().renderGridLinesMaybe()}
          {pageFns().renderCatalogResultHoverMaybe()}
          {pageFns().renderCatalogMetadataMaybe(pageFns().hasCatalogResultContext())}
          {pageFns().renderMoveOverAnnotationMaybe()}
        </div>
      </div>
    </div>
  );
}

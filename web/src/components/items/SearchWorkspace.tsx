/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Show, createEffect, createSignal, onCleanup } from "solid-js";
import { Portal } from "solid-js/web";
import { Z_INDEX_LOCAL_OVERLAY } from "../../constants";
import { enterSearchResultsMaybe } from "../../input/key";
import { ArrangeAlgorithm } from "../../items/page-item";
import { asQueryItem } from "../../items/query-item";
import {
  QUERY_WORKSPACE_CONTROLS_GAP_PX, QUERY_WORKSPACE_CONTROLS_HEIGHT_PX, QUERY_WORKSPACE_SIDE_INSET_PX,
  calcQueryWorkspaceControlsWidthPx,
} from "../../items/query-workspace";
import { discardSearch, loadMoreSearchResults, runSearch } from "../../items/search";
import {
  SEARCH_WORKSPACE_TOP_INSET_PX, SEARCH_WORKSPACE_MORE_BUTTON_HEIGHT_PX, SEARCH_WORKSPACE_MORE_BUTTON_WIDTH_PX,
  SEARCH_WORKSPACE_ARRANGE_SELECTOR_HEIGHT_PX, SEARCH_WORKSPACE_ARRANGE_SELECTOR_WIDTH_PX,
  SEARCH_WORKSPACE_ARRANGE_SELECTOR_RIGHT_INSET_PX, calcSearchWorkspaceResultsTopPx, searchResultsFooterHostId,
} from "../../items/search-results";
import { arrangeNow } from "../../layout/arrange";
import { VesCache } from "../../layout/ves-cache";
import { VeFns } from "../../layout/visual-element";
import { useStore } from "../../store/StoreProvider";
import { SEARCH_MORE_BUTTON_FOCUS_INDEX } from "../../store/StoreProvider_Search";
import { FOCUS_RING_COLOR } from "../../style";
import { VisualElement_Desktop, type VisualElementProps } from "../VisualElement";
import { VisualElement_DesktopShadowLayer } from "../VisualElementShadow";
import { createQueryEditor, normalizeQueryText, QuerySettingsRow } from "./QueryEditor";
import { SearchScopePicker } from "./QueryScopePicker";
import { QuerySearchStatusLinks } from "./QuerySearchStatusLinks";

const SEARCH_ARRANGE_OPTIONS = [
  { arrangeAlgorithm: ArrangeAlgorithm.Catalog, label: "catalog" },
  { arrangeAlgorithm: ArrangeAlgorithm.Grid, label: "grid" },
] as const;
const DISCARD_BUTTON_WIDTH_PX = QUERY_WORKSPACE_CONTROLS_HEIGHT_PX;

export function SearchWorkspace(props: VisualElementProps) {
  const store = useStore();
  const { search } = store;
  const queryItem = () => asQueryItem(props.visualElement.displayItem);
  const boundsPx = () => props.visualElement.boundsPx;
  const vePath = () => VeFns.veToPath(props.visualElement);
  const [moreButtonHost, setMoreButtonHost] = createSignal<HTMLElement | null>(null);
  const isSearching = () => search.pending()?.page == 1;
  const isLoadingMore = () => (search.pending()?.page ?? 0) > 1;
  const submitted = () => search.session() != null || isSearching();
  const hasMore = () => search.session()?.hasMore ?? false;
  const searchArrangeAlgorithm = store.general.searchResultsArrangeAlgorithm;
  const editor = createQueryEditor(props, {
    text: search.text,
    controls: ["discard", "scope"],
    onEdit: () => search.setFocusedIndex(-1),
    onFocusHandled: () => store.overlay.autoFocusSearchInput.set(false),
  });
  const submit = () => { void runSearch(store, editor.commit()); };
  const discardCurrentSearch = () => {
    editor.exitEditMode();
    discardSearch(store);
    editor.requestEditMode(0);
  };
  const discard = editor.control("discard");
  const selectLayout = (layout: ArrangeAlgorithm) => {
    if (layout == searchArrangeAlgorithm()) { return; }
    store.general.setSearchResultsArrangeAlgorithm(layout);
    store.touchToolbar();
    arrangeNow(store, "search-workspace-arrange-algorithm");
  };

  // A response from a closed view must not overwrite a later search.
  onCleanup(search.cancelPending);
  createEffect(() => {
    if (store.overlay.autoFocusSearchInput.get() && !editor.focusPending()) {
      editor.requestEditMode(search.text().length, true);
    }
  });

  // Down at the end of an unchanged query returns to its results without losing a draft edit.
  const enterResults = (ev: KeyboardEvent) => {
    const input = editor.input();
    if (ev.key != "ArrowDown" || !search.session()?.results.length || !input ||
        input.selectionStart != input.value.length || input.selectionEnd != input.value.length ||
        normalizeQueryText(input.value) != search.text()) { return false; }
    editor.exitEditMode();
    store.history.setFocus(vePath());
    if (!enterSearchResultsMaybe(store)) { return false; }
    ev.preventDefault();
    return true;
  };

  createEffect(() => {
    if (!hasMore()) {
      setMoreButtonHost(null);
      return;
    }
    searchArrangeAlgorithm();
    const raf = requestAnimationFrame(() => {
      const host = document.getElementById(searchResultsFooterHostId(queryItem().id));
      setMoreButtonHost(host instanceof HTMLElement ? host : null);
    });
    onCleanup(() => cancelAnimationFrame(raf));
  });

  const controlsWidthPx = () => {
    if (!submitted()) {
      return calcQueryWorkspaceControlsWidthPx(boundsPx().w);
    }
    return Math.min(
      760,
      Math.max(360, boundsPx().w - QUERY_WORKSPACE_SIDE_INSET_PX * 2),
    );
  };
  const inputShellWidthPx = () => Math.max(
    160,
    controlsWidthPx()
      - (submitted() ? DISCARD_BUTTON_WIDTH_PX + QUERY_WORKSPACE_CONTROLS_GAP_PX : 0),
  );
  const lowerTopPx = calcSearchWorkspaceResultsTopPx();
  const arrangeSelectorTopPx = lowerTopPx - Math.round(SEARCH_WORKSPACE_ARRANGE_SELECTOR_HEIGHT_PX / 2);
  const moreButtonHasFocusRing = () =>
    search.focusedIndex() == SEARCH_MORE_BUTTON_FOCUS_INDEX &&
    store.history.getFocusPathMaybe() == vePath();

  return (
    <>
      <div class="absolute bg-white"
        classList={{ "border-b": submitted(), "border-neutral-300": submitted() }}
        style={`left: 0px; top: 0px; width: ${boundsPx().w}px; height: ${submitted() ? lowerTopPx : boundsPx().h}px;`}>
        <div class="absolute"
          style={`left: ${Math.max(0, Math.round((boundsPx().w - controlsWidthPx()) / 2))}px; ` +
            `top: ${submitted() ? SEARCH_WORKSPACE_TOP_INSET_PX : editor.initialTopPx()}px; width: ${controlsWidthPx()}px;`}>
          <div class="flex items-start" style={`gap: ${QUERY_WORKSPACE_CONTROLS_GAP_PX}px;`}>
            <editor.Input width={inputShellWidthPx()} label="Run search" placeholder="Search…"
              icon={isSearching() ? "fa fa-circle-notch fa-spin" : "bi-search"} submit={submit} onKey={enterResults} />
            <Show when={submitted()}>
              <button
                ref={discard.buttonRef}
                class="flex shrink-0 cursor-pointer items-center justify-center rounded-xs border border-[#999] bg-white text-black disabled:cursor-default disabled:opacity-40"
                style={`width: ${DISCARD_BUTTON_WIDTH_PX}px; height: ${QUERY_WORKSPACE_CONTROLS_HEIGHT_PX}px;`}
                type="button"
                title="Discard search"
                aria-label="Discard search"
                onMouseDown={(ev) => {
                  ev.preventDefault();
                  ev.stopPropagation();
                  discardCurrentSearch();
                }}
                onMouseUp={(ev) => {
                  ev.preventDefault();
                  ev.stopPropagation();
                }}
                onKeyDown={(ev) => {
                  ev.stopPropagation();
                  if (ev.key == "Tab") {
                    discard.onTabKey(ev);
                    return;
                  }
                  if (ev.key == "Enter") {
                    ev.preventDefault();
                    discardCurrentSearch();
                  }
                }}>
                <i class="bi-x-lg" />
              </button>
            </Show>
          </div>
          <QuerySettingsRow paddingRight={submitted() ? DISCARD_BUTTON_WIDTH_PX + QUERY_WORKSPACE_CONTROLS_GAP_PX : 0}>
            <SearchScopePicker beforeChange={editor.save}
              onChange={() => { if (submitted()) { submit(); } }} {...editor.control("scope")} />
          </QuerySettingsRow>
        </div>
      </div>
      <Show when={!submitted()}>
        <QuerySearchStatusLinks style="right: 12px; bottom: 8px;" />
      </Show>
      {/* Results stay visible but faded while a new search runs. The delay avoids a flicker for fast searches. */}
      <div style={isSearching()
        ? "opacity: 0.4; transition: opacity 150ms ease 150ms;"
        : "transition: opacity 150ms ease;"}>
        <Show when={submitted()}>
          <VisualElement_DesktopShadowLayer visualElementSignals={VesCache.render.getChildren(vePath())()} />
          <For each={VesCache.render.getChildren(vePath())()}>{childVe =>
            <VisualElement_Desktop visualElement={childVe.get()} suppressLocalShadow={true} />
          }</For>
        </Show>
      </div>
      <Show when={submitted()}>
        <div class="absolute flex items-center gap-[4px]"
          style={`right: ${SEARCH_WORKSPACE_ARRANGE_SELECTOR_RIGHT_INSET_PX}px; top: ${arrangeSelectorTopPx}px; height: ${SEARCH_WORKSPACE_ARRANGE_SELECTOR_HEIGHT_PX}px; z-index: ${Z_INDEX_LOCAL_OVERLAY};`}>
          <Show when={searchArrangeAlgorithm() == ArrangeAlgorithm.Catalog}>
            <button type="button" title="Show search scores" aria-pressed={search.showScores()}
              class="mr-2 flex h-full cursor-pointer items-center gap-1 bg-white px-1 text-[11px] text-slate-500 hover:text-blue-700 aria-pressed:text-blue-700"
              onMouseDown={ev => { ev.preventDefault(); ev.stopPropagation(); }}
              onMouseUp={ev => ev.stopPropagation()}
              onClick={() => search.setShowScores(value => !value)}>
              <span aria-hidden="true" class="inline-flex size-3 items-center justify-center rounded-xs border border-slate-300">{search.showScores() ? "✓" : ""}</span>
              scores
            </button>
          </Show>
          <For each={SEARCH_ARRANGE_OPTIONS}>{option => {
            const selected = () => searchArrangeAlgorithm() == option.arrangeAlgorithm;
            return (
              <button
                class="flex items-center justify-center cursor-pointer"
                style={`width: ${SEARCH_WORKSPACE_ARRANGE_SELECTOR_WIDTH_PX}px; height: ${SEARCH_WORKSPACE_ARRANGE_SELECTOR_HEIGHT_PX}px; ` +
                  `font-size: 11px; letter-spacing: 0; font-weight: ${selected() ? 700 : 600}; ` +
                  `color: ${selected() ? "rgba(51, 65, 85, 0.92)" : "rgba(100, 116, 139, 0.76)"}; ` +
                  `background: rgba(255, 255, 255, 0.96); ` +
                  `border: 1px solid rgba(203, 213, 225, 0.95); border-radius: 5px; ` +
                  `box-shadow: 0 1px 2px rgba(15, 23, 42, 0.08);`}
                type="button"
                onMouseDown={(ev) => {
                  ev.preventDefault();
                  ev.stopPropagation();
                  selectLayout(option.arrangeAlgorithm);
                }}
                onMouseUp={(ev) => {
                  ev.preventDefault();
                  ev.stopPropagation();
                }}>
                {option.label}
              </button>
            );
          }}</For>
        </div>
      </Show>
      <Show when={submitted() && hasMore() && moreButtonHost()}>
        <Portal mount={moreButtonHost()!}>
          <button
            class="border border-[#999] rounded-xs bg-white text-black cursor-pointer disabled:cursor-default disabled:opacity-60"
            style={`width: ${SEARCH_WORKSPACE_MORE_BUTTON_WIDTH_PX}px; height: ${SEARCH_WORKSPACE_MORE_BUTTON_HEIGHT_PX}px;` +
              (moreButtonHasFocusRing() ? ` outline: 2px solid ${FOCUS_RING_COLOR}; outline-offset: 1px;` : "")}
            type="button"
            disabled={editor.isEditing() || isSearching() || isLoadingMore()}
            onMouseDown={(ev) => {
              ev.preventDefault();
              ev.stopPropagation();
              void loadMoreSearchResults(store);
            }}
            onMouseUp={(ev) => {
              ev.preventDefault();
              ev.stopPropagation();
            }}
            >
            {isLoadingMore() ? "Loading..." : "More"}
          </button>
        </Portal>
      </Show>
    </>
  );
}

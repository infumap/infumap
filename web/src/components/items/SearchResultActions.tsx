/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { Show } from "solid-js";
import { Z_INDEX_GLOBAL_POPUP, Z_INDEX_LOCAL_HIGHLIGHT } from "../../constants";
import { stepSearchResultPopup } from "../../input/key";
import { activateGridResult, openResultPage, revealSearchResult } from "../../input/search-result";
import { FileFns, isFile } from "../../items/file-item";
import { isPage } from "../../items/page-item";
import { searchGridPopup } from "../../items/search-results";
import { arrangeNow } from "../../layout/arrange";
import type { VisualElement } from "../../layout/visual-element";
import { useStore } from "../../store/StoreProvider";
import { searchGridCaptionHeightPx, searchPopupActionsHeightPx, searchResultLocation, searchResultPdfPage } from "../../util/search-grid";

// Keep the icon-only controls usable when the CDN icon font is unavailable.
const icons = {
  locate: "M8 2.5a5.5 5.5 0 1 0 .01 0 M8 1v4 M8 11v4 M1 8h4 M11 8h4",
  open: "M9 2h5v5 M14 2L7 9 M6 3H2v11h11v-4",
  expand: "M2 6V2h4 M10 2h4v4 M14 10v4h-4 M6 14H2v-4",
  previous: "M10 2.5L4.5 8l5.5 5.5",
  next: "M6 2.5L11.5 8 6 13.5",
  close: "M3 3l10 10 M3 13L13 3",
};

function ActionIcon(props: { name: keyof typeof icons }) {
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" class="shrink-0" aria-hidden="true"
      fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
      <path d={icons[props.name]} />
    </svg>
  );
}

// Let the native button handle activation without starting a desktop click or taking the arrow keys.
function buttonDown(ev: MouseEvent) {
  if (ev.button != 0) { return; }
  ev.stopPropagation();
  ev.preventDefault();
}

function buttonUp(ev: MouseEvent) {
  if (ev.button == 0) { ev.stopPropagation(); }
}

export function SearchResultCaption(props: {
  resultVe: VisualElement, index: number, pageVe: VisualElement, left: number, top: number, columns: number,
}) {
  const store = useStore();
  const height = () => searchGridCaptionHeightPx(store.smallScreenMode());
  const cell = () => props.pageVe.cellSizePx!;
  const result = () => store.search.session()?.results[props.index];
  const location = () => {
    const match = result();
    return match && searchResultLocation(match);
  };
  return (
    <Show when={location()}>{loc =>
      <button type="button" title={`Show in ${loc().path}`}
        aria-label={`Show ${result()?.path.at(-1)?.title || "item"} in ${loc().title}`}
        class="absolute flex cursor-pointer items-center justify-center gap-1 px-2 text-xs text-slate-600 hover:text-blue-700 hover:underline focus-visible:underline"
        style={{
          left: `${props.left + (props.index % props.columns) * cell().w}px`,
          top: `${props.top + (Math.floor(props.index / props.columns) + 1) * cell().h - height()}px`,
          width: `${cell().w}px`, height: `${height()}px`, "z-index": Z_INDEX_LOCAL_HIGHLIGHT,
        }}
        onMouseDown={buttonDown} onMouseUp={buttonUp}
        onClick={() => activateGridResult(store, props.resultVe, "reveal")}>
        <ActionIcon name="locate" />
        <span class="truncate">In {loc().title}</span>
      </button>
    }</Show>
  );
}

export function SearchPopupActions(props: { popup: VisualElement }) {
  const store = useStore();
  const source = () => searchGridPopup(store);
  const height = () => searchPopupActionsHeightPx(store.smallScreenMode());
  const style = () => {
    const bounds = props.popup.boundsPx;
    const desktop = store.desktopMainAreaBoundsPx();
    const width = Math.min(desktop.w, Math.max(440, Math.min(bounds.w, 620)));
    const left = Math.max(0, Math.min(desktop.w - width, bounds.x + (bounds.w - width) / 2));
    const top = Math.min(desktop.h - height(), bounds.y + bounds.h + 4);
    return `left: ${left}px; top: ${top}px; width: ${width}px; height: ${height()}px; z-index: ${Z_INDEX_GLOBAL_POPUP};`;
  };
  const close = () => {
    store.history.popPopup();
    arrangeNow(store, "search-preview-close");
  };
  const button = "flex h-full min-w-0 cursor-pointer items-center justify-center gap-1 rounded-sm px-2 hover:bg-slate-100 disabled:cursor-default disabled:opacity-35";
  const iconButton = () => button + (store.smallScreenMode() ? " w-11 shrink-0" : " w-8 shrink-0");
  return (
    <Show when={source()}>{current =>
      <div class="absolute flex items-center rounded border border-slate-300 bg-white text-[13px] text-slate-700 shadow-md"
        style={style()} onMouseDown={buttonDown} onMouseUp={buttonUp}>
        <Show when={searchResultLocation(current().result)}>{loc =>
          <button type="button" class={button} title={`Show in ${loc().path} (Enter)`}
            onClick={() => revealSearchResult(store, current().result)}>
            <ActionIcon name="locate" />
            <span class="truncate">Show in {loc().title}</span>
          </button>
        }</Show>
        <Show when={isPage(props.popup.displayItem) && current().result.path.at(-1)?.id == props.popup.displayItem.id}>
          <button type="button" class={button + " shrink-0"} title="Open page" aria-label="Open page"
            onClick={() => openResultPage(store, props.popup.displayItem.id)}>
            <ActionIcon name="expand" />{store.smallScreenMode() ? "Open" : "Open page"}
          </button>
        </Show>
        <Show when={isFile(props.popup.displayItem)}>
          <button type="button" class={button + " shrink-0"} title="Open file" aria-label="Open file"
            onClick={() => FileFns.handleLinkClick(props.popup, searchResultPdfPage(current().result))}>
            <ActionIcon name="open" />{store.smallScreenMode() ? "Open" : "Open file"}
          </button>
        </Show>
        <div class="grow" />
        <button type="button" class={iconButton()} disabled={current().index == 0} title="Previous result" aria-label="Previous result"
          onClick={() => stepSearchResultPopup(store, "ArrowLeft")}><ActionIcon name="previous" /></button>
        <span class="shrink-0 text-xs tabular-nums">{current().index + 1} / {current().count}</span>
        <button type="button" class={iconButton()} disabled={current().index + 1 == current().count} title="Next result" aria-label="Next result"
          onClick={() => stepSearchResultPopup(store, "ArrowRight")}><ActionIcon name="next" /></button>
        <button type="button" class={iconButton()} title="Close preview (Esc)" aria-label="Close preview"
          onClick={close}><ActionIcon name="close" /></button>
      </div>
    }</Show>
  );
}

/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Show, createMemo, createSignal, type JSX } from "solid-js";
import { Z_INDEX_LOCAL_HIGHLIGHT } from "../../constants";
import { activateSearchResult } from "../../input/search-result";
import type { VisualElement } from "../../layout/visual-element";
import type { SearchFragmentMatch, SearchResult } from "../../server";
import { useStore } from "../../store/StoreProvider";
import { catalogPassages, formatSearchEvidenceScore, formatSearchOverallScore } from "../../util/search-result-display";
import { searchExcerptParts, searchGridCaptionHeightPx, searchResultLocation } from "../../util/search-results";

const icons = {
  locate: "M8 2.5a5.5 5.5 0 1 0 .01 0 M8 1v4 M8 11v4 M1 8h4 M11 8h4",
  open: "M9 2h5v5 M14 2L7 9 M6 3H2v11h11v-4",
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

const actionClass = "pointer-events-auto flex min-w-0 cursor-pointer items-center gap-1 hover:text-blue-700 hover:underline focus-visible:underline";

function LocationButton(props: {
  resultVe: VisualElement, location: ReturnType<typeof searchResultLocation>, title: string,
  class: string, style?: JSX.CSSProperties,
}) {
  const store = useStore();
  return (
    <Show when={props.location}>{loc =>
      <button type="button" title={`Show in ${loc().path}`} aria-label={`Show ${props.title} in ${loc().title}`}
        class={actionClass + " text-slate-600 " + props.class} style={props.style}
        onMouseDown={buttonDown} onMouseUp={buttonUp}
        onClick={() => activateSearchResult(store, props.resultVe, "reveal")}>
        <ActionIcon name="locate" />
        <span class="truncate">In {loc().title}</span>
      </button>
    }</Show>
  );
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
    return match ? searchResultLocation(match) : null;
  };
  return (
    <LocationButton resultVe={props.resultVe} location={location()} title={result()?.path.at(-1)?.title || "item"}
      class="absolute justify-center px-2 text-xs"
      style={{
        left: `${props.left + (props.index % props.columns) * cell().w}px`,
        top: `${props.top + (Math.floor(props.index / props.columns) + 1) * cell().h - height()}px`,
        width: `${cell().w}px`, height: `${height()}px`, "z-index": Z_INDEX_LOCAL_HIGHLIGHT,
      }} />
  );
}

const typeNames: Record<string, string> = { query: "Chat", work: "Work item" };

function passageLabel(match: SearchFragmentMatch, itemType: string) {
  if (itemType == "file" && match.pageStart) {
    return match.pageEnd && match.pageEnd != match.pageStart ? `pp. ${match.pageStart}–${match.pageEnd}` : `p. ${match.pageStart}`;
  }
  if (itemType == "query") { return "In chat"; }
  if (itemType == "text") { return "In text"; }
  return null;
}

export function SearchCatalogDetails(props: {
  result: SearchResult, resultVe: VisualElement, location: ReturnType<typeof searchResultLocation>,
  metadata: string[], width: number, compact: boolean,
}) {
  const store = useStore();
  const target = () => props.result.path.at(-1)!;
  const type = () => target().itemType;
  const typeName = () => typeNames[type()] ?? type().charAt(0).toUpperCase() + type().slice(1);
  const title = () => target().title?.trim() || `Untitled ${typeName().toLowerCase()}`;
  const matches = createMemo(() => catalogPassages(props.result, type() == "note" && title().length * 8 > props.width));
  const [first, setFirst] = createSignal(0);
  const limit = () => props.compact ? 1 : 2;
  const start = () => first() >= matches().length ? 0 : Math.floor(first() / limit()) * limit();
  const displayed = createMemo(() => matches().slice(start(), start() + limit()));
  const scores = store.search.showScores;
  const details = () => {
    const labels = [typeName(), ...props.metadata];
    if (scores()) {
      const overall = formatSearchOverallScore(props.result.score);
      const titleMatch = [props.result.fragmentMatch, ...(props.result.additionalFragmentMatches ?? [])]
        .find(match => match?.sourceKind == "item_title");
      const titleScore = titleMatch && formatSearchEvidenceScore(titleMatch);
      if (titleScore && !matches().some(match => match == titleMatch)) { labels.unshift("Title " + titleScore); }
      if (props.compact && displayed().length) {
        const score = formatSearchEvidenceScore(displayed()[0]);
        if (score) { labels.unshift(score); }
      }
      if (overall) { labels.unshift(overall); }
    }
    return labels.join(" · ");
  };
  const excerpt = (match: SearchFragmentMatch) => {
    const text = match.text.trim().replace(/\s+/g, " ") + (match.textTruncated ? "…" : "");
    const width = Math.max(50, props.width - (passageLabel(match, type()) ? 100 : 24) - (scores() && !props.compact ? 90 : 0));
    return searchExcerptParts(text, store.search.session()?.text ?? "", Math.floor(width * 2 / 7));
  };
  const stop = (ev: MouseEvent) => ev.stopPropagation();
  return (
    <div class="flex h-full w-full min-w-0 flex-col justify-center pb-2" classList={{ "gap-1": !props.compact }}>
      <div class={props.compact ? "flex flex-col items-start" : "flex items-center justify-between gap-4"}>
        <button type="button" class={actionClass + " max-w-full text-left text-[15px] font-semibold text-slate-900"}
          classList={{ "min-h-10": props.compact, "min-h-6": !props.compact }}
          title={title()} onMouseDown={buttonDown} onMouseUp={buttonUp}
          onClick={ev => activateSearchResult(store, props.resultVe, "open", ev.clientX)}>
          <span class="truncate">{title()}</span>
          <Show when={type() == "file" && matches().some(match => match.pageStart)}><ActionIcon name="open" /></Show>
        </button>
        <LocationButton resultVe={props.resultVe} location={props.location} title={title()}
          class={"shrink-0 text-[13px] " + (props.compact ? "min-h-10 max-w-full" : "min-h-6 max-w-[45%]")} />
      </div>
      <For each={displayed()}>{match => {
        const label = () => passageLabel(match, type());
        const href = () => `/files/${target().id}/fragments/${match.fragmentOrdinal}`;
        return (
          <div class="flex min-w-0 items-center gap-2 text-[13px] leading-[17px] text-slate-800"
            classList={{ "min-h-10": props.compact }}>
            <Show when={label()}>{jump =>
              <button type="button" class={actionClass + " shrink-0 rounded-sm border border-slate-300 bg-white px-1.5 py-0.5 text-xs text-blue-700"}
                classList={{ "min-h-9": props.compact }}
                title={`Open ${title()} at this match`} onMouseDown={buttonDown} onMouseUp={buttonUp}
                onClick={ev => activateSearchResult(store, props.resultVe, "open", ev.clientX, match)}>
                {jump()}
              </button>
            }</Show>
            <span class="pointer-events-auto line-clamp-2 min-w-0 cursor-text select-text wrap-anywhere"
              style={{ "user-select": "text" }} onMouseDown={stop} onMouseMove={stop} onMouseUp={stop} onClick={stop}>
              <For each={excerpt(match)}>{(part, index) =>
                index() % 2 ? <mark class="bg-amber-100 text-inherit">{part}</mark> : part
              }</For>
            </span>
            <Show when={scores() && !props.compact && formatSearchEvidenceScore(match)}>{score =>
              <span class="shrink-0 text-xs text-slate-500">{score()}</span>
            }</Show>
            <Show when={match.sourceKind != "item_title"}>
              <a class={actionClass + " shrink-0 text-slate-500"} classList={{ "min-h-9 px-1": props.compact }}
                href={href()} target="_blank" rel="noopener" title="Open full fragment" aria-label="Open full fragment"
                onMouseDown={stop} onMouseUp={stop} onClick={stop}>
                <ActionIcon name="open" />
              </a>
            </Show>
          </div>
        );
      }}</For>
      <div class="flex min-w-0 items-center gap-2 text-xs text-slate-500" classList={{ "min-h-9": props.compact }}>
        <span class="pointer-events-auto min-w-0 select-text" classList={{ "truncate": !props.compact, "line-clamp-2": props.compact }} title={details()} style={{ "user-select": "text" }}
          onMouseDown={stop} onMouseMove={stop} onMouseUp={stop} onClick={stop}>{details()}</span>
        <Show when={matches().length > limit()}>
          <button type="button" class={actionClass + " shrink-0 text-blue-700"} classList={{ "min-h-9": props.compact }} title="Show next matches"
            onMouseDown={buttonDown} onMouseUp={buttonUp}
            onClick={() => setFirst(start() + limit() < matches().length ? start() + limit() : 0)}>
            {start() + 1}{displayed().length > 1 ? "–" + (start() + displayed().length) : ""} of {matches().length}{props.compact ? "" : " matches"} ›
          </button>
        </Show>
      </div>
    </div>
  );
}

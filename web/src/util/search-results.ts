/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import type { SearchResult } from "../server";

export const searchGridCaptionHeightPx = (smallScreen: boolean) => smallScreen ? 44 : 28;

// Keep the usual six columns where possible, but leave enough room to read and tap a page name.
export const searchGridColumns = (widthPx: number) => Math.max(1, Math.min(6, Math.floor(widthPx / 148)));

export function searchResultLocation(result: SearchResult) {
  // A table, composite or attachment holder may sit between the match and its page.
  const parents = result.path.slice(0, -1);
  const page = parents.findLast(segment => segment.itemType == "page");
  if (!page) { return null; }
  return {
    title: page.title?.trim() || "Untitled page",
    path: parents.map(segment => segment.title?.trim() || `[${segment.itemType}]`).join(" / "),
  };
}

/** Show more of the path only when several different pages share a name in these results. */
export function catalogLocations(results: SearchResult[]) {
  const names = new Map<string, Set<string>>();
  const locations = results.map(result => {
    const loc = searchResultLocation(result);
    if (!loc) { return null; }
    const pages = result.path.slice(0, -1).filter(segment => segment.itemType == "page");
    const ids = names.get(loc.title) ?? new Set<string>();
    ids.add(pages.at(-1)!.id);
    names.set(loc.title, ids);
    return { ...loc, pages };
  });
  return locations.map(loc => {
    if (!loc || names.get(loc.title)!.size == 1) { return loc; }
    const title = loc.pages.map(page => page.title?.trim() || "Untitled page").join(" / ");
    return { ...loc, title };
  });
}

// Keep the words in the original string, including punctuation and case. The caller renders
// alternating plain and marked spans, never markup from a document or a search query.
export function searchExcerptParts(text: string, query: string, maxChars: number): string[] {
  const words = query.match(/[\p{L}\p{M}\p{N}]+/gu);
  if (!words) { return [text]; }
  const pattern = new RegExp("(" + [...new Set(words)].sort((a, b) => b.length - a.length).join("|") + ")", "iu");
  const first = text.search(pattern);
  // Search may return a sentence longer than the two lines we can show.
  const start = text.length > maxChars ? Math.max(0, first - Math.floor(maxChars / 3)) : 0;
  const excerpt = start > 0 ? "… " + text.slice(start) : text;
  return excerpt.split(pattern);
}

export function searchResultPdfPage(result: SearchResult): number | undefined {
  return [result.fragmentMatch, ...(result.additionalFragmentMatches ?? [])]
    .find(match => match?.pageStart != null && match.pageStart > 0)?.pageStart;
}

/** The index returns sentence windows, not offsets in the rendered Markdown or chat. */
export function searchMatchRow(result: SearchResult, query: string, rows: string[], fragmentOrdinal?: number): number {
  const match = [result.fragmentMatch, ...(result.additionalFragmentMatches ?? [])]
    .find(fragment => fragment && fragment.sourceKind != "item_title" && fragment.text.trim() &&
      (fragmentOrdinal == null || fragment.fragmentOrdinal == fragmentOrdinal));
  if (!match) { return -1; }
  const normalize = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{M}\p{N}]+/gu, " ").trim();
  const texts = rows.map(normalize);
  const needle = normalize(query);
  const excerpts = match.text.split(/\.{3}|…/).map(normalize).filter(Boolean)
    .sort((a, b) => Number(b.includes(needle)) - Number(a.includes(needle)) || b.length - a.length);
  for (const excerpt of excerpts) {
    const index = texts.findIndex(text => text.includes(excerpt));
    if (index >= 0) { return index; }
  }
  // A passage can span successive paragraphs or a question and its answer.
  const joined = texts.filter(Boolean).join(" ");
  for (const excerpt of excerpts) {
    if (!needle || !excerpt.includes(needle)) { continue; }
    const start = joined.indexOf(excerpt);
    if (start < 0) { continue; }
    let offset = start + excerpt.indexOf(needle);
    for (let i = 0; i < texts.length; i++) {
      if (!texts[i]) { continue; }
      if (offset < texts[i].length) { return i; }
      offset -= texts[i].length + 1;
    }
  }
  // An explicit passage must never take the reader back to an unrelated first match.
  if (fragmentOrdinal != null) { return -1; }
  return needle ? texts.findIndex(text => text.includes(needle)) : -1;
}

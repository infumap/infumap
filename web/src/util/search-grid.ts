/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import type { SearchResult } from "../server";

export const searchGridCaptionHeightPx = (smallScreen: boolean) => smallScreen ? 44 : 28;
export const searchPopupActionsHeightPx = (smallScreen: boolean) => smallScreen ? 48 : 36;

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

export function searchResultPdfPage(result: SearchResult): number | undefined {
  return [result.fragmentMatch, ...(result.additionalFragmentMatches ?? [])]
    .find(match => match?.pageStart != null && match.pageStart > 0)?.pageStart;
}

/** The index returns sentence windows, not offsets in the rendered Markdown or chat. */
export function searchMatchRow(result: SearchResult, query: string, rows: string[]): number {
  const match = [result.fragmentMatch, ...(result.additionalFragmentMatches ?? [])]
    .find(fragment => fragment && fragment.sourceKind != "item_title" && fragment.text.trim());
  if (!match) { return -1; }
  const normalize = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{M}\p{N}]+/gu, " ").trim();
  const texts = rows.map(normalize);
  const excerpts = match.text.split(/\.{3}|…/).map(normalize).filter(Boolean);
  for (const excerpt of excerpts) {
    const index = texts.findIndex(text => text.includes(excerpt));
    if (index >= 0) { return index; }
  }
  // Rendering can split a sentence across blocks or change the spelling of a Markdown link.
  const needle = normalize(query);
  return needle ? texts.findIndex(text => text.includes(needle)) : -1;
}

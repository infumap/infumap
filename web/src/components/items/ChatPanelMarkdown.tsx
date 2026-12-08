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

import { Component, For, JSX, Match, Show, Switch, createMemo } from "solid-js";
import { Dynamic } from "solid-js/web";
import { NoteFlags, noteHasBulletStyle, noteHasNumberedStyle, noteIndentLevelFromFlags } from "../../items/base/flags-item";
import { TextDocumentBlock, TextDocumentInlineText, parseTextDocumentBlocks } from "../../items/markdown-blocks";
import { NoteInlineMarkFlags, noteInlineTextSegments, safeNoteLinkUrl } from "../../items/note-item";
import { navigateToInfumapItemUrl } from "../../layout/navigation";
import { useStore } from "../../store/StoreProvider";

/**
 * A model's Markdown answer as HTML, for the chat panel. The chat page shows answers as items, laid out by the
 * arrange code for a page; the panel is outside the page, so it renders the same parsed blocks directly. Item links
 * open the item, so the chat can send the user to what it found while it stays on screen.
 */
export const ChatPanelMarkdown: Component<{ text: string }> = (props) => {
  const store = useStore();
  const blocks = createMemo(() => parseTextDocumentBlocks(props.text, true));

  const inline = (text: TextDocumentInlineText): JSX.Element =>
    <For each={noteInlineTextSegments(text.inlineMarks, text.urls, text.title)}>{segment => {
      const style = [
        segment.flags & NoteInlineMarkFlags.Bold ? "font-weight: 600;" : "",
        segment.flags & NoteInlineMarkFlags.Italic ? "font-style: italic;" : "",
      ].join(" ");
      const url = safeNoteLinkUrl(segment.url);
      if (url == null) { return <span style={style}>{segment.text}</span>; }
      if (url.startsWith("infumap:")) {
        return <a href={url} class="cursor-pointer text-blue-700 hover:underline" style={style}
          onClick={ev => { ev.preventDefault(); void navigateToInfumapItemUrl(store, url); }}>{segment.text}</a>;
      }
      return <a href={url} target="_blank" rel="noopener noreferrer" class="text-blue-700 hover:underline" style={style}>
        {segment.text}
      </a>;
    }}</For>;

  /** The number of each numbered paragraph: consecutive numbered items at the same indent count up. */
  const numbers = createMemo(() => {
    const result = new Map<TextDocumentBlock, number>();
    const counters: Array<number> = [];
    for (const block of blocks()) {
      if (block.kind != "paragraph" || !(noteHasBulletStyle(block.noteFlags) || noteHasNumberedStyle(block.noteFlags))) {
        counters.length = 0;
        continue;
      }
      const level = noteIndentLevelFromFlags(block.noteFlags);
      counters.length = level + 1;
      if (noteHasNumberedStyle(block.noteFlags)) {
        counters[level] = (counters[level] ?? 0) + 1;
        result.set(block, counters[level]);
      } else {
        counters[level] = 0;
      }
    }
    return result;
  });

  const textBlock = (block: Extract<TextDocumentBlock, { kind: "paragraph" | "heading" }>) => {
    if (block.kind == "heading") {
      const size = block.headingLevel == 1 ? "text-[16px]" : block.headingLevel == 2 ? "text-[15px]" : "text-[14px]";
      return <div class={`mt-2 mb-1 font-semibold first:mt-0 ${size}`}>{inline(block)}</div>;
    }
    if (block.noteFlags & NoteFlags.Code) {
      return <pre class="my-1 overflow-x-auto rounded-control bg-neutral-100 px-2 py-1 text-[12px] leading-[17px]">{block.title}</pre>;
    }
    const indentPx = noteIndentLevelFromFlags(block.noteFlags) * 16;
    const bullet = noteHasBulletStyle(block.noteFlags);
    const number = numbers().get(block);
    if (bullet || number != null) {
      return <div class="my-0.5 flex" style={`padding-left: ${indentPx}px;`}>
        <span class="w-[18px] shrink-0 text-neutral-500">{bullet ? "•" : `${number}.`}</span>
        <span class="min-w-0">{inline(block)}</span>
      </div>;
    }
    return <div class="my-1.5 first:mt-0 last:mb-0" style={`padding-left: ${indentPx}px;`}>{inline(block)}</div>;
  };

  return (
    <div class="select-text text-[13px] leading-[19px] text-neutral-900" style="overflow-wrap: anywhere;">
      <For each={blocks()}>{block =>
        <Switch>
          <Match when={block.kind == "divider"}>
            <hr class="my-2 border-chrome-line" />
          </Match>
          <Match when={block.kind == "table" && block}>{table =>
            <div class="my-1.5 overflow-x-auto">
              <table class="border-collapse text-[12px] leading-[17px]">
                <thead>
                  <tr>
                    {/* Solid's validator parses the template outside a table and strips the <th>. Dynamic creates it directly. */}
                    <For each={table().columns}>{column =>
                      <Dynamic component="th" class="border border-chrome-line bg-neutral-50 px-1.5 py-0.5 text-left font-semibold">
                        {column}
                      </Dynamic>
                    }</For>
                  </tr>
                </thead>
                <tbody>
                  <For each={table().rows}>{row =>
                    <tr>
                      <For each={row.cells}>{cell =>
                        <td class="border border-chrome-line px-1.5 py-0.5 align-top">{inline(cell)}</td>
                      }</For>
                    </tr>
                  }</For>
                </tbody>
              </table>
            </div>
          }</Match>
          <Match when={block.kind == "paragraph" || block.kind == "heading"}>
            <Show when={block.kind != "table" && block.kind != "divider" && block}>{text => textBlock(text())}</Show>
          </Match>
        </Switch>
      }</For>
    </div>
  );
};

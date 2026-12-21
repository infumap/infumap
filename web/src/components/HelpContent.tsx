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

import { Component, For, JSX, Show } from "solid-js";
import { MOD } from "../util/platform";


// Shown in the help overlay and on the login page. Keep in sync with input/key.ts, input/mouse_*.ts and the
// keyboard listeners in Main.tsx.

interface HelpRow {
  /** Alternative ways to do the same thing. Each is a list of keys pressed together. */
  keys: Array<Array<string>>,
  text: string,
}

interface HelpSection {
  title: string,
  rows: Array<HelpRow>,
  /** Followed by the single-key shortcuts for each item type. */
  withCreateKeys?: boolean,
}

/** Mouse actions, shown as words rather than key caps. */
const MOUSE_ACTIONS = new Set(["Drop files", "Right-click", "Long press", "Drag", "Drag background"]);

/** Also shown next to each entry in the / menu (ContextMenu.tsx). Names match newItemInContext's type argument. */
// [key, item type as passed to newItemInContext, label shown in help].
export const CREATE_KEYS: Array<[string, string, string]> = [
  ["N", "note", "note"], ["P", "page", "page"], ["T", "table", "table"], ["X", "text", "text file"],
  ["R", "rating", "rating"], ["W", "password", "password"], ["L", "link", "link"], ["D", "divider", "divider"],
];

const SECTIONS: Array<HelpSection> = [
  {
    title: "Create",
    withCreateKeys: true,
    rows: [
      { keys: [["/"]], text: "Add an item at the cursor, choosing its type" },
      { keys: [["Drop files"]], text: "Upload files to where you drop them" },
      { keys: [[MOD, "V"]], text: "Upload a copied image or file to the pointer, e.g. after Copy image in a browser" },
    ],
  },
  {
    title: "Navigate",
    rows: [
      { keys: [[MOD, "Shift", "H"]], text: "Go to your home page" },
      { keys: [["Right-click"]], text: "Go back. It doesn't open a menu." },
      { keys: [["← ↑ → ↓"]], text: "Move focus between items" },
      { keys: [["Enter"]], text: "Open or step into the focused item" },
      { keys: [["Space"]], text: "Open the focused item in a popup" },
      { keys: [["Esc"]], text: "Close the popup, or move focus up a level" },
      { keys: [[MOD, "Enter"]], text: "Hide or show the toolbar and dock" },
    ],
  },
  {
    title: "Edit",
    rows: [
      { keys: [["F2"]], text: "Edit the focused item" },
      { keys: [["Esc"]], text: "Stop editing" },
      { keys: [["Long press"]], text: "Edit a page's title" },
      { keys: [[MOD, "Z"], [MOD, "Shift", "Z"]], text: "Undo / redo text edits" },
      { keys: [["Shift", "Right-click"]], text: "Browser menu for the text you are editing (spelling, paste)" },
    ],
  },
  {
    title: "Arrange",
    rows: [
      { keys: [["Drag"]], text: "Move an item" },
      { keys: [["Ctrl", "Drag"]], text: "Make a link to the item" },
      { keys: [["Shift", "Drag"]], text: "Clone the item (its children are not cloned)" },
      { keys: [["Drag background"]], text: "Select several items" },
      { keys: [["Shift", "↑"], ["Shift", "↓"]], text: "Extend a selection in a list or table column" },
      { keys: [["Ctrl", "Space"]], text: "Select all items in the focused table column" },
    ],
  },
  {
    title: "Find and chat",
    rows: [
      { keys: [[MOD, "F"]], text: "Find on this page" },
      { keys: [[MOD, "Shift", "F"]], text: "Open Search" },
      { keys: [[MOD, "Shift", "K"]], text: "Open Chats" },
      { keys: [[MOD, "K"]], text: "Open or focus the chat panel" },
      { keys: [[MOD, "P"]], text: "Print the current page" },
      { keys: [["?"]], text: "Show this help" },
    ],
  },
];


export const Key: Component<{ children: JSX.Element }> = (props) =>
  <kbd class="inline-block min-w-[20px] px-[5px] text-center text-[11px] leading-[18px] font-mono text-neutral-700 bg-neutral-50 border border-neutral-300 rounded-sm shadow-[0_1px_0_#d4d4d4] whitespace-nowrap">
    {props.children}
  </kbd>;

const KeyCombo: Component<{ keys: Array<string> }> = (props) =>
  <span class="inline-flex items-center gap-[3px]">
    <For each={props.keys}>{(k, i) =>
      <>
        <Show when={i() > 0}>
          <span class="text-[10px] text-neutral-400">+</span>
        </Show>
        <Show when={MOUSE_ACTIONS.has(k)} fallback={<Key>{k}</Key>}>
          <span class="text-[13px] text-neutral-600 italic whitespace-nowrap">{k}</span>
        </Show>
      </>
    }</For>
  </span>;

const Keys: Component<{ alternatives: Array<Array<string>> }> = (props) =>
  <span class="inline-flex flex-wrap items-center gap-x-[5px] gap-y-[3px]">
    <For each={props.alternatives}>{(combo, i) =>
      <>
        <Show when={i() > 0}><span class="text-[11px] text-neutral-400">or</span></Show>
        <KeyCombo keys={combo} />
      </>
    }</For>
  </span>;

const SectionTitle: Component<{ children: JSX.Element }> = (props) =>
  <div class="text-[11px] font-semibold uppercase tracking-wide text-neutral-500 mb-[6px]">{props.children}</div>;


/** A short introduction, keyboard and mouse shortcuts, and tips for using PDFs. */
export const HelpContent: Component = () => {
  return (
    <div class="text-[13px] text-neutral-800">
      <p class="mb-4 leading-snug text-neutral-700">
        Everything in Infumap is an item. Press <Key>/</Key> to add one, or a letter key (listed below) to add a
        specific type.
      </p>

      <For each={SECTIONS}>{section =>
        <div class="mb-4 last:mb-0">
          <SectionTitle>{section.title}</SectionTitle>
          <div class="grid grid-cols-[minmax(0,7.5rem)_1fr] sm:grid-cols-[minmax(0,10rem)_1fr] gap-x-3 gap-y-[5px] items-baseline">
            <For each={section.rows}>{row =>
              <>
                <Keys alternatives={row.keys} />
                <span class="leading-snug">{row.text}</span>
              </>
            }</For>
          </div>
          <Show when={section.withCreateKeys}>
            <div class="mt-[8px] mb-[4px] text-neutral-600">Or press a letter to add that type of item:</div>
            <div class="grid grid-cols-4 gap-x-3 gap-y-[5px]">
              <For each={CREATE_KEYS}>{([k, _, label]) =>
                <span class="inline-flex items-center gap-[6px]"><Key>{k}</Key><span>{label}</span></span>
              }</For>
            </div>
          </Show>
        </div>
      }</For>
      <SectionTitle>PDFs in chat and search</SectionTitle>
      <p class="leading-snug">
        Select a PDF and open <strong>ⓘ</strong> in the toolbar. Choose <strong>Run high-quality extraction</strong>
        {" "}to read charts and tables with a vision model. Close the popup and reopen it to check progress.
        Choose <strong>Pause</strong> to keep saved pages and <strong>Resume</strong> to continue later.
        Chat and search use the text marked <strong>In use</strong>. After a successful run, standard text is
        for viewing only.
      </p>
      <p class="mt-2 leading-snug">
        Under <strong>Unpublished preview</strong>, select a saved page and open its Markdown in a new tab.
        Check important figures and units against the original PDF.
        The <strong>Visual observations</strong> heading separates the model’s reading of diagrams or trends from printed claims.
        Changing models leaves saved text unchanged. Choose <strong>Run again</strong> to update it.
      </p>
    </div>
  );
}

/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Match, Show, Switch, createEffect, createMemo, createSignal, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { Z_INDEX_GLOBAL_APP_OVERLAY } from "../../constants";
import type { QueryProfile } from "../../items/query-configuration";
import { useStore } from "../../store/StoreProvider";
import type { Uid } from "../../util/uid";
import { stopQueryPickerEvent } from "./QueryPickerPopover";
import { DIALOG_INPUT_CLASS, FLOATING_DIALOG_SURFACE_CLASS, DialogHeader, dialogButtonClass } from "../library/dialogStyle";

const nameEncoder = new TextEncoder();

/** The server's rules for a profile name, so a form can explain a problem before submitting. */
export function profileNameProblem(name: string): string | null {
  const trimmed = name.trim();
  if (trimmed == "") { return "Enter a profile name."; }
  if (/[\u0000-\u001f\u007f-\u009f]/.test(trimmed)) { return "Remove control characters from the name."; }
  if (nameEncoder.encode(trimmed).length > 120) { return "The name is too long."; }
  return null;
}

const iconButtonClass = "flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded text-neutral-500 hover:bg-control-hover hover:text-neutral-800 disabled:cursor-default disabled:opacity-30 disabled:hover:bg-transparent";

const MANAGER_WIDTH_PX = 300;
const MANAGER_MAX_HEIGHT_PX = 480;

/**
 * Account profile management. Queries keep their setups. It opens beside the profile button it came from, at the
 * width of a list of short names: centred near the top of the window, at a page's width, it was far from where it was
 * opened and mostly empty.
 */
export function QueryProfileManager(props: { anchor: DOMRect | null, onClose: () => void }) {
  const store = useStore();
  const ownerId = store.user.getUserMaybe()?.userId ?? null;
  let panel: HTMLDivElement | undefined;
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [renaming, setRenaming] = createSignal<Uid | null>(null);
  const [name, setName] = createSignal("");
  const [deleting, setDeleting] = createSignal<Uid | null>(null);
  const collection = createMemo(() => store.general.queryProfiles.collection());
  const profiles = () => collection()?.profiles ?? [];
  createEffect(() => {
    if ((store.user.getUserMaybe()?.userId ?? null) != ownerId) { props.onClose(); }
  });
  onMount(() => {
    void store.general.queryProfiles.refresh();
    queueMicrotask(() => panel?.focus());
    const keydown = (ev: KeyboardEvent) => {
      if (ev.key != "Escape") { return; }
      ev.preventDefault(); ev.stopImmediatePropagation();
      if (renaming() != null || deleting() != null) { cancelEdit(); }
      else { props.onClose(); }
    };
    window.addEventListener("keydown", keydown, true);
    onCleanup(() => window.removeEventListener("keydown", keydown, true));
  });

  const focusRow = (id: Uid, action: string) => {
    const row = panel?.querySelector<HTMLElement>(`[data-profile="${id}"]`);
    const target = row?.querySelector<HTMLButtonElement>(`button[data-action="${action}"]:enabled`)
      ?? row?.querySelector<HTMLElement>("input:enabled, button[data-action=rename]:enabled");
    (target ?? panel)?.focus();
  };
  const cancelEdit = () => {
    const id = renaming() ?? deleting();
    const action = renaming() != null ? "rename" : "delete";
    setRenaming(null); setDeleting(null); setError(null);
    if (id) { focusRow(id, action); }
  };
  const run = async (id: Uid, control: string, action: () => Promise<unknown>) => {
    if (busy()) { return; }
    setBusy(true); setError(null);
    try { await action(); }
    catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    finally {
      setBusy(false);
      // The save disables the controls and the returned list replaces them. Keep Tab inside the dialog.
      if (document.activeElement == document.body) { focusRow(id, control); }
    }
  };
  const startRename = (profile: QueryProfile) => {
    setDeleting(null); setError(null);
    setName(profile.name);
    setRenaming(profile.id);
  };
  const submitRename = (ev: SubmitEvent, profile: QueryProfile) => {
    ev.preventDefault();
    const problem = profileNameProblem(name());
    if (problem != null) { setError(problem); return; }
    if (name().trim() == profile.name) { cancelEdit(); return; }
    void run(profile.id, "rename", async () => { await store.general.queryProfiles.rename(profile.id, name().trim()); setRenaming(null); });
  };

  const panelKeyDown = (ev: KeyboardEvent) => {
    ev.stopPropagation();
    if (ev.key != "Tab" || panel == null) { return; }
    const elements = Array.from(panel.querySelectorAll<HTMLElement>("button:not([disabled]), input:not([disabled])"));
    if (elements.length == 0) { return; }
    const first = elements[0]!;
    const last = elements[elements.length - 1]!;
    if (!elements.includes(document.activeElement as HTMLElement)) { ev.preventDefault(); (ev.shiftKey ? last : first).focus(); }
    else if (ev.shiftKey && document.activeElement == first) { ev.preventDefault(); last.focus(); }
    else if (!ev.shiftKey && document.activeElement == last) { ev.preventDefault(); first.focus(); }
  };

  const row = (profile: QueryProfile, index: () => number) => <div data-profile={profile.id} class="border-b border-chrome-line px-3 py-2 last:border-b-0">
    <Switch fallback={
      <div class="flex items-center gap-1">
        <Show when={profiles().length > 1}>
          <button type="button" data-action="up" class={iconButtonClass} aria-label={`Move ${profile.name} up`} title="Move up"
            disabled={busy() || index() == 0} onClick={() => void run(profile.id, "up", () => store.general.queryProfiles.move(profile.id, index() - 1))}>
            <i class="bi-arrow-up" /></button>
          <button type="button" data-action="down" class={iconButtonClass} aria-label={`Move ${profile.name} down`} title="Move down"
            disabled={busy() || index() == profiles().length - 1} onClick={() => void run(profile.id, "down", () => store.general.queryProfiles.move(profile.id, index() + 1))}>
            <i class="bi-arrow-down" /></button>
        </Show>
        <button type="button" data-action="rename" class="flex h-7 min-w-0 grow cursor-pointer items-center gap-2 rounded px-1 text-left text-[13px] font-medium hover:bg-control-hover"
          aria-label={`Rename ${profile.name}`} title={`Rename “${profile.name}”`} disabled={busy()} onClick={() => startRename(profile)}>
          <span class="grow truncate">{profile.name}</span>
          <i class="bi-pencil shrink-0 text-neutral-500" aria-hidden="true" />
        </button>
        <button type="button" data-action="delete" class={iconButtonClass} aria-label={`Delete ${profile.name}`} title="Delete"
          disabled={busy()} onClick={() => { setRenaming(null); setError(null); setDeleting(profile.id); }}>
          <i class="bi-trash" /></button>
      </div>
    }>
      <Match when={renaming() == profile.id}>
        <form class="flex h-7 items-center gap-1" onSubmit={ev => submitRename(ev, profile)}>
          <input ref={el => queueMicrotask(() => { el.focus(); el.select(); })} aria-label="Profile name" value={name()}
            class={`min-w-0 grow ${DIALOG_INPUT_CLASS}`}
            disabled={busy()} onInput={ev => setName(ev.currentTarget.value)} />
          <button type="submit" class={dialogButtonClass()} disabled={busy()}>Save</button>
          <button type="button" class={dialogButtonClass()} disabled={busy()} onClick={cancelEdit}>Cancel</button>
        </form>
      </Match>
      <Match when={deleting() == profile.id}>
        <div class="flex flex-wrap items-center gap-2 py-1 text-[12px]">
          <span class="min-w-0 grow wrap-anywhere">Delete “{profile.name}”?</span>
          <button type="button" class={`${dialogButtonClass()} !text-red-700`} disabled={busy()}
            ref={el => queueMicrotask(() => el.focus())}
            onClick={() => void run(profile.id, "delete", async () => { await store.general.queryProfiles.delete(profile.id); setDeleting(null); })}>Delete</button>
          <button type="button" class={dialogButtonClass()} disabled={busy()} onClick={cancelEdit}>Cancel</button>
        </div>
      </Match>
    </Switch>
  </div>;

  const panelStyle = () => {
    const margin = 8;
    const gap = 6;
    const width = Math.min(MANAGER_WIDTH_PX, window.innerWidth - margin * 2);
    const rect = props.anchor;
    if (rect == null) {
      return `left: ${Math.max(margin, (window.innerWidth - width) / 2)}px; top: 10vh; width: ${width}px; ` +
        `max-height: ${Math.min(MANAGER_MAX_HEIGHT_PX, window.innerHeight * 0.8)}px;`;
    }
    const above = rect.top - margin - gap;
    const below = window.innerHeight - rect.bottom - margin - gap;
    const placeAbove = above > below;
    const left = Math.max(margin, Math.min(rect.left, window.innerWidth - width - margin));
    const vertical = placeAbove ? `bottom: ${window.innerHeight - rect.top + gap}px;` : `top: ${rect.bottom + gap}px;`;
    return `left: ${left}px; ${vertical} width: ${width}px; max-height: ${Math.min(MANAGER_MAX_HEIGHT_PX, placeAbove ? above : below)}px;`;
  };

  // A right click means Back in Infumap, so anywhere, in the dialog or outside it, it closes the dialog. The dialog is
  // portalled outside the app's main div, so the app's own handling (and its suppression of the browser menu) does not
  // reach it. Shift+right-click in the rename field keeps the browser's menu, as in the app's text editors.
  const panelMouseDown = (ev: MouseEvent) => {
    ev.stopPropagation();
    if (ev.button == 2 && !(ev.shiftKey && ev.target instanceof HTMLInputElement)) { props.onClose(); }
  };
  const suppressContextMenu = (ev: MouseEvent) => {
    if (ev.shiftKey && ev.target instanceof HTMLInputElement) { return; }
    ev.preventDefault();
  };

  return <Portal mount={document.body}>
    <div class="fixed inset-0 bg-black/20" style={`z-index: ${Z_INDEX_GLOBAL_APP_OVERLAY + 2};`}
      onMouseDown={ev => { ev.stopPropagation(); props.onClose(); }} onClick={stopQueryPickerEvent}
      onContextMenu={suppressContextMenu} />
    <div ref={panel} tabindex={-1} role="dialog" aria-modal="true" aria-label="Manage query profiles"
      class={`fixed flex flex-col overflow-hidden outline-hidden ${FLOATING_DIALOG_SURFACE_CLASS}`}
      style={`${panelStyle()} z-index: ${Z_INDEX_GLOBAL_APP_OVERLAY + 3};`}
      onMouseDown={panelMouseDown} onMouseUp={stopQueryPickerEvent} onClick={stopQueryPickerEvent}
      onContextMenu={suppressContextMenu} onKeyDown={panelKeyDown} onKeyUp={stopQueryPickerEvent}>
      <DialogHeader title="Manage profiles" onClose={props.onClose}
        description={profiles().length > 0 ? "The first profile is the default for new chats." : undefined} />
      <Show when={error() ?? store.general.queryProfiles.error()}>{message =>
        <div role="alert" class="shrink-0 border-b border-chrome-line bg-red-50 px-3 py-2 text-[12px] text-red-700">{message()}</div>
      }</Show>
      <div class="min-h-0 grow overflow-y-auto">
        <Show when={collection() != null} fallback={<div class="px-3 py-3 text-[12px] text-neutral-500">Loading profiles…</div>}>
          <For each={profiles()} fallback={<div class="px-3 py-3 text-[12px] text-neutral-500">No saved profiles. To save a query's setup, choose Save as new… in its profile menu.</div>}>
            {(profile, index) => row(profile, index)}</For>
        </Show>
      </div>
    </div>
  </Portal>;
}

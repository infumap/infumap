/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Show, createMemo, createSignal, onCleanup } from "solid-js";
import { Portal } from "solid-js/web";
import { MOUSE_MOVE_AMBIGUOUS_PX, Z_INDEX_GLOBAL_APP_OVERLAY } from "../../constants";
import { type QueryItem } from "../../items/query-item";
import { getChatRuntime } from "../../items/chat-runtime";
import { cloneQueryConfiguration, queryConfigurationsEqual, scopeRefsEqual, type QueryConfiguration, type QueryProfile } from "../../items/query-configuration";
import {
  appliedSavedProfile, applyQueryProfile, isQueryConfigurationModified, queryChatScopeFixedReason,
  queryConfigurationChangeBlockedReason,
} from "../../items/query-configuration-state";
import { queryConfigurationIssues } from "../../items/query-configuration-availability";
import { refreshQueryCollections } from "../../items/query-scope";
import { useStore } from "../../store/StoreProvider";
import { TransientMessageType } from "../../store/StoreProvider_Overlay";
import { QueryPickerPopover } from "./QueryPickerPopover";
import { QueryProfileManager, profileNameProblem } from "./QueryProfileManager";
import { profileDropTarget } from "./profileDropTarget";
import { DIALOG_INPUT_CLASS, DIALOG_SURFACE_CLASS, dialogButtonClass } from "../library/dialogStyle";

interface QueryProfilePickerProps {
  queryItem: () => QueryItem,
  expanded?: boolean,
  disabled?: () => boolean,
  blockedReason?: () => string | null,
  beforeChange?: () => void,
  onChange?: (scopeChanged: boolean) => void,
  buttonRef?: (el: HTMLButtonElement) => void,
  onTabKey?: (ev: KeyboardEvent) => void,
}

const actionClass = "flex w-full min-w-0 cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-left text-[12px] text-neutral-700 hover:bg-control-hover focus-visible:outline-2 focus-visible:outline-focus disabled:cursor-default disabled:opacity-40";

/** New Chat lists the profiles in saved order. Compact views put the same choices in the actions menu. */
export function QueryProfilePicker(props: QueryProfilePickerProps) {
  const store = useStore();
  const [managing, setManaging] = createSignal<DOMRect | null | false>(false);
  let button: HTMLButtonElement | undefined;
  const [busy, setBusy] = createSignal(false);
  const [naming, setNaming] = createSignal(false);
  const [newName, setNewName] = createSignal("");

  const collection = createMemo(() => store.general.queryProfiles.collection());
  const profiles = () => collection()?.profiles ?? [];
  const runtime = () => getChatRuntime(store, props.queryItem());
  const active = createMemo(() => appliedSavedProfile(store, props.queryItem()));
  const isActive = (profile: QueryProfile) => active()?.id == profile.id;
  const modified = createMemo(() => isQueryConfigurationModified(store, props.queryItem()));
  const unavailable = (profile: QueryProfile) => queryConfigurationIssues(store, profile.configuration)
    .filter(issue => issue.active && issue.status == "unavailable");
  const reason = (): string | null => props.blockedReason?.() ?? queryConfigurationChangeBlockedReason(store, props.queryItem())
    ?? (props.disabled?.() ? "Wait for the current response to finish." : null);
  const saveBlockedReason = () => reason() ?? (!runtime().configurationInitialized ? "Wait for this query's setup to load." : null);
  /** A profile sets the scope, which a chat's first message fixes. Saving a profile from the chat still works. */
  const fixedScope = () => queryChatScopeFixedReason(store, props.queryItem()) != null;
  const applyBlockedReason = () => reason() ?? (fixedScope() ? "This chat’s scope is fixed. Start a new chat to switch profiles." : null);

  const showError = (error: unknown) => {
    const text = error instanceof Error ? error.message : String(error);
    store.overlay.toolbarTransientMessage.set({ text, type: TransientMessageType.Error });
    window.setTimeout(() => { if (store.overlay.toolbarTransientMessage.get()?.text == text) { store.overlay.toolbarTransientMessage.set(null); } }, 3000);
  };
  const run = async (action: () => Promise<void>) => {
    if (busy()) { return; }
    setBusy(true);
    try { await action(); } catch (error) { showError(error); } finally { setBusy(false); }
  };

  /** Applying the active profile again resets the query's changes to it, as currently saved. */
  const apply = (profile: QueryProfile) => {
    if (applyBlockedReason() != null) { return; }
    const previousScope = runtime().configuration.scope;
    props.beforeChange?.();
    applyQueryProfile(store, props.queryItem(), profile);
    props.onChange?.(!scopeRefsEqual(previousScope, profile.configuration.scope));
  };
  /** A saved setup becomes this query's applied profile, unless the query changed while saving. */
  const adopt = (profile: QueryProfile, configuration: QueryConfiguration) => {
    if (applyBlockedReason() != null || !queryConfigurationsEqual(runtime().configuration, configuration)) { return; }
    applyQueryProfile(store, props.queryItem(), profile);
  };
  const saveToActive = (close: () => void) => {
    const profile = active();
    if (profile == null || !modified() || saveBlockedReason() != null) { return; }
    const configuration = cloneQueryConfiguration(runtime().configuration);
    void run(async () => {
      adopt(await store.general.queryProfiles.setConfiguration(profile.id, configuration), configuration);
      close();
    });
  };
  const saveAsNew = (ev: SubmitEvent, close: () => void) => {
    ev.preventDefault();
    const problem = profileNameProblem(newName());
    if (problem != null) { showError(problem); return; }
    if (saveBlockedReason() != null) { return; }
    const configuration = cloneQueryConfiguration(runtime().configuration);
    void run(async () => {
      const profile = await store.general.queryProfiles.create(newName().trim(), configuration);
      setNaming(false);
      close();
      adopt(profile, configuration);
    });
  };

  const label = () => active()?.name ?? (collection() == null ? "Profile" : "No profile");
  const isDefault = (profile: QueryProfile) => profiles()[0]?.id == profile.id;
  const title = (profile: QueryProfile | null) => profile == null ? "No profile applied" : [
    profile.name,
    isDefault(profile) ? "Default for new chats" : null,
    isActive(profile) && modified() ? (props.expanded ? "Modified in this chat. Click to reset to saved settings." : "Modified in this chat") : null,
    ...unavailable(profile).map(issue => issue.message),
    props.expanded && profiles().length > 1 ? "Drag or press Alt + ← / → to reorder." : null,
  ].filter(Boolean).join("\n");

  const buttons = new Map<string, HTMLButtonElement>();
  const [drag, setDrag] = createSignal<{
    profile: QueryProfile, x: number, y: number, target: ReturnType<typeof profileDropTarget>,
  } | null>(null);
  const move = (profile: QueryProfile, to: number) => {
    if (applyBlockedReason() != null || to < 0 || to >= profiles().length || profiles()[to].id == profile.id) { return; }
    const source = buttons.get(profile.id);
    void run(async () => {
      await store.general.queryProfiles.move(profile.id, to);
      // A saved collection replaces the button nodes. Keep keyboard focus with the moved profile.
      if (source && !source.isConnected && document.activeElement == document.body) { buttons.get(profile.id)?.focus(); }
    });
  };
  const profileButton = (profile: QueryProfile, index: () => number) => {
    const multiple = () => profiles().length > 1;
    const marker = () => {
      const target = drag()?.target;
      return target?.index == index() ? target : null;
    };
    let cancelDrag: (() => void) | undefined;
    let suppressClick = false;
    onCleanup(() => { cancelDrag?.(); buttons.delete(profile.id); });

    const press = (start: PointerEvent & { currentTarget: HTMLButtonElement }) => {
      if (!start.isPrimary || start.button != 0 || !multiple()) { return; }
      suppressClick = false;
      const source: HTMLButtonElement = start.currentTarget;
      source.setPointerCapture(start.pointerId);
      const events = new AbortController();
      const options = { signal: events.signal };
      const cancel = () => {
        events.abort();
        setDrag(null);
        cancelDrag = undefined;
      };
      cancelDrag = cancel;
      const target = (ev: PointerEvent) => profileDropTarget(
        profiles().map(p => buttons.get(p.id)!.getBoundingClientRect()), index(), ev.clientX, ev.clientY);
      source.addEventListener("pointermove", ev => {
        if (ev.pointerId != start.pointerId) { return; }
        if (!suppressClick && Math.hypot(ev.clientX - start.clientX, ev.clientY - start.clientY) <= MOUSE_MOVE_AMBIGUOUS_PX) { return; }
        // A captured pointer still clicks its source on release, even after Escape or a drop outside.
        suppressClick = true;
        setDrag({ profile, x: ev.clientX, y: ev.clientY, target: target(ev) });
      }, options);
      source.addEventListener("pointerup", ev => {
        if (ev.pointerId != start.pointerId) { return; }
        const drop = suppressClick ? target(ev) : null;
        cancel();
        if (drop) { move(profile, drop.to); }
      }, options);
      source.addEventListener("lostpointercapture", cancel, options);
      source.addEventListener("pointercancel", cancel, options);
      window.addEventListener("blur", cancel, options);
      window.addEventListener("keydown", ev => {
        if (ev.key != "Escape") { return; }
        ev.preventDefault();
        ev.stopPropagation();
        suppressClick = true;
        cancel();
      }, { ...options, capture: true });
    };

    return <button ref={el => { buttons.set(profile.id, el); }} type="button" aria-pressed={isActive(profile)}
      aria-keyshortcuts={multiple() ? "Alt+ArrowLeft Alt+ArrowRight" : undefined}
      disabled={applyBlockedReason() != null} title={title(profile)}
      class={`group/profile relative flex h-8 min-w-0 max-w-full select-none items-center gap-1.5 rounded-control border px-3 focus-visible:outline-2 focus-visible:outline-focus disabled:cursor-default disabled:opacity-50 ` +
        (multiple() ? "touch-none cursor-grab active:cursor-grabbing " : "cursor-pointer ") +
        (isActive(profile) ? "border-control-border bg-control-selected text-black" : "border-chrome-line bg-white hover:bg-control-hover")}
      classList={{ "opacity-40": drag()?.profile == profile }}
      on:pointerdown={press}
      on:keydown={ev => {
        if (!multiple() || !ev.altKey || (ev.key != "ArrowLeft" && ev.key != "ArrowRight")) { return; }
        ev.preventDefault();
        ev.stopPropagation();
        move(profile, index() + (ev.key == "ArrowLeft" ? -1 : 1));
      }}
      onClick={ev => { if (!suppressClick || ev.detail == 0) { apply(profile); } }}>
      <Show when={multiple()}>
        <i class="bi-grip-vertical absolute left-0 hidden text-[11px] text-neutral-500 group-hover/profile:block" aria-hidden="true" />
      </Show>
      <span class="truncate">{profile.name}</span>
      <Show when={multiple() && isDefault(profile)}><span class="shrink-0 text-[11px] text-neutral-600">· Default</span></Show>
      <Show when={isActive(profile) && modified()}>
        <span class="absolute right-1 top-1 h-[6px] w-[6px] rounded-full bg-amber-500" aria-label="modified" />
      </Show>
      <Show when={unavailable(profile).length > 0}>
        <i class="bi-exclamation-triangle shrink-0 text-[11px] text-amber-600" aria-label="unavailable" />
      </Show>
      <Show when={marker()}>{edge =>
        <span class={`absolute inset-y-0 w-[3px] rounded-full bg-focus ${edge().after ? "-right-2" : "-left-2"}`} />
      }</Show>
    </button>;
  };

  const menuRow = (profile: QueryProfile, close: () => void) =>
    <button type="button" role="radio" aria-checked={isActive(profile)} disabled={applyBlockedReason() != null}
      class="flex w-full min-w-0 cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-left text-[13px] hover:bg-control-hover disabled:cursor-default disabled:opacity-50"
      title={title(profile)}
      data-picker-autofocus={isActive(profile) ? true : undefined}
      onClick={() => { apply(profile); close(); }}>
      <i class={`w-3 shrink-0 text-[12px] ${isActive(profile) ? "bi-check-lg" : ""}`} aria-hidden="true" />
      <span class="min-w-0 wrap-anywhere">{profile.name}</span>
      <Show when={profiles().length > 1 && isDefault(profile)}><span class="text-[11px] text-neutral-600">Default</span></Show>
      <Show when={isActive(profile) && modified()}><span class="shrink-0 text-neutral-500">· modified</span></Show>
      <Show when={unavailable(profile).length > 0}>
        <i class="bi-exclamation-triangle ml-auto shrink-0 text-[11px] text-amber-600" aria-label="unavailable" />
      </Show>
    </button>;

  const firstProfile = () => props.expanded == true && collection() != null && profiles().length == 0;
  const actionsLabel = () => firstProfile() ? "Save as new profile" : "Profile actions";
  const open = () => {
    setNaming(firstProfile());
    if (firstProfile()) { props.beforeChange?.(); setNewName(""); }
    void store.general.queryProfiles.refresh();
    void refreshQueryCollections(store);
    void store.general.retrieveChatBackends();
  };

  return <>
    <Show when={props.expanded}>
      <For each={profiles()}>{profileButton}</For>
      <Show when={drag()}>{current => <Portal mount={document.body}>
        <div aria-hidden="true" class={`pointer-events-none fixed max-w-[200px] truncate px-2 py-1 text-[13px] ${DIALOG_SURFACE_CLASS}`}
          style={{ left: `${current().x + 10}px`, top: `${current().y + 12}px`, "z-index": Z_INDEX_GLOBAL_APP_OVERLAY,
            opacity: current().target ? 1 : 0.6 }}>
          {current().profile.name}
        </div>
      </Portal>}</Show>
      <Show when={collection() == null}>
        <span class="text-[13px] text-neutral-500">{store.general.queryProfiles.error() ?? "Loading profiles…"}</span>
      </Show>
    </Show>
    <QueryPickerPopover width={260} ariaLabel={props.expanded ? actionsLabel() : `Profile: ${label()}`}
      title={props.expanded ? actionsLabel() : title(active())} onOpen={open}
      buttonAppearance={props.expanded ? {
        class: "flex h-8 cursor-pointer items-center gap-1 rounded-control px-2 text-[13px] text-neutral-600 hover:bg-control-hover",
      } : {
        class: "flex h-[22px] min-w-0 cursor-pointer items-center gap-1 rounded-control px-1 text-neutral-800 hover:bg-control-hover disabled:cursor-default disabled:opacity-50",
        style: "font-size: 12px; line-height: 18px;",
      }}
      buttonRef={el => { button = el; props.buttonRef?.(el); }} onTabKey={props.onTabKey}
      label={props.expanded ? <Show when={firstProfile()} fallback={<i class="bi-three-dots" aria-hidden="true" />}>
        <i class="bi-plus-lg" aria-hidden="true" />Save as new profile…
      </Show> : <>
        <i class="bi-bookmark shrink-0 text-[11px] text-neutral-600" />
        <span class="truncate font-medium">{label()}</span>
        <Show when={active() != null && modified()}>
          <span class="h-[6px] w-[6px] shrink-0 rounded-full bg-amber-500" aria-label="modified" />
        </Show>
        <Show when={active() != null && unavailable(active()!).length > 0}>
          <i class="bi-exclamation-triangle shrink-0 text-[11px] text-amber-600" />
        </Show>
        <i class="bi-chevron-down shrink-0 text-[10px] text-neutral-500" />
      </>}>
      {close => <>
        <Show when={!props.expanded || store.general.queryProfiles.error() != null}>
          <div class="min-h-0 grow overflow-y-auto p-1">
            <Show when={store.general.queryProfiles.error()}>{error =>
              <div class="px-2 py-1.5 text-[12px] text-red-700">{error()}
                <button type="button" class="ml-2 underline" onClick={() => { void store.general.queryProfiles.refresh(); }}>Retry</button>
              </div>
            }</Show>
            <Show when={collection() == null && store.general.queryProfiles.error() == null}>
              <div class="px-2 py-1.5 text-[12px] text-neutral-500">Loading profiles…</div>
            </Show>
            <Show when={fixedScope() && active()}>
              <div class="wrap-anywhere px-2 pt-1.5 text-[13px] font-medium">
                {label()}<Show when={modified()}><span class="text-neutral-500"> · modified</span></Show>
              </div>
            </Show>
            <Show when={applyBlockedReason()}><div class="px-2 py-1 text-[11px] text-neutral-500">{applyBlockedReason()}</div></Show>
            <Show when={collection() != null && profiles().length == 0}>
              <div class="px-2 py-1.5 text-[12px] text-neutral-500">No saved profiles.</div>
            </Show>
            <Show when={!props.expanded && !fixedScope()}>
              <div role="radiogroup" aria-label="Saved profiles">
                <For each={profiles()}>{profile => menuRow(profile, close)}</For>
              </div>
            </Show>
          </div>
        </Show>
        <Show when={naming()} fallback={
          <div class="shrink-0 border-chrome-line p-1" classList={{ "border-t": !props.expanded }}>
            <Show when={modified() ? active() : null}>{profile => <>
              <Show when={!fixedScope()}>
                <button type="button" class={actionClass}
                  disabled={applyBlockedReason() != null}
                  title={applyBlockedReason() ?? `Use “${profile().name}” as saved, dropping this query's changes`}
                  onClick={() => { apply(profile()); close(); }}>
                  <i class="bi-arrow-counterclockwise w-3 shrink-0 text-neutral-500" aria-hidden="true" />
                  <span class="min-w-0 truncate">Reset to “{profile().name}”</span>
                </button>
              </Show>
              <button type="button" class={actionClass}
                disabled={saveBlockedReason() != null || busy()}
                title={saveBlockedReason() ?? `Save this query's scope, model, tools and privacy mode to “${profile().name}”`}
                onClick={() => saveToActive(close)}>
                <i class="bi-save w-3 shrink-0 text-neutral-500" aria-hidden="true" />
                <span class="min-w-0 truncate">Save changes to “{profile().name}”</span>
              </button>
            </>}</Show>
            <button type="button" class={actionClass}
              disabled={collection() == null || saveBlockedReason() != null || busy()} title={saveBlockedReason() ?? "Save this query's scope, model, tools and privacy mode as a new profile"}
              onClick={() => { props.beforeChange?.(); setNewName(""); setNaming(true); }}>
              <i class="bi-plus-lg w-3 shrink-0 text-neutral-500" aria-hidden="true" />
              <span>Save as new…</span>
            </button>
            <button type="button" class={actionClass}
              disabled={collection() == null || busy()} onClick={() => { close(); setManaging(button?.getBoundingClientRect() ?? null); }}>
              <i class="bi-sliders w-3 shrink-0 text-neutral-500" aria-hidden="true" />
              <span>Manage profiles…</span>
            </button>
          </div>
        }>
          <form class="shrink-0 space-y-2 border-chrome-line px-3 py-2 text-[12px]" classList={{ "border-t": !props.expanded }} onSubmit={ev => saveAsNew(ev, close)}>
            <div class="flex items-center gap-2">
              <input ref={el => queueMicrotask(() => el.focus())} aria-label="New profile name" placeholder="Profile name"
                class={`min-w-0 grow ${DIALOG_INPUT_CLASS}`}
                value={newName()} disabled={busy()} onInput={ev => setNewName(ev.currentTarget.value)}
                onKeyDown={ev => { if (ev.key == "Escape") { ev.preventDefault(); ev.stopPropagation(); setNaming(false); } }} />
              <button type="submit" class={dialogButtonClass()}
                disabled={busy() || profileNameProblem(newName()) != null}>Save</button>
              <button type="button" class={dialogButtonClass()} onClick={() => firstProfile() ? close() : setNaming(false)}>Cancel</button>
            </div>
          </form>
        </Show>
      </>}
    </QueryPickerPopover>
    <Show when={managing() !== false}>
      <QueryProfileManager anchor={managing() || null} onClose={() => { setManaging(false); button?.focus(); }} />
    </Show>
  </>;
}

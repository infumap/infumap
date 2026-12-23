/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { For, Index, Show, createMemo, createSignal, onMount } from "solid-js";
import { canContinueQueryChat, queryChatCapabilities, setQueryChatUsesCapability } from "../../items/chat";
import { getChatRuntime } from "../../items/chat-runtime";
import { queryCapabilitiesEqual, type PrivacyMode } from "../../items/query-configuration";
import { queryConfigurationChangeBlockedReason, updateQueryConfiguration } from "../../items/query-configuration-state";
import { queryPrivacyModeLabel, queryToolLabel } from "../../items/query-configuration-labels";
import { queryConfigurationIssues } from "../../items/query-configuration-availability";
import { useStore } from "../../store/StoreProvider";
import { openPlainTextInNewTab } from "../../util/remoteFile";
import { NewChatSetting } from "./NewChatSetting";
import { ChatTopicPermissions } from "./QueryPrivacy";
import { QueryPickerPopover, type QueryPickerProps } from "./QueryPickerPopover";
import { DIALOG_NOTE_CLASS, DialogHeader, dialogButtonClass } from "../library/dialogStyle";

interface ToolsPickerProps extends QueryPickerProps {
  locked: () => boolean,
  lockedReason: string,
}

interface ToolSource {
  id: string,
  label: string,
  description: string,
  available: boolean,
  reason: string | null,
  tools: Array<Record<string, unknown>>,
  requireApproval: boolean,
  externalRequests: boolean,
  webDownloadsEnabled?: boolean,
}

function toolPolicy(source: ToolSource, privacy: PrivacyMode): { detail: string, notice?: "blocked" | "approval" } {
  if (!source.available) { return { detail: source.reason ?? "Unavailable" }; }
  if (source.id == "infumap_data") { return { detail: "Local · Automatic" }; }
  if (source.id == "infumap_write") {
    if (!source.webDownloadsEnabled) { return { detail: "Local changes run automatically." }; }
    if (privacy == "unrestricted") { return { detail: "Local changes and downloads run automatically." }; }
    const downloads = privacy == "private" ? "Downloads are blocked." : "Downloads require LLM review.";
    return { detail: `Local changes run automatically. ${downloads}` };
  }
  if (source.externalRequests && privacy == "private") {
    return { detail: "External · Blocked in Private mode", notice: "blocked" };
  }
  const scope = source.externalRequests ? "External" : "Trusted";
  const review = source.externalRequests && privacy == "guarded";
  if (source.requireApproval) {
    const action = review ? "LLM review and manual approval" : "Manual approval required";
    return { detail: `${scope} · ${action}`, notice: "approval" };
  }
  return { detail: `${scope} · ${review ? "LLM review" : "Automatic"}` };
}

function toolFunction(tool: Record<string, unknown>): Record<string, unknown> {
  return typeof tool.function == "object" && tool.function != null ? tool.function as Record<string, unknown> : tool;
}
function functionName(tool: Record<string, unknown>): string {
  const fn = toolFunction(tool);
  return typeof fn.name == "string" ? fn.name : "Unnamed function";
}
function functionTitle(tool: Record<string, unknown>): string {
  const fn = toolFunction(tool);
  return typeof fn.title == "string" ? fn.title : functionName(tool);
}
function functionDescription(tool: Record<string, unknown>): string {
  const description = toolFunction(tool).description;
  return typeof description == "string" ? description : "No description provided.";
}

export function QueryToolsPicker(props: ToolsPickerProps) {
  const store = useStore();
  onMount(() => { void store.general.queryProfiles.retrieve(); void store.general.retrieveChatBackends(); });
  const enabled = createMemo(() => new Set(queryChatCapabilities(store, props.queryItem())));
  const privacy = () => getChatRuntime(store, props.queryItem()).configuration.privacyMode;
  const liveChatId = () => {
    const item = props.queryItem();
    return canContinueQueryChat(store, item) ? item.id : null;
  };
  const issues = () => {
    const runtime = getChatRuntime(store, props.queryItem());
    // A saved profile can load before the catalog. Pending checks would flash one warning per tool.
    return queryConfigurationIssues(store, runtime.configuration, [], runtime.transcript.savedSetup)
      .filter(issue => issue.resource == "tools" && issue.status != "checking");
  };
  const ready = () => getChatRuntime(store, props.queryItem()).configurationInitialized || store.general.initialQuerySetup() != null;
  const lockedReason = () => queryConfigurationChangeBlockedReason(store, props.queryItem()) ??
    (props.locked() || props.disabled?.() == true ? props.lockedReason : !ready() ? "Wait for this query's setup to load." : null);
  const locked = () => lockedReason() != null;
  const toolsChanged = () => {
    const runtime = getChatRuntime(store, props.queryItem());
    const saved = runtime.transcript.savedSetup;
    return saved != null && !queryCapabilitiesEqual(runtime.configuration.capabilities, saved.capabilities);
  };
  const sources = createMemo(() => {
    const catalog = store.general.chatBackends();
    const result: ToolSource[] = [{ id: "infumap_data", label: queryToolLabel("infumap_data"),
      description: "Search the selected scope. Also read items you attach and pages you send messages from.",
      available: true, reason: null, tools: catalog?.infumapTools ?? [], requireApproval: false, externalRequests: false },
    { id: "infumap_write", label: queryToolLabel("infumap_write"),
      description: "Add, edit, move and trash items, and manage work and recipes. Covers pages you send messages from, items you attach and pages this chat creates, up to the next page. Search scope alone grants no write access. Never empties the trash.",
      available: true, reason: null, tools: catalog?.infumapWriteTools ?? [],
      requireApproval: false, externalRequests: false, webDownloadsEnabled: catalog?.webDownloadsEnabled }];
    // Profiles store sorted IDs, but the catalog follows server configuration order. Use the same order
    // before and after discovery so a checkbox under the pointer doesn't swap places with another.
    const servers = new Map(catalog?.toolServers?.map(server => [server.id, server]));
    const ids = new Set([...servers.keys(), ...enabled()]);
    for (const source of result) { ids.delete(source.id); }
    for (const id of [...ids].sort()) {
      const server = servers.get(id);
      if (!server) {
        const failed = store.general.chatBackendsError() != null;
        const missing = catalog != null && !failed;
        result.push({ id, label: id, description: missing ? "This saved tool source is not in the current configuration." : "",
          available: false, reason: failed ? "Could not verify this tool source" : missing ? "Not configured" : "Loading tool details…",
          tools: [], requireApproval: false, externalRequests: true });
        continue;
      }
      const names = server.tools.map(functionName);
      const webSearch = names.includes("web_search");
      const webFetch = names.includes("web_fetch");
      const webDescription = webSearch && webFetch ? "Search the public web and read pages."
        : webSearch ? "Search the public web." : webFetch ? "Read web pages from known URLs." : null;
      result.push({ id: server.id, label: server.id,
        description: webDescription != null ? webDescription
          : server.tools.length > 0 ? server.tools.slice(0, 2).map(functionTitle).join(" · ") : "",
        available: server.available, reason: server.unavailableReason ?? null, tools: server.tools,
        requireApproval: server.requireApproval, externalRequests: server.externalRequests });
    }
    return result;
  });
  const [definitionsError, setDefinitionsError] = createSignal<string | null>(null);
  const definitions = () => sources().filter(source => source.tools.length > 0);
  const openDefinitions = async () => {
    setDefinitionsError(null);
    try {
      const tools = Object.fromEntries(definitions().map(source => [source.id, source.tools]));
      await openPlainTextInNewTab(async () => JSON.stringify(tools, null, 2));
    } catch (error) {
      setDefinitionsError(error instanceof Error ? error.message : "Could not open tool definitions.");
    }
  };
  const selected = () => sources().filter(source => enabled().has(source.id));
  const summary = () => !ready() ? store.general.queryProfiles.error() == null && store.general.chatBackendsError() == null ? "Loading…" : "Unavailable" : selected().length == 0 ? "No tools" : selected().map(source => source.label).join(" + ");
  /** Two or more sources are counted, with the names in the tooltip; one is still named, so swapping it shows. */
  const label = () => props.compact && ready() && selected().length > 1 ? `${selected().length} tools` : summary();
  const title = () => [`Tools: ${summary()}`, `Privacy: ${queryPrivacyModeLabel(privacy())}`,
    ...issues().map(issue => issue.message), lockedReason(), props.note?.()].filter(Boolean).join("\n");

  const urlImportsEnabled = () => store.general.chatBackends()?.webDownloadsEnabled;
  const externalRequests = () => urlImportsEnabled()
    ? "external tool calls and URL imports via infumap_import" : "external tool calls";
  const privacyOptions = [
    {
      value: "private",
      get description() {
        return "Use trusted models and tools only." + (urlImportsEnabled() ? " Block URL imports via infumap_import." : "");
      },
    },
    {
      value: "guarded",
      get description() {
        return `An LLM reviews ${externalRequests()}, asking for your approval when uncertain. External models are blocked.`;
      },
    },
    {
      value: "unrestricted",
      get description() {
        return `Allow external models. Skip privacy review for ${externalRequests()}. Tools may still require approval.`;
      },
    },
  ] as const;
  const PrivacyRadio = (input: { option: typeof privacyOptions[number] }) => (
    <input type="radio" name={`privacy-mode-${props.queryItem().id}`} class="accent-neutral-700" classList={{ "mt-1": !props.expanded }}
      checked={privacy() == input.option.value} disabled={locked()} onChange={() => {
        if (locked()) { return; }
        props.beforeChange?.();
        updateQueryConfiguration(store, props.queryItem(), { privacyMode: input.option.value });
      }} />
  );
  const ToolCheckbox = (input: { source: ToolSource, inline?: boolean, description?: string }) => (
    <input type="checkbox" data-picker-autofocus={input.source.id == "infumap_data" ? true : undefined} class="shrink-0 accent-neutral-700"
      classList={{ "mt-1": !input.inline }} checked={enabled().has(input.source.id)}
      disabled={locked() || (!input.source.available && !enabled().has(input.source.id))}
      aria-label={`Enable ${input.source.label}`} aria-description={input.description}
      onChange={ev => {
        if (locked()) { return; }
        const isEnabled = ev.currentTarget.checked;
        props.beforeChange?.();
        setQueryChatUsesCapability(store, props.queryItem(), input.source.id, isEnabled);
      }} />
  );

  const picker = <QueryPickerPopover buttonRef={props.buttonRef} onTabKey={props.onTabKey} compact={props.compact}
    fillWorkspace={!props.compact} buttonClass="max-w-[240px] shrink-[2] cursor-pointer" ariaLabel="Choose tools" title={title()}
    buttonAppearance={props.expanded ? {
      class: "flex cursor-pointer items-center gap-1 rounded-control px-2 py-1 text-[13px] text-neutral-600 hover:bg-control-hover",
    } : undefined}
    label={props.expanded ? <><i class="bi-info-circle text-[12px]" />Details</> : <><i class="bi-tools shrink-0 text-[11px]" /><span class="min-w-0 truncate">{label()}</span>
      <Show when={ready() && issues().length > 0}>
        <i class="bi-exclamation-triangle shrink-0 text-[11px] text-amber-600" />
      </Show></>}
    onOpen={() => { setDefinitionsError(null); void store.general.queryProfiles.refresh(); void store.general.refreshChatBackends(); }}>
    {close => <>
      <DialogHeader title="Tools" onClose={props.compact ? undefined : close} action={
        <button type="button" class={dialogButtonClass()} disabled={definitions().length == 0}
          title="Open all tool definitions as plain text in a new tab" onClick={openDefinitions}>
          Open definitions as text <i class="bi-box-arrow-up-right ml-1" aria-hidden="true" />
        </button>
      }>
        <Show when={definitionsError()}><div role="alert" class="mt-1 text-[12px] text-red-700">{definitionsError()}</div></Show>
        <Show when={props.note?.()}><div class={`mt-1 ${DIALOG_NOTE_CLASS}`}>{props.note?.()}</div></Show>
        <Show when={lockedReason()}><div class={`mt-1 ${DIALOG_NOTE_CLASS}`}>{lockedReason()}</div></Show>
        <Show when={toolsChanged()}>
          <div class={`mt-1 ${DIALOG_NOTE_CLASS}`}>Changing tools may slow the next response while the model reprocesses the conversation.</div>
        </Show>
        <For each={issues()}>{issue => <div role="status" class="mt-1 text-[11px] text-amber-700">{issue.message}</div>}</For>
      </DialogHeader>
      <div class="min-h-0 grow overflow-y-auto overscroll-contain py-1">
        <Show when={!props.expanded}>
          <fieldset class="border-b border-chrome-line px-3 py-2" disabled={locked()}>
            <legend class="px-0 pt-2 text-[12px] font-medium text-neutral-600">Privacy</legend>
            <For each={privacyOptions}>{option => <label class="flex cursor-pointer items-start gap-2 py-1 text-[13px]">
              <PrivacyRadio option={option} />
              <div><div>{queryPrivacyModeLabel(option.value)}</div><div class="text-[11px] text-neutral-500">{option.description}</div></div>
            </label>}</For>
          </fieldset>
        </Show>
        <Show when={liveChatId()} keyed>{id => <ChatTopicPermissions chatId={id} />}</Show>
        <Show when={store.general.queryProfiles.error()}><div class="px-3 py-1 text-[12px] text-red-700">{store.general.queryProfiles.error()}</div></Show>
        <Show when={store.general.chatBackendsError()}><div class="px-3 py-1 text-[12px] text-red-700">{store.general.chatBackendsError()}</div></Show>
        <Show when={store.general.chatBackends() == null && store.general.chatBackendsError() == null}>
          <div class="px-3 py-1 text-[12px] text-neutral-500">Loading tool sources…</div>
        </Show>
        <For each={sources()}>{source => <div class="border-b border-chrome-line px-3 py-2 last:border-b-0">
          <label class="flex items-start gap-2 text-[13px]">
            <ToolCheckbox source={source} />
            <div class="min-w-0 grow">
              <div class="flex items-center gap-1.5"><i class={source.id == "infumap_data" ? "bi-database shrink-0 text-[12px]" : source.id == "infumap_write" ? "bi-database-add shrink-0 text-[12px]" : "bi-tools shrink-0 text-[12px]"} /><span class="min-w-0 break-words">{source.label}</span></div>
              <Show when={source.description != ""}><div class="text-[11px] text-neutral-500">{source.description}</div></Show>
              <div class="mt-0.5 text-[12px]" classList={{ "text-neutral-700": source.available, "text-amber-700": !source.available }}>
                {!source.available && store.general.chatBackendsRefreshing()
                  ? "Checking availability…" : toolPolicy(source, privacy()).detail}
              </div>
            </div>
          </label>
          <Show when={source.tools.length > 0}>
            <details class="ml-5 mt-1 text-[11px] text-neutral-500">
              <summary class="cursor-pointer">Functions ({source.tools.length})</summary>
              <For each={source.tools}>{tool => <div class="mt-2 rounded border border-neutral-200 p-2">
                <div class="font-medium text-neutral-700">{functionTitle(tool)}</div>
                <div class="mt-0.5 whitespace-pre-wrap break-words">{functionDescription(tool)}</div>
                <details class="mt-1">
                  <summary class="cursor-pointer">Raw schema: {functionName(tool)}</summary>
                  <pre class="mt-1 whitespace-pre-wrap wrap-anywhere text-[10px] leading-4 select-text">{JSON.stringify(tool, null, 2)}</pre>
                </details>
              </div>}</For>
            </details>
          </Show>
        </div>}</For>
      </div>
    </>}
  </QueryPickerPopover>;

  if (!props.expanded) { return picker; }
  return <>
    <NewChatSetting label="Tools">
      <Index each={sources()}>{source => {
        const policy = createMemo(() => toolPolicy(source(), privacy()));
        return <label class="flex min-w-0 cursor-pointer select-none items-center gap-2 py-1 has-disabled:cursor-default has-disabled:text-neutral-400"
          title={[source().description, policy().detail].filter(Boolean).join("\n")}>
          <ToolCheckbox inline source={source()} description={policy().detail} />
          <span class="truncate">{source().label}</span>
          <Show when={policy().notice == "blocked"}>
            <i class="bi-slash-circle mr-1 shrink-0 text-[12px] text-red-800/70" aria-hidden="true" />
          </Show>
          <Show when={policy().notice == "approval"}>
            <span class="shrink-0 text-[12px] text-neutral-500">Approval required</span>
          </Show>
        </label>;
      }}</Index>
      {picker}
      <For each={issues()}>{issue => <div role="status" class="w-full text-[12px] text-amber-700">{issue.message}</div>}</For>
    </NewChatSetting>
    <NewChatSetting label="Privacy">
      <For each={privacyOptions}>{option =>
        <label class="flex cursor-pointer select-none items-center gap-2 py-1 has-disabled:cursor-default has-disabled:opacity-50" title={option.description}>
          <PrivacyRadio option={option} />
          {queryPrivacyModeLabel(option.value)}
        </label>
      }</For>
      <div class="w-full text-[13px] text-neutral-500">{privacyOptions.find(option => option.value == privacy())?.description}</div>
    </NewChatSetting>
  </>;
}

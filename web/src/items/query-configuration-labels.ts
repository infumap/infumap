/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import type { StoreContextModel } from "../store/StoreProvider";
import type { ChatModelSelection, PrivacyMode } from "./query-configuration";

/** Display order of reasoning efforts; unknown values sort last. */
export const REASONING_EFFORTS = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

export function reasoningEffortLabel(effort: string): string {
  return effort == "none" ? "Off" : effort == "xhigh" ? "X-High" : effort[0]?.toUpperCase() + effort.slice(1);
}

/** OpenRouter names models "Vendor: Model"; the vendor is noise in a compact label. */
export function shortModelName(name: string): string {
  return name.includes(": ") ? name.substring(name.indexOf(": ") + 2) : name;
}

/** The configured provider ID, also used as its display label. */
export function queryProviderLabel(store: StoreContextModel, backend: string): string {
  return store.general.chatBackends()?.backends.find(provider => provider.id == backend)?.label
    ?? backend;
}

/**
 * Backend ID and model display name, followed by its reasoning effort when one is set.
 */
export function queryModelLabel(store: StoreContextModel, selection: ChatModelSelection | null, short: boolean = false): string {
  if (selection == null) { return "No model"; }
  const effort = selection.reasoningEffort == null ? "" : ` · ${reasoningEffortLabel(selection.reasoningEffort)}`;
  if (selection.model == null) { return queryProviderLabel(store, selection.backend) + effort; }
  const provider = store.general.chatBackends()?.backends.find(provider => provider.id == selection.backend);
  const name = provider?.models.find(model => model.id == selection.model)?.name ?? selection.model;
  return `${selection.backend}: ${short ? shortModelName(name) : name}${effort}`;
}

/** The model's short name without its backend, for narrow places such as the chat panel. The tooltip names both. */
export function queryModelCompactLabel(store: StoreContextModel, selection: ChatModelSelection | null): string {
  if (selection == null || selection.model == null) { return queryModelLabel(store, selection); }
  const effort = selection.reasoningEffort == null ? "" : ` · ${reasoningEffortLabel(selection.reasoningEffort)}`;
  const provider = store.general.chatBackends()?.backends.find(provider => provider.id == selection.backend);
  return shortModelName(provider?.models.find(model => model.id == selection.model)?.name ?? selection.model) + effort;
}

/** The full backend and model label for tooltips and summaries. */
export function queryModelRouteLabel(store: StoreContextModel, selection: ChatModelSelection | null): string {
  return queryModelLabel(store, selection);
}

export function queryToolLabel(capability: string): string {
  return capability == "infumap_data" ? "Infumap" : capability == "infumap_write" ? "Write to Infumap" : capability;
}

export function queryToolsLabel(capabilities: Array<string>): string {
  // Infumap, then writing to it, first; configured sources in their stored order.
  const rank = (capability: string) => capability == "infumap_data" ? 2 : capability == "infumap_write" ? 1 : 0;
  const ordered = [...capabilities].sort((a, b) => rank(b) - rank(a));
  return ordered.length == 0 ? "No tools" : ordered.map(queryToolLabel).join(" + ");
}

export function queryPrivacyModeLabel(mode: PrivacyMode): string {
  return { private: "Private", guarded: "Guarded", unrestricted: "Unrestricted" }[mode];
}


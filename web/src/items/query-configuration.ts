/*
  Copyright (C) The Infumap Authors
  SPDX-License-Identifier: AGPL-3.0-or-later
*/

import { generationEqual, type GenerationSettings } from "./generation";
import type { Uid } from "../util/uid";

/** Stable ID of a configured chat_providers entry. */
export type ChatBackendId = string;

export type PrivacyMode = "private" | "guarded" | "unrestricted";

/** An explicit provider and model. Chat requires a model ID; null effort uses its default. */
export interface ChatModelSelection {
  backend: ChatBackendId,
  model: string | null,
  reasoningEffort: string | null,
  serverDefaultEffort?: boolean,
  generation?: GenerationSettings,
}

/**
 * What Infumap retrieval covers. The inversion belongs to the reference, not the collection, so the same collection
 * can limit one query and be hidden from another. `unavailable` is what a scope page id saved before collections
 * became: it covers nothing until another scope is chosen.
 */
export type ScopeRef =
  | { kind: "everything" }
  | { kind: "collection", id: Uid }
  | { kind: "everythingExcept", id: Uid }
  | { kind: "unavailable" };

export const EVERYTHING_SCOPE: ScopeRef = { kind: "everything" };

/** The collection a reference names, if any. */
export function scopeRefCollectionId(scope: ScopeRef): Uid | null {
  return scope.kind == "collection" || scope.kind == "everythingExcept" ? scope.id : null;
}

export function scopeRefsEqual(left: ScopeRef, right: ScopeRef): boolean {
  return left.kind == right.kind && scopeRefCollectionId(left) == scopeRefCollectionId(right);
}

/** A value read from storage the server never checked. Anything unrecognised is unavailable, never everything. */
export function parseScopeRef(value: unknown): ScopeRef {
  if (value != null && typeof value == "object") {
    const raw = value as { kind?: unknown, id?: unknown };
    if (raw.kind == "everything") { return EVERYTHING_SCOPE; }
    if (raw.kind == "collection" && typeof raw.id == "string") { return { kind: "collection", id: raw.id }; }
    if (raw.kind == "everythingExcept" && typeof raw.id == "string") { return { kind: "everythingExcept", id: raw.id }; }
  }
  return { kind: "unavailable" };
}

/** Resources used by a query. Execution mode is separate from this configuration. */
export interface QueryConfiguration {
  /** This limits retrieval, not attachments or existing chat context. */
  scope: ScopeRef,
  /** Null means no model has been selected, for example before the catalog loads or in Search. */
  model: ChatModelSelection | null,
  /** Capability IDs: "infumap_data", "infumap_write" (only with infumap_data) and configured MCP server IDs. Order has no meaning. */
  capabilities: Array<string>,
  privacyMode: PrivacyMode,
}

/** A turn keeps the profile's identity even if the saved profile is renamed or deleted. */
export interface AppliedProfile {
  id: Uid,
  name: string,
}

export interface QueryProfile extends AppliedProfile {
  configuration: QueryConfiguration,
}

export function appliedProfileRef(profile: AppliedProfile | null): AppliedProfile | null {
  return profile == null ? null : { id: profile.id, name: profile.name };
}

export interface QueryModelFavorite {
  backend: ChatBackendId,
  model: string | null,
}

export interface QueryProfileCollection {
  /** Incremented by every change, so a response older than the held collection can be ignored. */
  revision: number,
  /** All profiles in their user-selected order. */
  profiles: Array<QueryProfile>,
  preferences: {
    /**
     * No longer read or set: new queries start with the first profile. It stays because it is part of the saved
     * preferences.
     */
    /**
     * Profiles once shown as one-click chips above the query input. The chips were replaced by a single profile
     * picker, so nothing reads or sets this now; it stays because it is part of the saved preferences.
     */
    pinnedProfileIds: Array<Uid>,
    modelFavorites: Array<QueryModelFavorite>,
  },
}

/** Each mutation states one intent and applies to the saved collection as it is when it arrives. */
export type QueryProfileOperation =
  | { operation: "list" }
  | { operation: "create", name: string, configuration: QueryConfiguration }
  | { operation: "rename", id: Uid, name: string }
  | { operation: "setConfiguration", id: Uid, configuration: QueryConfiguration }
  | { operation: "duplicate", id: Uid }
  | { operation: "delete", id: Uid }
  | { operation: "move", id: Uid, toIndex: number }
  | { operation: "setPinned", id: Uid, pinned: boolean }
  | { operation: "setModelFavorite", backend: ChatBackendId, model: string | null, favorite: boolean };

export interface QueryProfilesResponse {
  userId: Uid,
  collection: QueryProfileCollection,
  /** A rejected mutation leaves the collection unchanged. */
  error: string | null,
  /** The created, changed or duplicated profile, when applicable. */
  profileId: Uid | null,
}

/** What a new query starts with: the default profile, or without one the server's current default configuration. */
export interface InitialQuerySetup {
  configuration: QueryConfiguration,
  profile: AppliedProfile | null,
}

export function cloneQueryProfileCollection(collection: QueryProfileCollection): QueryProfileCollection {
  return {
    revision: collection.revision,
    profiles: collection.profiles.map(snapshotQueryProfile),
    preferences: {
      pinnedProfileIds: [...collection.preferences.pinnedProfileIds],
      modelFavorites: collection.preferences.modelFavorites.map(favorite => ({ ...favorite })),
    },
  };
}

/** The first message fixes the scope. The latest accepted tool selection identifies the saved schemas. */
export interface QueryChatSavedSetup {
  scope: ScopeRef,
  scopeItemIds: Array<Uid>,
  capabilities: Array<string>,
}

/** The settings and profile captured when the user submits a turn. */
export interface QueryChatSettings {
  configuration: QueryConfiguration,
  /**
   * Items chosen in the chat, each covering itself and its descendants. When there are any, they limit Infumap tools
   * in place of `configuration.scope`, which stays selected for when they are removed. Not part of the
   * configuration, so profiles never carry them. The server omits an empty list.
   */
  /** Previous item limit retained until the user chooses a collection. */
  scopeItemIds?: Array<Uid>,
  appliedProfile: AppliedProfile | null,
}

/** A value copy, so conversation settings never share mutable objects with a saved profile. */
export function cloneQueryConfiguration(configuration: QueryConfiguration): QueryConfiguration {
  const model = configuration.model == null ? null : { ...configuration.model };
  if (model?.generation) {
    model.generation = { ...model.generation };
    if (model.generation.stop) { model.generation.stop = [...model.generation.stop]; }
  }
  return {
    scope: { ...configuration.scope },
    model,
    capabilities: [...new Set(configuration.capabilities)],
    privacyMode: configuration.privacyMode,
  };
}

/** Copy a saved profile, including its editable configuration. */
export function snapshotQueryProfile(profile: QueryProfile): QueryProfile {
  return {
    id: profile.id,
    name: profile.name,
    configuration: cloneQueryConfiguration(profile.configuration),
  };
}

/** Capability order and duplicate entries cannot make an otherwise identical setup appear modified. */
export function queryConfigurationsEqual(left: QueryConfiguration, right: QueryConfiguration): boolean {
  if (!scopeRefsEqual(left.scope, right.scope)) { return false; }
  if (left.privacyMode != right.privacyMode) { return false; }
  if (left.model == null || right.model == null) {
    if (left.model !== right.model) { return false; }
  } else if (left.model.backend != right.model.backend || left.model.model != right.model.model ||
    left.model.reasoningEffort != right.model.reasoningEffort ||
    !!left.model.serverDefaultEffort != !!right.model.serverDefaultEffort ||
    !generationEqual(left.model.generation, right.model.generation)) {
    return false;
  }
  return queryCapabilitiesEqual(left.capabilities, right.capabilities);
}

export function queryCapabilitiesEqual(left: string[], right: string[]): boolean {
  const leftCapabilities = new Set(left);
  const rightCapabilities = new Set(right);
  return leftCapabilities.size == rightCapabilities.size &&
    [...leftCapabilities].every(capability => rightCapabilities.has(capability));
}

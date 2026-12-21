// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Shared resource configuration for query profiles, requests and transcript turns.
//! Search/chat mode is deliberately stored separately.
//!
//! These types are persisted in two places with different compatibility rules. Profiles are in the
//! user log: changes requiring record conversion need a new user log version and a migration.
//! Transcript turns embed these types in `.chat` files: a required-field or semantic change needs a
//! new transcript format version that still reads the old ones. Optional fields can default when
//! absent (see `TRANSCRIPT_FORMAT_VERSION`).

use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_CAPABILITIES: usize = 64;
pub const MAX_PROFILE_NAME_BYTES: usize = 120;
/// The most items a chat can be limited to.
pub const MAX_SCOPE_ITEMS: usize = 32;
pub const MAX_CHAT_TOPICS: usize = 8;
pub const MAX_TOPIC_BYTES: usize = 128;

/// Non-blank, at most `max_len` bytes, and free of control characters.
pub fn validate_text(text: &str, field: &str, max_len: usize) -> InfuResult<()> {
  if text.trim().is_empty() || text.len() > max_len || text.chars().any(char::is_control) {
    return Err(format!("Invalid {field}.").into());
  }
  Ok(())
}

/// What retrieval covers, as saved wherever a choice of scope is remembered.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScopeRef {
  /// The default search universe: the home page tree and query chats.
  Everything,
  /// A collection's members and their children recursively. Attachments require explicit membership.
  Collection { id: Uid },
  /// Hide the members and all their children and attachments recursively.
  EverythingExcept { id: Uid },
  /// What a bare scope page id saved before collections becomes. Covers nothing. It is deliberately not read as a
  /// collection with the same id: flagging an old scope page that had an Exclude container would otherwise silently
  /// widen everything still pointing at it.
  Unavailable,
}

mod generation;
pub(crate) use generation::{GenerationParameter, GenerationSettings, validate_generation};

/// An explicit provider ID and model. Chat requires a model ID; null effort uses its default.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatModelSelection {
  pub backend: String,
  #[serde(deserialize_with = "Option::deserialize")]
  pub model: Option<String>,
  #[serde(deserialize_with = "Option::deserialize")]
  pub reasoning_effort: Option<String>,
  /// Explicitly inherit the server setting even when Infumap has a chat default.
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  pub server_default_effort: bool,
  #[serde(default, skip_serializing_if = "GenerationSettings::is_empty")]
  pub(crate) generation: GenerationSettings,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueryConfiguration {
  /// What Infumap retrieval covers. It limits retrieval, not existing context or attachments.
  pub scope: ScopeRef,
  /// None means no model selected. Chat execution requires a selection.
  #[serde(deserialize_with = "Option::deserialize")]
  pub model: Option<ChatModelSelection>,
  /// Capability IDs: infumap_data and configured MCP server IDs. Order has no meaning.
  pub capabilities: Vec<String>,
  pub privacy_mode: PrivacyMode,
}

pub use infusdk::item::work::PrivacyMode;

/// Only versioned storage readers accept the retired approval modes.
pub(crate) fn upgrade_privacy_mode(configuration: &mut Value) -> InfuResult<()> {
  let fields = configuration.as_object_mut().ok_or("Invalid query configuration.")?;
  match fields.remove("toolApproval").as_ref().and_then(Value::as_str) {
    Some("automatic" | "always_ask") if !fields.contains_key("privacyMode") => {
      fields.insert("privacyMode".to_owned(), serde_json::to_value(PrivacyMode::Guarded)?);
      Ok(())
    }
    _ => Err("Invalid legacy tool approval policy.".into()),
  }
}

/// Used only by versioned readers/migrations. Current requests and stored records require the field.
pub(crate) fn upgrade_legacy_configuration(configuration: &mut Value) -> InfuResult<()> {
  configuration
    .as_object_mut()
    .ok_or("Legacy query configuration must be an object.")?
    .entry("toolApproval")
    .or_insert_with(|| Value::String("always_ask".to_owned()));
  Ok(())
}

/// Replaces a configuration's bare `scopeId`, saved before collections, with a `scope`. A scope page id becomes
/// `unavailable`, never a collection with the same id (see `ScopeRef::Unavailable`). A configuration that already
/// has a `scope` is left alone, so this can be applied to records of any age.
pub(crate) fn upgrade_legacy_scope(configuration: &mut Value) -> InfuResult<()> {
  let configuration = configuration.as_object_mut().ok_or("Legacy query configuration must be an object.")?;
  let Some(scope_id) = configuration.remove("scopeId") else {
    return Ok(());
  };
  let scope = if scope_id.is_null() { ScopeRef::Everything } else { ScopeRef::Unavailable };
  configuration.entry("scope").or_insert(serde_json::to_value(scope)?);
  Ok(())
}

/// The Infumap tools: finding and reading items.
pub const CAPABILITY_INFUMAP_DATA: &str = "infumap_data";
/// Adding items, an experiment. Only alongside `CAPABILITY_INFUMAP_DATA`: the model places items by reading first.
pub const CAPABILITY_INFUMAP_WRITE: &str = "infumap_write";

impl QueryConfiguration {
  /// Validates the format of every field and sorts and deduplicates capabilities. Used wherever a
  /// configuration arrives from a client: profile writes, chat requests and search.
  pub fn normalize(&mut self) -> InfuResult<()> {
    if let ScopeRef::Collection { id } | ScopeRef::EverythingExcept { id } = &self.scope
      && !is_uid(id)
    {
      return Err("Invalid collection ID.".into());
    }
    if let Some(model) = &self.model {
      validate_generation(model)?;
      validate_text(&model.backend, "model provider", 256)?;
      if let Some(id) = &model.model {
        validate_text(id, "model ID", 512)?;
      }
      if let Some(effort) = &model.reasoning_effort {
        validate_text(effort, "reasoning effort", 64)?;
      }
    }
    for capability in &self.capabilities {
      validate_text(capability, "capability ID", 128)?;
    }
    self.capabilities.sort();
    self.capabilities.dedup();
    if !self.capabilities.iter().any(|capability| capability == CAPABILITY_INFUMAP_DATA) {
      self.capabilities.retain(|capability| capability != CAPABILITY_INFUMAP_WRITE);
    }
    if self.capabilities.len() > MAX_CAPABILITIES {
      return Err("Too many capabilities.".into());
    }
    // Availability is deliberately not checked: a removed collection, model or tool remains repairable.
    Ok(())
  }
}

pub(crate) fn normalize_profile_identity(id: &Uid, name: &mut String) -> InfuResult<()> {
  if !is_uid(id) {
    return Err("Invalid profile ID.".into());
  }
  *name = name.trim().to_owned();
  validate_text(name, "profile name", MAX_PROFILE_NAME_BYTES)
}

/// A saved setup. Pinning and ordering are account preferences.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QueryProfile {
  pub id: Uid,
  pub name: String,
  pub configuration: QueryConfiguration,
}

impl QueryProfile {
  /// Validates the ID and configuration, and trims and validates the name.
  pub fn normalize(&mut self) -> InfuResult<()> {
    normalize_profile_identity(&self.id, &mut self.name)?;
    self.configuration.normalize()
  }
}

/// A model/provider favorite; reasoning effort remains part of the query configuration.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueryModelFavorite {
  pub backend: String,
  #[serde(deserialize_with = "Option::deserialize")]
  pub model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueryProfilePreferences {
  /// Profiles shown as one-click shortcuts, kept in profile order.
  pub pinned_profile_ids: Vec<Uid>,
  pub model_favorites: Vec<QueryModelFavorite>,
}

/// One account's ordered profiles and preferences, updated atomically.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QueryProfileCollection {
  /// Incremented by every change, so clients can ignore responses older than what they hold.
  pub revision: u64,
  pub profiles: Vec<QueryProfile>,
  pub preferences: QueryProfilePreferences,
}

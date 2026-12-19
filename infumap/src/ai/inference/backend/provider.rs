// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Configured providers speaking the OpenAI Chat Completions protocol.

use config::Config;
use infusdk::util::infu::{InfuError, InfuResult};
use serde::Deserialize;

use crate::config::CONFIG_CHAT_PROVIDERS;

/// Protocol extensions and message formatting, independent of a provider's identity.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatAdapter {
  // Historical transcript records use "openai". Provider settings accept only
  // the canonical names returned by name().
  #[default]
  #[serde(alias = "openai")]
  OpenaiCompatible,
  Openrouter,
  LlamaCpp,
  Omlx,
  Dwarfstar4,
}

impl ChatAdapter {
  // The GPU gateway has always used llama.cpp message formatting with either upstream.
  pub fn uses_llama_messages(self) -> bool {
    matches!(self, Self::LlamaCpp | Self::Dwarfstar4)
  }

  pub fn uses_thinking_template(self) -> bool {
    matches!(self, Self::LlamaCpp | Self::Omlx | Self::Dwarfstar4)
  }

  pub fn name(self) -> &'static str {
    match self {
      Self::OpenaiCompatible => "openai_compatible",
      Self::Openrouter => "openrouter",
      Self::LlamaCpp => "llama_cpp",
      Self::Omlx => "omlx",
      Self::Dwarfstar4 => "dwarfstar4",
    }
  }
}

/// Credentials stay on the server and are deliberately excluded from Debug and serialization.
#[derive(Clone)]
pub struct ChatProvider {
  /// Only the built-in gateway reports the protocol of its current upstream.
  pub(super) builtin_gpu_tools: bool,
  pub id: String,
  pub trusted: bool,
  pub base_url: reqwest::Url,
  pub api_key: Option<String>,
  pub adapter: ChatAdapter,
  /// None discovers the catalog; Some exposes only this request model ID without discovery.
  pub model_name: Option<String>,
}

impl ChatProvider {
  pub fn api_url(&self, path: &str) -> InfuResult<reqwest::Url> {
    self.base_url.join(path).map_err(|_| format!("Could not build an endpoint for provider '{}'.", self.id).into())
  }
}

/// File and native editor representation. Keep the raw adapter until the ID
/// is known so an invalid entry can be identified in a list of providers.
#[derive(Clone, Deserialize, serde::Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProviderSettings {
  pub id: String,
  pub url: String,
  #[serde(default)]
  pub trusted: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub api_key: Option<String>,
  pub adapter: Option<String>,
  #[serde(default = "default_discovery")]
  pub discover_models: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub model_name: Option<String>,
}

fn default_discovery() -> bool {
  true
}

impl ProviderSettings {
  pub(crate) fn configured_adapter(&self) -> InfuResult<ChatAdapter> {
    use ChatAdapter::*;
    let adapters = [OpenaiCompatible, Openrouter, LlamaCpp, Omlx, Dwarfstar4];
    let name = self.adapter.as_deref().unwrap_or_default();
    if name == "openai" {
      return Err(
        format!("Chat provider '{}' uses the removed adapter 'openai'. Use 'openai_compatible' instead.", self.id)
          .into(),
      );
    }
    adapters.into_iter().find(|adapter| adapter.name() == name).ok_or_else(|| {
      let choices = adapters.map(ChatAdapter::name).join(", ");
      format!("Chat provider '{}' requires an explicit adapter. Choose one of {choices}.", self.id).into()
    })
  }
}

fn parse_provider(entry: ProviderSettings) -> InfuResult<ChatProvider> {
  let id = entry.id.trim().to_owned();
  if id.is_empty()
    || id.len() > 64
    || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
  {
    return Err("Chat provider id must contain 1 to 64 ASCII letters, digits, dots, underscores or hyphens.".into());
  }
  let adapter = entry.configured_adapter()?;
  let mut base_url =
    reqwest::Url::parse(entry.url.trim()).map_err(|_| format!("Invalid URL for chat provider '{id}'."))?;
  if !matches!(base_url.scheme(), "http" | "https")
    || base_url.host_str().is_none()
    || !base_url.username().is_empty()
    || base_url.password().is_some()
    || base_url.query().is_some()
    || base_url.fragment().is_some()
  {
    return Err(
      format!("Chat provider '{id}' needs an HTTP(S) API base URL without credentials, query or fragment.").into(),
    );
  }
  // Accept a full completion endpoint too; all API paths resolve relative to the same base.
  let path = base_url.path().trim_end_matches('/');
  let path = path.strip_suffix("/chat/completions").unwrap_or(path);
  let path = format!("{}/", path.trim_end_matches('/'));
  base_url.set_path(&path);
  let api_key = entry.api_key.map(|key| key.trim().to_owned()).filter(|key| !key.is_empty());
  if let Some(key) = &api_key {
    reqwest::header::HeaderValue::from_str(&format!("Bearer {key}"))
      .map_err(|_| format!("Invalid API key header for chat provider '{id}'."))?;
  }
  if adapter == ChatAdapter::Openrouter && (!entry.discover_models || entry.model_name.is_some()) {
    return Err(format!("OpenRouter provider '{id}' requires model discovery and does not accept model_name.").into());
  }
  let model_name = if entry.discover_models {
    if entry.model_name.is_some() {
      return Err(format!("Chat provider '{id}' model_name requires discover_models = false.").into());
    }
    None
  } else {
    let name = entry.model_name.unwrap_or_else(|| "default".to_owned()).trim().to_owned();
    crate::query_configuration::validate_text(&name, "chat provider model_name", 512)?;
    Some(name)
  };
  Ok(ChatProvider { builtin_gpu_tools: false, id, trusted: entry.trusted, base_url, api_key, adapter, model_name })
}

// Name unknown fields so they can be removed. Other deserialization errors
// can quote provider values, including credentials, in the settings UI or log.
fn provider_settings_error(error: impl std::fmt::Display) -> InfuError {
  let message = error.to_string();
  if message.starts_with("unknown field ") {
    return format!("Invalid {CONFIG_CHAT_PROVIDERS}: {message}").into();
  }
  format!("{CONFIG_CHAT_PROVIDERS} must be a valid provider array or JSON string.").into()
}

/// Read the same provider list for the server and the native settings editor.
pub(crate) fn read_provider_entries(config: &Config) -> InfuResult<Vec<ProviderSettings>> {
  match config.get::<Vec<ProviderSettings>>(CONFIG_CHAT_PROVIDERS) {
    Ok(entries) => Ok(entries),
    Err(error) => match config.get_string(CONFIG_CHAT_PROVIDERS) {
      Ok(raw) if raw.trim().is_empty() => Ok(Vec::new()),
      Ok(raw) => serde_json::from_str(&raw).map_err(provider_settings_error),
      Err(config::ConfigError::NotFound(_)) => Ok(Vec::new()),
      Err(_) => Err(provider_settings_error(error)),
    },
  }
}

pub fn chat_providers_from_config(config: &Config) -> InfuResult<Vec<ChatProvider>> {
  read_provider_entries(config)?.into_iter().map(parse_provider).collect()
}

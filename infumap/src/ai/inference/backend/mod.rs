// Copyright (C) The Infumap Authors
// This file is part of Infumap.
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as
// published by the Free Software Foundation, either version 3 of the
// License, or (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! Provider resolution for the shared OpenAI Chat Completions transport.

use crate::query_configuration::{GenerationSettings, PrivacyMode, validate_generation};
use config::Config;
use infusdk::util::infu::InfuResult;
use log::warn;
use serde::Serialize;
use std::time::Duration;

mod catalog;
mod generation;
mod provider;
use super::mcp::{self, ChatToolServerInfo};
use crate::ai::gpu_tools::{GPU_TOOL_CHAT, resolve_configured_gpu_tool_url};
use catalog::model_catalog;
pub use provider::{ChatAdapter, ChatProvider, chat_providers_from_config};
pub(crate) use provider::{ProviderSettings, read_provider_entries};

const DEFAULT_CHAT_EFFORT: &str = "high";
pub(super) const REVIEW_EFFORT: &str = "low";
const REASONING_EFFORT_NONE: &str = "none";
const REASONING_EFFORTS: &[&str] = &[REASONING_EFFORT_NONE, "minimal", "low", "medium", "high", "xhigh", "max"];
pub const OPENROUTER_APP_TITLE: &str = "Infumap";
const GPU_TOOLS_PROVIDER_ID: &str = "gpu_tools";
const GPU_TOOLS_PROVIDER_LABEL: &str = "GPU tools";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChatReasoning {
  ModelDefault,
  Disabled,
  Effort(&'static str),
}

pub use crate::query_configuration::ChatModelSelection;

impl ChatModelSelection {
  fn requested_reasoning(&self) -> InfuResult<ChatReasoning> {
    let Some(effort) = self.reasoning_effort.as_deref() else {
      return Ok(ChatReasoning::ModelDefault);
    };
    let effort = REASONING_EFFORTS
      .iter()
      .copied()
      .find(|known| known.eq_ignore_ascii_case(effort.trim()))
      .ok_or("Unrecognized reasoning effort. Choose another option.")?;
    Ok(if effort == REASONING_EFFORT_NONE { ChatReasoning::Disabled } else { ChatReasoning::Effort(effort) })
  }
}

/// Only the adapter name and provider label are recorded alongside the request. Credentials stay here.
#[derive(Clone)]
pub struct ChatEndpoint {
  pub adapter: ChatAdapter,
  pub label: String,
  pub url: reqwest::Url,
  pub api_key: Option<String>,
  pub model: String,
  pub context_length: Option<i64>,
  pub reasoning: ChatReasoning,
  pub(crate) generation: GenerationSettings,
  pub connect_timeout: Duration,
  pub read_timeout: Duration,
}

/// The model the GPU tools service runs for image extraction is offered for chat whenever
/// `gpu_tools_url` is set, so an installation without a configured provider can still chat.
enum GpuToolsChat {
  /// No GPU tools URL, a service without chat, or a configured provider with the same ID.
  Absent,
  Available(ChatProvider),
  Unavailable(String),
}

async fn gpu_tools_chat(config: &Config, configured: &[ChatProvider]) -> GpuToolsChat {
  // A configured provider with this ID is an explicit choice, and replaces the built-in one.
  if configured.iter().any(|provider| provider.id == GPU_TOOLS_PROVIDER_ID) {
    return GpuToolsChat::Absent;
  }
  builtin_gpu_tools_chat(config).await
}

/// Internal review must never follow a chat provider override, even one called "gpu_tools".
pub(super) async fn judge_endpoint(config: &Config) -> InfuResult<ChatEndpoint> {
  let GpuToolsChat::Available(provider) = builtin_gpu_tools_chat(config).await else {
    return Err("GPU tools chat is unavailable.".into());
  };
  let catalog = model_catalog(&provider, false).await?;
  let [model] = catalog.models.as_slice() else {
    return Err("GPU tools must report one active model for privacy review.".into());
  };
  if !catalog.fresh {
    return Err("GPU tools model discovery failed.".into());
  }
  provider_endpoint(
    &provider,
    &ChatModelSelection {
      backend: provider.id.clone(),
      model: Some(model.id.clone()),
      reasoning_effort: Some(REVIEW_EFFORT.into()),
      server_default_effort: false,
      generation: Default::default(),
    },
    PrivacyMode::Guarded,
  )
}

async fn builtin_gpu_tools_chat(config: &Config) -> GpuToolsChat {
  match resolve_configured_gpu_tool_url(config, GPU_TOOL_CHAT).await {
    Ok(None) => GpuToolsChat::Absent,
    Ok(Some(mut base_url)) => {
      // Endpoint paths resolve relative to the base, which therefore needs a trailing slash.
      let path = format!("{}/", base_url.path().trim_end_matches('/'));
      base_url.set_path(&path);
      GpuToolsChat::Available(ChatProvider {
        builtin_gpu_tools: true,
        id: GPU_TOOLS_PROVIDER_ID.to_owned(),
        trusted: true,
        base_url,
        api_key: None,
        adapter: ChatAdapter::LlamaCpp,
        model_name: None,
        // The shared model can change. Only offer efforts advertised by discovery.
      })
    }
    Err(error) => {
      warn!("Could not discover GPU tools chat: {}", error);
      GpuToolsChat::Unavailable("Could not reach the GPU tools service.".to_owned())
    }
  }
}

async fn selected_provider(config: &Config, selection: &ChatModelSelection) -> InfuResult<ChatProvider> {
  let configured = chat_providers_from_config(config)?;
  if let Some(provider) = configured.iter().find(|provider| provider.id == selection.backend) {
    return Ok(provider.clone());
  }
  if selection.backend == GPU_TOOLS_PROVIDER_ID {
    match gpu_tools_chat(config, &configured).await {
      GpuToolsChat::Available(provider) => return Ok(provider),
      GpuToolsChat::Unavailable(reason) => {
        return Err(format!("{GPU_TOOLS_PROVIDER_LABEL} is unavailable. {reason} Choose another provider.").into());
      }
      GpuToolsChat::Absent => {}
    }
  }
  Err(format!("Provider '{}' is not configured on this server. Choose another provider.", selection.backend).into())
}

fn model_allowed(privacy: PrivacyMode, trusted: bool) -> bool {
  trusted || privacy == PrivacyMode::Unrestricted
}

fn provider_endpoint(
  provider: &ChatProvider,
  selection: &ChatModelSelection,
  privacy: PrivacyMode,
) -> InfuResult<ChatEndpoint> {
  // Check before catalog validation, title generation or any prompt can go to the selected provider.
  if !model_allowed(privacy, provider.trusted) {
    return Err(
      format!("Provider '{}' is external. Choose a trusted provider or use Unrestricted privacy.", provider.id).into(),
    );
  }
  let model = selection
    .model
    .as_deref()
    .map(str::trim)
    .filter(|model| !model.is_empty())
    .ok_or("Selected model is missing. Choose an explicit model.")?;
  if provider.adapter == ChatAdapter::Openrouter && model == "default" {
    return Err("OpenRouter requires an explicit catalog model ID; 'default' is not supported.".into());
  }
  if provider.model_name.as_deref().is_some_and(|name| name != model) {
    return Err(
      format!("Selected model '{}' is not configured for '{}'. Choose another model.", model, provider.id).into(),
    );
  }
  Ok(ChatEndpoint {
    adapter: provider.adapter,
    label: provider.id.clone(),
    url: provider.api_url("chat/completions")?,
    api_key: provider.api_key.clone(),
    model: model.to_owned(),
    context_length: None,
    reasoning: selection.requested_reasoning()?,
    generation: Default::default(),
    connect_timeout: Duration::from_secs(30),
    // On the modest GPUs GPU tools targets, the first token of a long prompt can take minutes.
    read_timeout: Duration::from_secs(
      if provider.adapter == ChatAdapter::Openrouter || provider.id == GPU_TOOLS_PROVIDER_ID { 300 } else { 120 },
    ),
  })
}

pub async fn resolve_chat_endpoint(
  config: &Config,
  selection: &ChatModelSelection,
  privacy: PrivacyMode,
) -> InfuResult<ChatEndpoint> {
  provider_endpoint(&selected_provider(config, selection).await?, selection, privacy)
}

/// Fresh metadata validates the exact selection. Failed discovery or a stale catalog cannot
/// establish that a model disappeared, and leaves the explicitly selected request intact.
pub async fn resolve_validated_chat_endpoint(
  config: &Config,
  selection: &ChatModelSelection,
  privacy: PrivacyMode,
) -> InfuResult<ChatEndpoint> {
  let provider = selected_provider(config, selection).await?;
  let mut endpoint = provider_endpoint(&provider, selection, privacy)?;
  validate_generation(selection)?;
  let catalog = model_catalog(&provider, false).await.ok();
  let model = catalog.as_ref().and_then(|catalog| catalog.models.iter().find(|model| model.id == endpoint.model));
  // Never silently discard a saved override when discovery fails or a provider is reconfigured.
  if let Some(model) = model {
    endpoint.adapter = model.adapter;
  }
  if !selection.generation.is_empty() {
    let supported = model.map(|m| m.generation_parameters.clone()).unwrap_or_else(|| provider.adapter.parameters(None));
    if let Some(param) = selection.generation.keys().find(|key| !supported.contains(key)) {
      return Err(format!("Unsupported generation setting {param:?}. Clear it in Model and provider.").into());
    }
    endpoint.generation = selection.generation.clone();
  }
  if !catalog.as_ref().is_some_and(|catalog| catalog.fresh) {
    return Ok(endpoint);
  }
  let model = model.ok_or_else(|| {
    format!("Selected model '{}' is not in the '{}' catalog. Choose another model.", endpoint.model, provider.id)
  })?;
  if let Some(effort) = selection.reasoning_effort.as_deref()
    && !model.reasoning_efforts.iter().any(|supported| supported.eq_ignore_ascii_case(effort.trim()))
  {
    return Err(
      format!("Selected reasoning effort is not supported by '{}'. Choose another option.", model.name).into(),
    );
  }
  // Only interactive chat resolves Default here. Work items and recipes use
  // resolve_chat_endpoint, so a missing effort there still means the server default.
  if endpoint.reasoning == ChatReasoning::ModelDefault
    && !selection.server_default_effort
    && chat_defaults_to_high(model)
  {
    endpoint.reasoning = ChatReasoning::Effort(DEFAULT_CHAT_EFFORT);
  }
  endpoint.context_length = model.context_length.filter(|n| (1..(1 << 53)).contains(n));
  Ok(endpoint)
}

pub fn validate_chat_backend_config(config: &Config) -> InfuResult<()> {
  chat_providers_from_config(config)?;
  Ok(())
}

#[derive(Serialize)]
struct ChatBackendInfo {
  id: String,
  trusted: bool,
  label: String,
  available: bool,
  #[serde(rename = "unavailableReason", skip_serializing_if = "Option::is_none")]
  unavailable_reason: Option<String>,
  models: Vec<catalog::ChatModelInfo>,
  #[serde(rename = "modelsError", skip_serializing_if = "Option::is_none")]
  models_error: Option<String>,
}

#[derive(Serialize)]
pub struct ChatBackendsResponse {
  backends: Vec<ChatBackendInfo>,
  #[serde(rename = "toolServers")]
  tool_servers: Vec<ChatToolServerInfo>,
  #[serde(rename = "defaultConfiguration")]
  default_configuration: crate::query_configuration::QueryConfiguration,
}

fn chat_defaults_to_high(model: &catalog::ChatModelInfo) -> bool {
  model.adapter.uses_thinking_template() && model.reasoning_efforts.iter().any(|effort| effort == DEFAULT_CHAT_EFFORT)
}

async fn backend_info(provider: &ChatProvider, label: &str, refresh: bool) -> ChatBackendInfo {
  let (mut models, models_error) = match model_catalog(provider, refresh).await {
    Ok(catalog) => (
      (*catalog.models).clone(),
      if catalog.fresh { None } else { Some("Could not refresh the model list; showing a saved catalog.".to_owned()) },
    ),
    Err(error) => {
      warn!("Could not load models for '{}': {}", provider.id, error);
      (Vec::new(), Some("Could not load the model list.".to_owned()))
    }
  };
  if models_error.is_none() {
    for model in &mut models {
      if chat_defaults_to_high(model) {
        model.default_effort = Some(DEFAULT_CHAT_EFFORT.to_owned());
      }
    }
  }
  ChatBackendInfo {
    id: provider.id.clone(),
    trusted: provider.trusted,
    label: label.to_owned(),
    available: true,
    unavailable_reason: None,
    models,
    models_error,
  }
}

pub async fn chat_backends(config: &Config) -> ChatBackendsResponse {
  let providers = chat_providers_from_config(config).unwrap_or_else(|error| {
    warn!("Could not read chat providers: {}", error);
    Vec::new()
  });
  let catalogs = futures_util::future::join_all(providers.iter().map(|provider| {
    // Reopening the picker should pick up a model swap behind the same llama-server alias.
    let refresh = provider.adapter == ChatAdapter::LlamaCpp && provider.model_name.is_some();
    backend_info(provider, &provider.id, refresh)
  }));
  let gpu_tools = async {
    match gpu_tools_chat(config, &providers).await {
      GpuToolsChat::Absent => None,
      // Restarting GPU tools can replace the model without changing its URL.
      // Opening the picker should show the new alias and allocated context immediately.
      GpuToolsChat::Available(provider) => Some(backend_info(&provider, GPU_TOOLS_PROVIDER_LABEL, true).await),
      GpuToolsChat::Unavailable(reason) => Some(ChatBackendInfo {
        id: GPU_TOOLS_PROVIDER_ID.to_owned(),
        label: GPU_TOOLS_PROVIDER_LABEL.to_owned(),
        trusted: true,
        available: false,
        unavailable_reason: Some(reason),
        models: Vec::new(),
        models_error: None,
      }),
    }
  };
  let (mut backends, gpu_tools, tool_servers) = tokio::join!(catalogs, gpu_tools, mcp::tool_server_catalog(config));
  backends.extend(gpu_tools);
  let default_configuration = initial_query_configuration(&backends, &tool_servers);
  ChatBackendsResponse { backends, tool_servers, default_configuration }
}

/// Work without an explicit model uses the first profile or the first available provider.
/// The runner checks the selected endpoint against the initiating chat's policy.
pub async fn default_model_selection(
  config: &Config,
  profiles: Option<&crate::query_configuration::QueryProfileCollection>,
  privacy: PrivacyMode,
) -> Option<ChatModelSelection> {
  // The first profile, as new queries start with it in the client (StoreProvider_QueryProfiles).
  let from_profile = profiles.and_then(|profiles| profiles.profiles.first()?.configuration.model.clone());
  match from_profile {
    Some(mut selection) => {
      // Background run logs should only contain choices used by the work runner.
      selection.generation.clear();
      selection.server_default_effort = false;
      Some(selection)
    }
    None => first_model(&chat_backends(config).await.backends, privacy),
  }
}

fn first_model(backends: &[ChatBackendInfo], privacy: PrivacyMode) -> Option<ChatModelSelection> {
  backends.iter().filter(|backend| backend.available && model_allowed(privacy, backend.trusted)).find_map(|backend| {
    backend.models.first().map(|first| ChatModelSelection {
      backend: backend.id.clone(),
      model: Some(first.id.clone()),
      reasoning_effort: None,
      server_default_effort: false,
      generation: Default::default(),
    })
  })
}

/// What a new query starts with when the account has no profile: the first model of the first available trusted
/// provider, and the tool sources enabled by default, in configuration/catalog order. It is derived from the catalog on
/// every request and never saved. Saving it as a profile when an account was created froze whatever was discoverable
/// then, which on a new server is usually no provider at all, and later configuration never reached it.
fn initial_query_configuration(
  backends: &[ChatBackendInfo],
  tool_servers: &[ChatToolServerInfo],
) -> crate::query_configuration::QueryConfiguration {
  let model = first_model(backends, PrivacyMode::Guarded);
  let mut capabilities = vec!["infumap_data".to_owned()];
  capabilities.extend(tool_servers.iter().filter(|server| server.enabled_by_default).map(|server| server.id.clone()));
  capabilities.sort();
  capabilities.dedup();
  crate::query_configuration::QueryConfiguration {
    scope: crate::query_configuration::ScopeRef::Everything,
    model,
    capabilities,
    privacy_mode: PrivacyMode::Guarded,
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use config::{File, FileFormat};

  fn config(toml: &str) -> Config {
    Config::builder().add_source(File::from_str(toml, FileFormat::Toml)).build().unwrap()
  }

  const TWO_PROVIDERS: &str = r#"
[[chat_providers]]
id = "a"
url = "http://127.0.0.1:8080/v1"
adapter = "openai_compatible"
discover_models = false

[[chat_providers]]
id = "b"
trusted = true
url = "http://127.0.0.1:8081/v1/chat/completions"
adapter = "openai_compatible"
discover_models = false
model_name = "qwen"
"#;

  fn selection(backend: &str, model: Option<&str>) -> ChatModelSelection {
    ChatModelSelection {
      backend: backend.to_owned(),
      model: model.map(str::to_owned),
      reasoning_effort: None,
      server_default_effort: false,
      generation: Default::default(),
    }
  }

  #[tokio::test]
  async fn the_default_configuration_prefers_a_trusted_provider() {
    let configuration = chat_backends(&config(TWO_PROVIDERS)).await.default_configuration;
    assert_eq!(configuration.privacy_mode, PrivacyMode::Guarded);
    assert_eq!(configuration.model, Some(selection("b", Some("qwen"))));
    assert_eq!(configuration.capabilities, ["infumap_data"]);
    assert_eq!(chat_backends(&config("")).await.default_configuration.model, None);
  }

  /// As new queries start in the client: the first profile's model, whatever the profiles' other preferences.
  #[tokio::test]
  async fn the_default_model_is_the_first_profiles() {
    use crate::query_configuration::{
      QueryConfiguration, QueryProfile, QueryProfileCollection, QueryProfilePreferences, ScopeRef,
    };
    let profile = |name: &str, model: Option<ChatModelSelection>| QueryProfile {
      id: infusdk::util::uid::new_uid(),
      name: name.to_owned(),
      configuration: QueryConfiguration {
        scope: ScopeRef::Everything,
        model,
        capabilities: vec![],
        privacy_mode: PrivacyMode::Guarded,
      },
    };
    let mut profiles = QueryProfileCollection {
      revision: 1,
      profiles: vec![profile("q6", Some(selection("b", Some("q6")))), profile("q4", Some(selection("b", Some("q4"))))],
      preferences: QueryProfilePreferences { pinned_profile_ids: vec![], model_favorites: vec![] },
    };
    let config = config(TWO_PROVIDERS);
    let model = profiles.profiles[0].configuration.model.as_mut().unwrap();
    model.generation = serde_json::from_value(serde_json::json!({"temperature":0.2})).unwrap();
    model.server_default_effort = true;
    assert_eq!(
      default_model_selection(&config, Some(&profiles), PrivacyMode::Unrestricted).await,
      Some(selection("b", Some("q6")))
    );
    // A first profile with no model leaves it to the server's catalog, as having no profiles does.
    profiles.profiles[0].configuration.model = None;
    assert_eq!(
      default_model_selection(&config, Some(&profiles), PrivacyMode::Unrestricted).await,
      Some(selection("a", Some("default")))
    );
    assert_eq!(default_model_selection(&config, None, PrivacyMode::Guarded).await, Some(selection("b", Some("qwen"))));
    assert_eq!(
      default_model_selection(&config, None, PrivacyMode::Unrestricted).await,
      Some(selection("a", Some("default")))
    );
  }

  #[test]
  fn the_default_configuration_skips_unavailable_and_empty_providers() {
    let backend = |id: &str, available: bool, models: &[&str]| ChatBackendInfo {
      id: id.to_owned(),
      label: id.to_owned(),
      trusted: true,
      available,
      unavailable_reason: None,
      models: models
        .iter()
        .map(|id| catalog::ChatModelInfo {
          id: (*id).to_owned(),
          name: (*id).to_owned(),
          context_length: None,
          adapter: ChatAdapter::OpenaiCompatible,
          generation_parameters: vec![],
          generation_defaults: Default::default(),
          reasoning_efforts: vec![],
          default_effort: None,
          reasoning_mandatory: false,
          prompt_price: None,
          completion_price: None,
        })
        .collect(),
      models_error: None,
    };
    let backends = [backend("down", false, &["x"]), backend("empty", true, &[]), backend("up", true, &["m1", "m2"])];
    assert_eq!(initial_query_configuration(&backends, &[]).model, Some(selection("up", Some("m1"))));
  }

  #[tokio::test]
  async fn external_models_require_unrestricted_even_for_a_gpu_tools_override() {
    let cfg = config(&TWO_PROVIDERS.replace("id = \"a\"", "id = \"gpu_tools\""));
    let external = selection("gpu_tools", Some("default"));
    let trusted = selection("b", Some("qwen"));
    for mode in [PrivacyMode::Private, PrivacyMode::Guarded] {
      assert!(resolve_chat_endpoint(&cfg, &external, mode).await.is_err());
      assert!(resolve_validated_chat_endpoint(&cfg, &external, mode).await.is_err());
      assert!(resolve_validated_chat_endpoint(&cfg, &trusted, mode).await.is_ok());
    }
    assert!(resolve_chat_endpoint(&cfg, &external, PrivacyMode::Unrestricted).await.is_ok());
    let catalog = serde_json::to_value(chat_backends(&cfg).await).unwrap();
    assert_eq!(catalog["backends"][0]["trusted"], false);
    assert_eq!(catalog["backends"][1]["trusted"], true);
  }

  #[tokio::test]
  async fn configured_openai_compatible_provider_named_gpu_tools_keeps_its_provider_default() {
    let cfg = config(
      r#"[[chat_providers]]
id = "gpu_tools"
url = "http://127.0.0.1:8080/v1"
adapter = "openai_compatible"
trusted = true
discover_models = false
"#,
    );
    let selected = selection("gpu_tools", Some("default"));
    let endpoint = resolve_validated_chat_endpoint(&cfg, &selected, PrivacyMode::Guarded).await.unwrap();
    assert_eq!(endpoint.reasoning, ChatReasoning::ModelDefault);
    assert!(chat_backends(&cfg).await.backends[0].models[0].default_effort.is_none());
  }

  #[tokio::test]
  async fn local_generation_controls_are_per_chat_and_adapter_specific() {
    use crate::ai::inference::chat_completion_payload;
    use serde_json::json;
    for adapter in ["llama_cpp", "omlx", "dwarfstar4"] {
      let cfg = config(&format!(
        r#"[[chat_providers]]
id = "local"
url = "http://127.0.0.1:0/v1"
adapter = "{adapter}"
trusted = true
discover_models = false
"#
      ));
      let catalog = chat_backends(&cfg).await;
      let model = &catalog.backends[0].models[0];
      assert!(model.reasoning_efforts.is_empty());
      assert!(model.default_effort.is_none());
      let mut selected = catalog.default_configuration.model.unwrap();
      selected.generation = serde_json::from_value(json!({
        "temperature":0, "topP":0.9, "topK":35, "minP":0.005, "maxTokens":1000,
        "seed":42, "presencePenalty":-0.5, "stop":["END"]
      }))
      .unwrap();
      let payload =
        |endpoint: &ChatEndpoint| serde_json::to_value(chat_completion_payload(endpoint, &[], &[], None)).unwrap();
      let work = resolve_chat_endpoint(&cfg, &selected, PrivacyMode::Guarded).await.unwrap();
      assert!(payload(&work).get("temperature").is_none());
      assert!(payload(&work).get("reasoning_effort").is_none());
      let endpoint = resolve_validated_chat_endpoint(&cfg, &selected, PrivacyMode::Guarded).await.unwrap();
      let request = payload(&endpoint);
      assert!(request.get("reasoning_effort").is_none());
      assert!(request.get("chat_template_kwargs").is_none());
      assert_eq!(request["temperature"], 0);
      assert_eq!(request["min_p"], 0.005);
      assert_eq!(request["presence_penalty"], -0.5);
      assert_eq!(request["stop"], json!(["END"]));
      assert_eq!(endpoint.adapter.generation_from_fields(&request), selected.generation);

      selected.server_default_effort = true;
      let inherited = payload(&resolve_validated_chat_endpoint(&cfg, &selected, PrivacyMode::Guarded).await.unwrap());
      assert!(inherited.get("reasoning_effort").is_none() && inherited.get("chat_template_kwargs").is_none());
      assert_eq!(inherited["top_k"], 35);

      selected.generation =
        serde_json::from_value(json!({"thinkingBudget":10,"repetitionPenalty":1.1,"frequencyPenalty":0.25})).unwrap();
      let result = resolve_validated_chat_endpoint(&cfg, &selected, PrivacyMode::Guarded).await;
      if adapter == "dwarfstar4" {
        assert!(result.is_err());
      } else {
        let req = payload(&result.unwrap());
        let llama = adapter == "llama_cpp";
        assert_eq!(req[if llama { "reasoning_budget_tokens" } else { "thinking_budget" }], 10);
        assert_eq!(req[if llama { "repeat_penalty" } else { "repetition_penalty" }], 1.1);
        assert_eq!(req["frequency_penalty"], 0.25);
        assert!(req.get("temperature").is_none());
      }
    }
  }

  #[tokio::test]
  async fn an_explicit_request_is_never_substituted() {
    let config = config(TWO_PROVIDERS);
    let endpoint = resolve_chat_endpoint(&config, &selection("b", Some("qwen")), PrivacyMode::Guarded).await.unwrap();
    assert_eq!((endpoint.label.as_str(), endpoint.model.as_str()), ("b", "qwen"));
    assert_eq!(endpoint.url.as_str(), "http://127.0.0.1:8081/v1/chat/completions");
    assert!(resolve_chat_endpoint(&config, &selection("c", Some("qwen")), PrivacyMode::Guarded).await.is_err());
    // The provider's configured model is not used in place of another or a missing one.
    assert!(resolve_chat_endpoint(&config, &selection("b", Some("default")), PrivacyMode::Guarded).await.is_err());
    assert!(resolve_chat_endpoint(&config, &selection("b", None), PrivacyMode::Guarded).await.is_err());
    // Without a GPU tools URL there is no built-in GPU tools provider.
    assert!(
      resolve_chat_endpoint(&config, &selection(GPU_TOOLS_PROVIDER_ID, Some("m")), PrivacyMode::Guarded).await.is_err()
    );
  }

  #[test]
  fn validation_rejects_invalid_providers() {
    assert!(validate_chat_backend_config(&config(TWO_PROVIDERS)).is_ok());
    assert!(
      validate_chat_backend_config(&config(
        "[[chat_providers]]\nid = \"a b\"\nurl = \"http://x/v1\"\nadapter = \"openai_compatible\""
      ))
      .is_err()
    );
    assert!(
      validate_chat_backend_config(&config(
        "[[chat_providers]]\nid = \"a\"\nurl = \"ftp://x/v1\"\nadapter = \"openai_compatible\""
      ))
      .is_err()
    );
    assert!(
      validate_chat_backend_config(&config(
        "[[chat_providers]]\nid = \"or\"\nurl = \"https://x/v1\"\nadapter = \"openrouter\"\nmodel_name = \"m\""
      ))
      .is_err()
    );
  }
}

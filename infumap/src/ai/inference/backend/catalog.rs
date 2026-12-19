// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Model discovery and capability metadata, cached independently for each provider configuration.

use infusdk::util::infu::InfuResult;
use log::warn;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{ChatAdapter, ChatProvider};
use crate::query_configuration::{GenerationParameter, GenerationSettings};
use serde_json::Value;

#[derive(Clone, Serialize)]
pub struct ChatModelInfo {
  pub id: String,
  pub name: String,
  #[serde(rename = "contextLength", skip_serializing_if = "Option::is_none")]
  pub context_length: Option<i64>,
  #[serde(rename = "reasoningEfforts")]
  pub reasoning_efforts: Vec<String>,
  #[serde(rename = "generationParameters", skip_serializing_if = "Vec::is_empty")]
  pub generation_parameters: Vec<GenerationParameter>,
  #[serde(rename = "generationDefaults", skip_serializing_if = "GenerationSettings::is_empty")]
  pub generation_defaults: GenerationSettings,
  #[serde(skip)]
  pub adapter: ChatAdapter,
  #[serde(rename = "defaultEffort", skip_serializing_if = "Option::is_none")]
  pub default_effort: Option<String>,
  #[serde(rename = "reasoningMandatory")]
  pub reasoning_mandatory: bool,
  #[serde(rename = "promptPrice", skip_serializing_if = "Option::is_none")]
  pub prompt_price: Option<String>,
  #[serde(rename = "completionPrice", skip_serializing_if = "Option::is_none")]
  pub completion_price: Option<String>,
}

#[derive(Deserialize)]
struct ModelsResponse {
  data: Vec<Model>,
}

#[derive(Default, Deserialize)]
struct Model {
  id: String,
  name: Option<String>,
  context_length: Option<i64>,
  supported_parameters: Option<Vec<String>>,
  max_model_len: Option<i64>,
  gpu_tools_adapter: Option<String>,
  #[serde(default)]
  generation_defaults: Value,
  pricing: Option<Pricing>,
  reasoning: Option<Reasoning>,
}

#[derive(Deserialize)]
struct Pricing {
  prompt: Option<String>,
  completion: Option<String>,
}

#[derive(Default, Deserialize)]
struct Reasoning {
  #[serde(default)]
  mandatory: bool,
  supported_efforts: Option<Vec<String>>,
  default_effort: Option<String>,
}

pub struct ModelCatalog {
  pub models: Arc<Vec<ChatModelInfo>>,
  /// A stale catalog is useful for browsing but cannot prove that a model disappeared.
  pub fresh: bool,
}

struct CachedCatalog {
  models: Arc<Vec<ChatModelInfo>>,
  fetched_at: Instant,
}

fn cache() -> &'static Mutex<HashMap<String, CachedCatalog>> {
  static CACHE: OnceLock<Mutex<HashMap<String, CachedCatalog>>> = OnceLock::new();
  CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(provider: &ChatProvider) -> String {
  // Credentials affect discovery, but must never appear in a cache key that could be logged.
  let mut digest = Sha256::new();
  digest.update([u8::from(provider.builtin_gpu_tools)]);
  for part in [
    provider.id.as_str(),
    provider.base_url.as_str(),
    provider.adapter.name(),
    provider.api_key.as_deref().unwrap_or(""),
  ]
  .into_iter()
  .chain(provider.reasoning_efforts.iter().map(String::as_str))
  {
    digest.update((part.len() as u64).to_le_bytes());
    digest.update(part.as_bytes());
  }
  format!("{:x}", digest.finalize())
}

fn cached(key: &str, ttl: Duration) -> Option<ModelCatalog> {
  let cache = cache().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
  let entry = cache.get(key)?;
  Some(ModelCatalog { models: entry.models.clone(), fresh: entry.fetched_at.elapsed() < ttl })
}

fn model_info(provider: &ChatProvider, model: Model) -> Option<ChatModelInfo> {
  // OpenRouter guarantees this metadata. A generic /models response need not report capabilities;
  // its administrator is responsible for offering models with tool calling support.
  let reports_tools = model
    .supported_parameters
    .as_ref()
    .is_some_and(|parameters| parameters.iter().any(|parameter| parameter == "tools"));
  if !reports_tools && (provider.adapter == ChatAdapter::Openrouter || model.supported_parameters.is_some()) {
    return None;
  }
  let id = model.id.trim().to_owned();
  if provider.adapter == ChatAdapter::Openrouter && id == "default" {
    return None;
  }
  if crate::query_configuration::validate_text(&id, "model ID", 512).is_err() {
    return None;
  }
  let name =
    model.name.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()).unwrap_or_else(|| id.clone());
  // The built-in gateway can front a DwarfStar4 server. A configured provider
  // always uses the administrator's protocol choice.
  let adapter = if provider.builtin_gpu_tools && model.gpu_tools_adapter.as_deref() == Some("dwarfstar4") {
    ChatAdapter::Dwarfstar4
  } else {
    provider.adapter
  };
  let reasoning = model.reasoning.unwrap_or_default();
  let parameters = model.supported_parameters.as_deref();
  let reasoning_efforts = if !provider.reasoning_efforts.is_empty() {
    provider.reasoning_efforts.clone()
  } else if let Some(efforts) = reasoning.supported_efforts {
    efforts.into_iter().filter(|effort| super::REASONING_EFFORTS.contains(&effort.as_str())).collect()
  } else if adapter == ChatAdapter::Dwarfstar4
    && parameters.is_none_or(|keys| keys.iter().any(|key| key == "reasoning_effort"))
  {
    // ds4-server accepts the named API levels and maps them to its current template.
    super::REASONING_EFFORTS.iter().map(|s| s.to_string()).collect()
  } else {
    Vec::new()
  };
  let (prompt_price, completion_price) =
    model.pricing.map(|pricing| (pricing.prompt, pricing.completion)).unwrap_or((None, None));
  Some(ChatModelInfo {
    id,
    name,
    context_length: model.context_length.or(if adapter == ChatAdapter::Omlx { model.max_model_len } else { None }),
    adapter,
    generation_parameters: adapter.parameters(parameters),
    generation_defaults: adapter
      .generation_from_fields(&model.generation_defaults)
      .into_iter()
      .filter(|(key, _)| !matches!(key, GenerationParameter::Stop | GenerationParameter::Seed))
      .collect(),
    reasoning_efforts,
    default_effort: reasoning.default_effort,
    reasoning_mandatory: reasoning.mandatory,
    prompt_price,
    completion_price,
  })
}

// /props describes a single running template. Never copy it across a router's catalog.
fn apply_llama_properties(model: &mut Model, props: &Value) {
  let settings = &props["default_generation_settings"];
  if let Some(n) = settings["n_ctx"].as_i64().filter(|n| *n > 0) {
    model.context_length = Some(n);
  }
  model.generation_defaults = settings["params"].clone();
  let caps = &props["chat_template_caps"];
  let Some(levels) = caps["reasoning_effort_levels"].as_array() else { return };
  let rejected = match &caps["reasoning_effort_rejected"] {
    Value::Null => &[][..],
    Value::Array(list) => list.as_slice(),
    _ => return,
  };
  let mut efforts = Vec::new();
  for level in levels {
    let Some(name) = level.as_str() else { continue };
    if rejected.contains(level) {
      continue;
    }
    let name = if name == "off" { "none" } else { name };
    if super::REASONING_EFFORTS.contains(&name) && !efforts.iter().any(|s| s == name) {
      efforts.push(name.to_owned());
    }
  }
  if !efforts.is_empty() {
    let reasoning = model.reasoning.get_or_insert_default();
    reasoning.supported_efforts = Some(efforts);
  }
}

async fn llama_properties(client: &reqwest::Client, provider: &ChatProvider) -> Option<Value> {
  if provider.adapter != ChatAdapter::LlamaCpp || provider.builtin_gpu_tools {
    return None;
  }
  let path = if provider.base_url.path().ends_with("/v1/") { "../props" } else { "props" };
  let mut req = client.get(provider.api_url(path).ok()?).timeout(Duration::from_secs(5));
  if let Some(key) = &provider.api_key {
    req = req.bearer_auth(key);
  }
  req.send().await.ok()?.error_for_status().ok()?.json().await.ok()
}

async fn fetch_models(provider: &ChatProvider) -> InfuResult<Vec<ChatModelInfo>> {
  let client = reqwest::ClientBuilder::new()
    .redirect(reqwest::redirect::Policy::none())
    .connect_timeout(Duration::from_secs(15))
    .timeout(Duration::from_secs(30))
    .build()
    .map_err(|_| format!("Could not build a model discovery client for '{}'.", provider.id))?;
  let mut request = client.get(provider.api_url("models")?).header(reqwest::header::ACCEPT, "application/json");
  // OpenRouter's catalog is public; other endpoints may require the same key as completions.
  if provider.adapter != ChatAdapter::Openrouter
    && let Some(key) = &provider.api_key
  {
    request = request.bearer_auth(key);
  }
  let (response, props) = tokio::join!(request.send(), llama_properties(&client, provider));
  let response = response.map_err(|_| format!("Could not fetch models for '{}'.", provider.id))?;
  if !response.status().is_success() {
    return Err(format!("Model discovery for '{}' returned {}.", provider.id, response.status()).into());
  }
  let mut response: ModelsResponse =
    response.json().await.map_err(|_| format!("Invalid model discovery response for '{}'.", provider.id))?;
  if let ([model], Some(props)) = (response.data.as_mut_slice(), props) {
    apply_llama_properties(model, &props);
  }
  let mut seen = HashSet::new();
  Ok(
    response
      .data
      .into_iter()
      .filter_map(|model| model_info(provider, model))
      .filter(|model| seen.insert(model.id.clone()))
      .collect(),
  )
}

/// Without discovery, expose only the configured request model ID. Otherwise discover /models.
pub async fn model_catalog(provider: &ChatProvider, refresh: bool) -> InfuResult<ModelCatalog> {
  if let Some(id) = &provider.model_name {
    let model =
      Model { id: id.clone(), name: (id == "default").then(|| "Server default".to_owned()), ..Model::default() };
    let models = vec![model_info(provider, model).ok_or("Invalid configured chat model.")?];
    return Ok(ModelCatalog { models: Arc::new(models), fresh: true });
  }
  let key = cache_key(provider);
  let ttl = if refresh {
    Duration::ZERO
  } else if provider.adapter == ChatAdapter::Openrouter {
    Duration::from_secs(6 * 60 * 60)
  } else {
    Duration::from_secs(5 * 60)
  };
  if let Some(catalog) = cached(&key, ttl)
    && catalog.fresh
  {
    return Ok(catalog);
  }
  match fetch_models(provider).await {
    Ok(models) => {
      let models = Arc::new(models);
      let mut cache = cache().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
      cache.insert(key, CachedCatalog { models: models.clone(), fetched_at: Instant::now() });
      Ok(ModelCatalog { models, fresh: true })
    }
    Err(error) => match cached(&key, ttl) {
      Some(catalog) => {
        warn!("Could not refresh models for '{}'; using the cached catalog: {}", provider.id, error);
        Ok(catalog)
      }
      None => Err(error),
    },
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  fn provider(adapter: ChatAdapter) -> ChatProvider {
    ChatProvider {
      adapter,
      builtin_gpu_tools: false,
      id: "local".into(),
      trusted: true,
      api_key: None,
      base_url: "http://127.0.0.1:8080/v1/".parse().unwrap(),
      model_name: None,
      reasoning_efforts: Vec::new(),
    }
  }

  #[test]
  fn llama_properties_advertise_distinct_efforts_and_safe_defaults() {
    let mut model: Model = serde_json::from_value(json!({"id":"example"})).unwrap();
    apply_llama_properties(
      &mut model,
      &json!({
        "default_generation_settings":{"n_ctx":8192,"params":{"temperature":0.7,"min_p":0.005,
          "repeat_penalty":1.1,"top_k":-1,"unrelated":"secret"}},
        "chat_template_caps":{"reasoning_effort_levels":["off","none","low","high","xhigh","other"],
          "reasoning_effort_rejected":["xhigh"]}
      }),
    );
    let info = model_info(&provider(ChatAdapter::LlamaCpp), model).unwrap();
    assert_eq!(info.reasoning_efforts, ["none", "low", "high"]);
    assert_eq!(info.context_length, Some(8192));
    assert_eq!(
      serde_json::to_value(info.generation_defaults).unwrap(),
      json!({"temperature":0.7,"minP":0.005,"repetitionPenalty":1.1})
    );
  }

  #[test]
  fn dwarfstar_capabilities_are_filtered_directly_and_through_the_gateway() {
    for gateway in [false, true] {
      let mut provider = provider(if gateway { ChatAdapter::LlamaCpp } else { ChatAdapter::Dwarfstar4 });
      provider.builtin_gpu_tools = gateway;
      let model = serde_json::from_value(json!({"id":"shared","gpu_tools_adapter":"dwarfstar4",
        "supported_parameters":["tools","top_p","seed","reasoning_effort","thinking_budget","other"]}))
      .unwrap();
      let info = model_info(&provider, model).unwrap();
      assert_eq!(info.adapter, ChatAdapter::Dwarfstar4);
      assert_eq!(info.generation_parameters, [GenerationParameter::TopP, GenerationParameter::Seed]);
      assert!(info.reasoning_efforts.iter().any(|s| s == "high"));
    }
  }
}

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
  #[serde(default)]
  default_parameters: Value,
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
  #[serde(default)]
  supported_efforts: EffortLevels,
  default_effort: Option<String>,
}

// OpenRouter uses explicit null for all gateway levels and omits the field
// when a model has no effort selector. Option<Vec<_>> collapses those cases.
#[derive(Default, Deserialize)]
#[serde(untagged)]
enum EffortLevels {
  #[default]
  #[serde(skip)]
  Missing,
  Null,
  Listed(Vec<String>),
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
    provider.model_name.as_deref().unwrap_or(""),
  ] {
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
  let mut reasoning_efforts = if let EffortLevels::Listed(efforts) = reasoning.supported_efforts {
    efforts.into_iter().filter(|effort| super::REASONING_EFFORTS.contains(&effort.as_str())).collect()
  } else if adapter == ChatAdapter::Openrouter && matches!(reasoning.supported_efforts, EffortLevels::Null) {
    super::REASONING_EFFORTS.iter().map(|s| s.to_string()).collect()
  } else {
    Vec::new()
  };
  if adapter == ChatAdapter::Openrouter && reasoning.mandatory {
    reasoning_efforts.retain(|effort| effort != super::REASONING_EFFORT_NONE);
  }
  let generation_parameters = adapter.parameters(parameters);
  let defaults =
    if adapter == ChatAdapter::Openrouter { &model.default_parameters } else { &model.generation_defaults };
  let generation_defaults = adapter
    .generation_from_fields(defaults)
    .into_iter()
    .filter(|(key, _)| {
      generation_parameters.contains(key) && !matches!(key, GenerationParameter::Stop | GenerationParameter::Seed)
    })
    .collect();
  let (prompt_price, completion_price) =
    model.pricing.map(|pricing| (pricing.prompt, pricing.completion)).unwrap_or((None, None));
  Some(ChatModelInfo {
    id,
    name,
    context_length: model.context_length.or(if adapter == ChatAdapter::Omlx { model.max_model_len } else { None }),
    adapter,
    generation_parameters,
    generation_defaults,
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
  let efforts = template_efforts(levels, rejected);
  if !efforts.is_empty() {
    model.reasoning.get_or_insert_default().supported_efforts = EffortLevels::Listed(efforts);
  }
}

fn template_efforts(levels: &[Value], rejected: &[Value]) -> Vec<String> {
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
  efforts
}

fn apply_omlx_status(models: &mut [Model], status: &Value) {
  let Some(entries) = status["models"].as_array() else { return };
  // Status can include hidden models and physical IDs behind public aliases.
  // Only enrich the choices that /models actually returned.
  for entry in entries {
    if entry["is_hidden"] == true {
      continue;
    }
    let Some(id) = entry["model_alias"].as_str().filter(|s| !s.is_empty()).or_else(|| entry["id"].as_str()) else {
      continue;
    };
    let Some(model) = models.iter_mut().find(|model| model.id == id) else { continue };
    let Some(levels) = entry["reasoning_levels"].as_array() else { continue };
    let efforts = template_efforts(levels, &[]);
    if !efforts.is_empty()
      && model.reasoning.as_ref().is_none_or(|r| matches!(r.supported_efforts, EffortLevels::Missing))
    {
      model.reasoning.get_or_insert_default().supported_efforts = EffortLevels::Listed(efforts);
    }
  }
}

async fn model_capabilities(client: &reqwest::Client, provider: &ChatProvider) -> Option<Value> {
  let path = match provider.adapter {
    ChatAdapter::LlamaCpp if !provider.builtin_gpu_tools => {
      if provider.base_url.path().ends_with("/v1/") {
        "../props"
      } else {
        "props"
      }
    }
    ChatAdapter::Omlx => "models/status",
    _ => return None,
  };
  let mut req = client.get(provider.api_url(path).ok()?).timeout(Duration::from_secs(5));
  if let Some(key) = &provider.api_key {
    req = req.bearer_auth(key);
  }
  req.send().await.ok()?.error_for_status().ok()?.json().await.ok()
}

fn discovery_client(provider: &ChatProvider) -> InfuResult<reqwest::Client> {
  reqwest::ClientBuilder::new()
    .redirect(reqwest::redirect::Policy::none())
    .connect_timeout(Duration::from_secs(15))
    .timeout(Duration::from_secs(30))
    .build()
    .map_err(|_| format!("Could not build a model discovery client for '{}'.", provider.id).into())
}

async fn fetch_models(provider: &ChatProvider) -> InfuResult<Vec<ChatModelInfo>> {
  if let Some(id) = &provider.model_name {
    // A fixed request ID can outlive the active llama-server template. /props is
    // optional and must never replace the configured ID or require a /models call.
    let mut model =
      Model { id: id.clone(), name: (id == "default").then(|| "Server default".to_owned()), ..Model::default() };
    if provider.adapter == ChatAdapter::LlamaCpp
      && let Ok(client) = discovery_client(provider)
      && let Some(props) = model_capabilities(&client, provider).await
    {
      if id == "default"
        && let Some(alias) = props["model_alias"].as_str().map(str::trim)
        && crate::query_configuration::validate_text(alias, "model alias", 512).is_ok()
      {
        model.name = Some(alias.to_owned());
      }
      apply_llama_properties(&mut model, &props);
    }
    return Ok(vec![model_info(provider, model).ok_or("Invalid configured chat model.")?]);
  }
  let client = discovery_client(provider)?;
  let mut request = client.get(provider.api_url("models")?).header(reqwest::header::ACCEPT, "application/json");
  // OpenRouter's catalog is public; other endpoints may require the same key as completions.
  if provider.adapter != ChatAdapter::Openrouter
    && let Some(key) = &provider.api_key
  {
    request = request.bearer_auth(key);
  }
  let (response, capabilities) = tokio::join!(request.send(), model_capabilities(&client, provider));
  let response = response.map_err(|_| format!("Could not fetch models for '{}'.", provider.id))?;
  if !response.status().is_success() {
    return Err(format!("Model discovery for '{}' returned {}.", provider.id, response.status()).into());
  }
  let mut response: ModelsResponse =
    response.json().await.map_err(|_| format!("Invalid model discovery response for '{}'.", provider.id))?;
  match (provider.adapter, response.data.as_mut_slice(), capabilities) {
    (ChatAdapter::LlamaCpp, [model], Some(props)) => apply_llama_properties(model, &props),
    (ChatAdapter::Omlx, models, Some(status)) => apply_omlx_status(models, &status),
    _ => {}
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
  fn omlx_status_matches_visible_aliases_without_sharing_levels_between_models() {
    let mut response: ModelsResponse = serde_json::from_value(json!({"data":[
      {"id":"public","max_model_len":4096},{"id":"other"},{"id":"plain"}
    ]}))
    .unwrap();
    apply_omlx_status(
      &mut response.data,
      &json!({"models":[
        {"id":"hidden","model_alias":"public","is_hidden":true,"reasoning_levels":["max"]},
        {"id":"physical","model_alias":"public","reasoning_levels":["off","low","high","xhigh"]},
        {"id":"other","reasoning_levels":["low","high","max"]},
        {"id":"absent","reasoning_levels":["low"]}
      ]}),
    );
    let provider = provider(ChatAdapter::Omlx);
    let models: Vec<_> = response.data.into_iter().filter_map(|model| model_info(&provider, model)).collect();
    assert_eq!(models.len(), 3);
    assert_eq!(models[0].reasoning_efforts, ["none", "low", "high", "xhigh"]);
    assert_eq!(models[0].context_length, Some(4096));
    assert_eq!(models[1].reasoning_efforts, ["low", "high", "max"]);
    assert!(models[2].reasoning_efforts.is_empty());
    assert!(models[2].generation_parameters.contains(&GenerationParameter::Temperature));
  }

  #[test]
  fn openrouter_uses_advertised_parameters_and_distinguishes_null_from_missing_efforts() {
    let info = |reasoning: Value| {
      let model = serde_json::from_value(json!({
        "id":"vendor/model","supported_parameters":["tools","temperature","top_k","reasoning","thinking_budget"],
        "default_parameters":{"temperature":0.7,"top_p":0.9,"top_k":20},
        "reasoning":reasoning
      }))
      .unwrap();
      model_info(&provider(ChatAdapter::Openrouter), model).unwrap()
    };
    let model = info(json!({"supported_efforts":null}));
    assert_eq!(model.reasoning_efforts, super::super::REASONING_EFFORTS);
    assert!(!super::super::chat_defaults_to_high(&model));
    assert_eq!(model.generation_parameters, [GenerationParameter::Temperature, GenerationParameter::TopK]);
    assert_eq!(serde_json::to_value(model.generation_defaults).unwrap(), json!({"temperature":0.7,"topK":20}));
    assert!(info(json!({})).reasoning_efforts.is_empty());
    assert!(info(json!({"supported_efforts":[]})).reasoning_efforts.is_empty());
    let mandatory = info(json!({"supported_efforts":null,"mandatory":true}));
    assert!(!mandatory.reasoning_efforts.iter().any(|e| e == "none"));
    assert_eq!(info(json!({"supported_efforts":["low","max"]})).reasoning_efforts, ["low", "max"]);
  }

  #[test]
  fn dwarfstar_capabilities_are_filtered_directly_and_through_the_gateway() {
    for gateway in [false, true] {
      let mut provider = provider(if gateway { ChatAdapter::LlamaCpp } else { ChatAdapter::Dwarfstar4 });
      provider.builtin_gpu_tools = gateway;
      let mut model = json!({"id":"shared","gpu_tools_adapter":"dwarfstar4",
        "supported_parameters":["tools","top_p","seed","reasoning_effort","thinking_budget","other"]});
      let info = model_info(&provider, serde_json::from_value(model.clone()).unwrap()).unwrap();
      assert_eq!(info.adapter, ChatAdapter::Dwarfstar4);
      assert_eq!(info.generation_parameters, [GenerationParameter::TopP, GenerationParameter::Seed]);
      assert!(info.reasoning_efforts.is_empty());
      model["reasoning"] = json!({"supported_efforts":["low","max"]});
      let advertised = model_info(&provider, serde_json::from_value(model).unwrap()).unwrap();
      assert_eq!(advertised.reasoning_efforts, ["low", "max"]);
    }
  }
}

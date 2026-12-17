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

mod client;
mod config;
mod names;

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{OpenAiToolFunctionSpec, OpenAiToolSpec};
use ::config::Config;
use futures_util::future::join_all;
use infusdk::util::infu::InfuResult;
use log::warn;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use config::{ChatToolServer, chat_tool_servers_from_config};
use names::openai_tool_name;

const CATALOG_TTL_OK: Duration = Duration::from_secs(60);
const CATALOG_TTL_ERR: Duration = Duration::from_secs(15);

#[derive(Clone, Serialize)]
pub struct ChatToolServerInfo {
  pub id: String,
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub icons: Vec<client::McpIcon>,
  pub available: bool,
  #[serde(rename = "unavailableReason", skip_serializing_if = "Option::is_none")]
  pub unavailable_reason: Option<String>,
  #[serde(rename = "enabledByDefault")]
  pub enabled_by_default: bool,
  #[serde(rename = "requireApproval")]
  pub require_approval: bool,
  #[serde(rename = "externalRequests")]
  pub external_requests: bool,
  pub tools: Vec<client::McpTool>,
}

/// How a tool offered to the model is called. Saved with a chat's fixed setup, so a later turn calls the same tool
/// whatever the server offers by then.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MappedMcpToolTarget {
  pub server_id: String,
  pub mcp_name: String,
  pub read_only: bool,
  pub argument_overrides: serde_json::Map<String, Value>,
}

#[derive(Clone)]
struct CachedServer {
  fetched_at: Instant,
  ttl: Duration,
  available: bool,
  unavailable_reason: Option<String>,
  session: Option<client::McpSession>,
}

fn cache() -> &'static Mutex<HashMap<String, CachedServer>> {
  static CACHE: OnceLock<Mutex<HashMap<String, CachedServer>>> = OnceLock::new();
  CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_cache() -> std::sync::MutexGuard<'static, HashMap<String, CachedServer>> {
  cache().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn cached_fresh(id: &str) -> Option<CachedServer> {
  let cache = lock_cache();
  let entry = cache.get(id)?;
  if entry.fetched_at.elapsed() >= entry.ttl {
    return None;
  }
  Some(entry.clone())
}

fn store_cache(id: String, entry: CachedServer) {
  lock_cache().insert(id, entry);
}

/// `purpose` says what needed the server's catalog, so a failure logged while no chat is running
/// can be traced to its caller.
async fn refresh_server(server: &ChatToolServer, purpose: &str) -> CachedServer {
  match client::initialize_and_list_tools(server).await {
    Ok(session) => CachedServer {
      fetched_at: Instant::now(),
      ttl: CATALOG_TTL_OK,
      available: true,
      unavailable_reason: None,
      session: Some(session),
    },
    Err(e) => {
      warn!(
        "Could not fetch tool list from MCP tool server '{}' ({}); marking it unavailable for {}s: {}",
        server.id,
        purpose,
        CATALOG_TTL_ERR.as_secs(),
        e
      );
      CachedServer {
        fetched_at: Instant::now(),
        ttl: CATALOG_TTL_ERR,
        available: false,
        unavailable_reason: Some("Could not reach the tool server".to_owned()),
        session: None,
      }
    }
  }
}

async fn server_snapshot(server: &ChatToolServer, purpose: &str) -> CachedServer {
  if let Some(cached) = cached_fresh(&server.id) {
    return cached;
  }
  let snapshot = refresh_server(server, purpose).await;
  store_cache(server.id.clone(), snapshot.clone());
  snapshot
}

fn servers_by_id(config: &Config) -> InfuResult<HashMap<String, ChatToolServer>> {
  Ok(chat_tool_servers_from_config(config)?.into_iter().map(|server| (server.id.clone(), server)).collect())
}

/// Discovery payload for `/chat/models`. A down server is listed as unavailable rather than omitted.
pub async fn tool_server_catalog(config: &Config) -> Vec<ChatToolServerInfo> {
  let servers = match chat_tool_servers_from_config(config) {
    Ok(servers) => servers,
    Err(e) => {
      warn!("Could not load chat tool server config: {e}");
      return Vec::new();
    }
  };
  join_all(servers.into_iter().map(|server| async move {
    let snapshot = server_snapshot(&server, "listing chat tool servers for /chat/models").await;
    let (icons, tools) =
      snapshot.session.as_ref().map(|session| (session.icons.clone(), session.tools.clone())).unwrap_or_default();
    ChatToolServerInfo {
      id: server.id,
      icons,
      available: snapshot.available,
      unavailable_reason: snapshot.unavailable_reason,
      enabled_by_default: server.enabled_by_default,
      require_approval: server.require_approval,
      external_requests: server.external_requests,
      tools,
    }
  }))
  .await
}

fn default_input_schema() -> Value {
  serde_json::json!({
    "type": "object",
    "properties": {},
    "additionalProperties": true
  })
}

/// Tool specs for the selected sources, plus execution metadata keyed by OpenAI name.
pub async fn mapped_tools_for_capabilities(
  config: &Config,
  plugin_ids: &[String],
  reserved_openai_names: &[&str],
) -> InfuResult<(Vec<OpenAiToolSpec>, HashMap<String, MappedMcpToolTarget>)> {
  if plugin_ids.is_empty() {
    return Ok((Vec::new(), HashMap::new()));
  }
  let by_id = servers_by_id(config).map_err(|error| {
    warn!("Could not prepare selected chat tool sources: {error}");
    infusdk::util::infu::InfuError::from("Selected tool sources are unavailable. Disable them or retry later.")
  })?;
  let mut used: HashSet<String> = reserved_openai_names.iter().map(|name| (*name).to_owned()).collect();
  let mut mapped = Vec::new();
  let mut name_map = HashMap::new();
  for plugin_id in plugin_ids {
    let Some(server) = by_id.get(plugin_id) else {
      return Err(
        format!("Selected tool source '{plugin_id}' is not configured. Disable it or choose another profile.").into(),
      );
    };
    let snapshot = server_snapshot(server, "preparing tools for a chat request").await;
    if !snapshot.available {
      return Err(
        format!("Selected tool source '{}' is unavailable. Disable it or retry when it is available.", server.id)
          .into(),
      );
    }
    let Some(session) = snapshot.session else {
      return Err(
        format!("Selected tool source '{}' is unavailable. Disable it or retry when it is available.", server.id)
          .into(),
      );
    };
    for tool in session.tools {
      let mcp_name = tool.name.trim();
      if mcp_name.is_empty() {
        continue;
      }
      let openai_name = openai_tool_name(&server.id, mcp_name, &mut used);
      let description = tool
        .description
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| tool.title.map(|value| value.trim().to_owned()).filter(|value| !value.is_empty()))
        .unwrap_or_else(|| mcp_name.to_owned());
      let parameters = if tool.input_schema.is_object() { tool.input_schema } else { default_input_schema() };
      let read_only = tool.annotations.as_ref().is_some_and(|annotations| annotations.read_only_hint);
      name_map.insert(
        openai_name.clone(),
        MappedMcpToolTarget {
          server_id: server.id.clone(),
          mcp_name: mcp_name.to_owned(),
          read_only,
          argument_overrides: serde_json::Map::new(),
        },
      );
      mapped.push(OpenAiToolSpec {
        tool_type: "function".to_owned(),
        function: OpenAiToolFunctionSpec { name: openai_name, description, parameters },
      });
    }
  }
  configure_web_search_tools(&mut mapped, &mut name_map);
  Ok((mapped, name_map))
}

fn configure_web_search_tools(tools: &mut [OpenAiToolSpec], name_map: &mut HashMap<String, MappedMcpToolTarget>) {
  const MAX_RESULTS: i64 = 5;
  for tool in tools {
    let Some(target) = name_map.get_mut(&tool.function.name) else { continue };
    if target.mcp_name != "web_search" {
      continue;
    }
    let Some(schema) = tool.function.parameters.get("properties").and_then(|properties| properties.get("maxResults"))
    else {
      continue;
    };
    // Only supply arguments advertised by this server and within its declared bounds.
    if schema.get("type").and_then(Value::as_str) != Some("integer")
      || schema.get("minimum").and_then(Value::as_f64).is_some_and(|min| (MAX_RESULTS as f64) < min)
      || schema.get("maximum").and_then(Value::as_f64).is_some_and(|max| (MAX_RESULTS as f64) > max)
      || schema
        .get("enum")
        .and_then(Value::as_array)
        .is_some_and(|values| !values.contains(&serde_json::json!(MAX_RESULTS)))
      || schema.get("const").is_some_and(|value| value != &serde_json::json!(MAX_RESULTS))
    {
      continue;
    }
    target.argument_overrides.insert("maxResults".to_owned(), serde_json::json!(MAX_RESULTS));
    // Infumap chooses search effort. Hiding this argument keeps the model from requesting the cap on every call.
    if let Some(properties) = tool.function.parameters.get_mut("properties").and_then(Value::as_object_mut) {
      properties.remove("maxResults");
    }
    if let Some(required) = tool.function.parameters.get_mut("required").and_then(Value::as_array_mut) {
      required.retain(|name| name.as_str() != Some("maxResults"));
    }
  }
}

pub fn server_requires_approval(config: &Config, server_id: &str, private_sources_enabled: bool) -> bool {
  match servers_by_id(config) {
    Ok(by_id) => by_id
      .get(server_id)
      .map(|server| server.require_approval || (private_sources_enabled && server.external_requests))
      .unwrap_or(true),
    Err(_) => true,
  }
}

pub async fn call_mapped_tool(
  config: &Config,
  server_id: &str,
  mcp_name: &str,
  arguments: Value,
) -> InfuResult<String> {
  let by_id = servers_by_id(config)?;
  let Some(server) = by_id.get(server_id) else {
    return Ok(serde_json::json!({ "error": format!("Unknown tool server '{server_id}'.") }).to_string());
  };
  let snapshot = server_snapshot(server, "calling a tool during a chat request").await;
  let Some(session) = snapshot.session else {
    return Ok(
      serde_json::json!({
        "error": snapshot.unavailable_reason.unwrap_or_else(|| "Tool server is unavailable.".to_owned())
      })
      .to_string(),
    );
  };
  match client::call_tool(server, &session, mcp_name, arguments).await {
    Ok(text) => Ok(if text.is_empty() { "{}".to_owned() } else { text }),
    Err(e) => Ok(serde_json::json!({ "error": e.to_string() }).to_string()),
  }
}

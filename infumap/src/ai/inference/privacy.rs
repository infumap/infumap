// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! An isolated GPU tools request for one round of outgoing disclosures.

use std::time::Duration;

use config::Config;
use infusdk::util::infu::InfuResult;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::backend::judge_endpoint;

const TIMEOUT: Duration = Duration::from_secs(90);
const MAX_RESPONSE_BYTES: usize = 128 * 1024;
const SYSTEM: &str = include_str!("privacy_prompt.txt");

/// Only the raw current instruction belongs here. Chat wire messages can include
/// attachment text, skill snapshots, page context and another model's reasoning.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewContext<'a> {
  pub user_instruction: String,
  pub work_instruction: Option<&'a str>,
  pub has_prior_turns: bool,
  pub has_attachments: bool,
  pub has_workspace_access: bool,
  pub has_work_inputs: bool,
  #[serde(flatten)]
  pub choices: ReviewChoices,
}

/// Reload before each batch so revocation and account edits apply during long runs.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewChoices {
  pub privacy_preferences: String,
  pub authorized_topics: Vec<String>,
}

#[derive(Serialize)]
pub(super) struct Proposal<'a> {
  pub id: usize,
  pub destination: &'a str,
  pub tool: &'a str,
  pub arguments: &'a Value,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Action {
  Allow,
  Ask,
  Deny,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Verdict {
  id: usize,
  pub decision: Action,
  pub reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
  decisions: Vec<Verdict>,
}

fn parse_response(body: &[u8], count: usize) -> InfuResult<Vec<Verdict>> {
  let response: Value = serde_json::from_slice(body)?;
  let Some([choice]) = response["choices"].as_array().map(Vec::as_slice) else {
    return Err("Expected one review result.".into());
  };
  let message = &choice["message"];
  if !response["error"].is_null()
    || choice["finish_reason"] != "stop"
    || message["role"] != "assistant"
    || !message["refusal"].is_null()
    || !message["function_call"].is_null()
    || !(message["tool_calls"].is_null() || message["tool_calls"] == json!([]))
  {
    return Err("Incomplete or invalid privacy review.".into());
  }
  let Review { mut decisions } = serde_json::from_str(message["content"].as_str().ok_or("Missing review content.")?)?;
  // IDs are dense server-assigned indexes. Reject the entire batch on a missing,
  // repeated or unexpected ID, before allowing even the first call to run.
  decisions.sort_unstable_by_key(|verdict| verdict.id);
  if decisions.len() != count
    || decisions.iter().enumerate().any(|(i, verdict)| {
      verdict.id != i
        || verdict.reason.trim().is_empty()
        || verdict.reason.chars().count() > 512
        || verdict.reason.chars().any(char::is_control)
    })
  {
    return Err("Invalid privacy decisions.".into());
  }
  Ok(decisions)
}

async fn request(
  config: &Config,
  context: &ReviewContext<'_>,
  earlier_tools: &[&str],
  proposals: &[Proposal<'_>],
) -> InfuResult<Vec<Verdict>> {
  let endpoint = judge_endpoint(config).await?;
  let input = json!({ "context": context, "earlierTools": earlier_tools, "requests": proposals });
  // Use the same non-streaming JSON mode as GPU image extraction. Do not append
  // this exchange to a chat, expose reasoning, follow redirects or run tools.
  let payload = json!({
    "model": endpoint.model,
    "stream": false,
    "messages": [
      { "role": "system", "content": SYSTEM },
      { "role": "user", "content": input.to_string() },
    ],
    "temperature": 0,
    "max_tokens": (128 + 160 * proposals.len()).min(8192),
    "reasoning_effort": "none",
    "chat_template_kwargs": { "enable_thinking": false },
    "response_format": { "type": "json_object" },
  });
  let mut response = reqwest::Client::builder()
    .redirect(reqwest::redirect::Policy::none())
    .connect_timeout(endpoint.connect_timeout)
    .build()
    .map_err(|_| "Could not initialize the privacy review client.")?
    .post(endpoint.url)
    .json(&payload)
    .send()
    .await
    .map_err(|_| "Privacy review request failed.")?;
  if !response.status().is_success() {
    return Err("GPU tools rejected the privacy review.".into());
  }
  let mut body = Vec::new();
  while let Some(chunk) = response.chunk().await.map_err(|_| "Could not read privacy review.")? {
    if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
      return Err("Privacy review response is too large.".into());
    }
    body.extend_from_slice(&chunk);
  }
  parse_response(&body, proposals.len())
}

pub(super) async fn review(
  config: &Config,
  context: &ReviewContext<'_>,
  earlier_tools: &[&str],
  proposals: &[Proposal<'_>],
) -> Vec<Verdict> {
  let failure = match tokio::time::timeout(TIMEOUT, request(config, context, earlier_tools, proposals)).await {
    Ok(Ok(decisions)) => return decisions,
    Ok(Err(_)) => "GPU tools could not complete a valid privacy review.",
    Err(_) => "The GPU tools privacy review timed out.",
  };
  require_approval(proposals.len(), failure)
}

pub(super) fn require_approval(count: usize, failure: &str) -> Vec<Verdict> {
  // The normal approval path requires a human in chat and refuses unattended calls.
  // Never put an upstream error body or private configuration in a prompt.
  log::warn!("{failure} Requiring approval for {} external calls.", count);
  (0..count).map(|id| Verdict { id, decision: Action::Ask, reason: failure.to_owned() }).collect()
}

#[cfg(test)]
mod tests;

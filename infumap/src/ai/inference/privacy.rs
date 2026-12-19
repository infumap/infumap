// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! An isolated GPU tools request for one round of outgoing disclosures.

use std::time::Duration;

use config::Config;
use infusdk::util::infu::InfuResult;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::backend::{REVIEW_EFFORT, judge_endpoint};
use crate::query_configuration::MAX_TOPIC_BYTES;

// A non-streaming review can be silent through queueing and generation. Match the
// gateway's idle timeout and leave the token budget to the model server.
const REVIEW_READ_TIMEOUT: Duration = Duration::from_secs(30 * 60);
// Bound memory for untrusted response bodies, including separately returned reasoning.
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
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
  /// Reload before each batch so revocations apply during long runs.
  pub authorized_topics: Vec<String>,
}

#[derive(Serialize)]
pub(super) struct Proposal<'a> {
  pub id: usize,
  pub destination: &'a str,
  pub tool: &'a str,
  pub arguments: &'a Value,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Action {
  Allow,
  Ask,
}

// Older chat transcripts and work logs can record a denial. Keep it out of
// the live response schema so a new review can never deny a call outright.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RecordedAction {
  Allow,
  Ask,
  Deny,
}

/// Keep the actual request so prompt and parameter changes never rewrite the history
/// shown in a review. Only failed reviews need the provider's reply.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PrivacyReview {
  pub round: usize,
  pub duration_ms: u64,
  pub request: Option<Value>,
  /// Preserve usage recorded by older versions when copying a transcript.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub usage: Option<Value>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub http_status: Option<u16>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub response: Option<Value>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub error: Option<String>,
  pub calls: Vec<ReviewedCall>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewedCall {
  // The index in this list is the server-assigned request ID. The chat call ID
  // is for linking to the corresponding tool in the UI only.
  pub call_id: String,
  pub decision: RecordedAction,
  pub reason: String,
  pub approval: Option<ReviewApproval>,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReviewApproval {
  Required,
  Approved,
  Declined,
  TimedOut,
  Unavailable,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Verdict {
  id: usize,
  pub decision: Action,
  pub reason: String,
  pub suggested_topic: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
  decisions: Vec<Verdict>,
}

fn parse_response(response: &Value, count: usize) -> InfuResult<Vec<Verdict>> {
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
  for verdict in &mut decisions {
    // Suggestions become button text. Discard an unusable label without losing the approval prompt.
    verdict.suggested_topic = verdict
      .suggested_topic
      .take()
      .filter(|topic| {
        verdict.decision == Action::Ask
          && topic.len() <= MAX_TOPIC_BYTES
          && topic.chars().any(char::is_alphanumeric)
          && topic.chars().all(|c| c.is_alphanumeric() || " -–'’(),/+".contains(c))
      })
      .map(|topic| topic.trim().to_owned());
  }
  Ok(decisions)
}

async fn request(
  config: &Config,
  context: &ReviewContext<'_>,
  earlier_tools: &[&str],
  proposals: &[Proposal<'_>],
  trace: &mut PrivacyReview,
) -> InfuResult<Vec<Verdict>> {
  let endpoint = judge_endpoint(config).await?;
  let input = json!({ "context": context, "earlierTools": earlier_tools, "requests": proposals });
  // Record the JSON payload only, never transport headers, credentials or the endpoint URL.
  let payload = json!({
    "model": endpoint.model,
    "stream": false,
    "messages": [
      { "role": "system", "content": SYSTEM },
      { "role": "user", "content": input.to_string() },
    ],
    "temperature": 0,
    "reasoning_effort": REVIEW_EFFORT,
    "chat_template_kwargs": { "enable_thinking": true },
    "response_format": { "type": "json_object" },
  });
  let request = reqwest::Client::builder()
    .redirect(reqwest::redirect::Policy::none())
    .connect_timeout(endpoint.connect_timeout)
    .read_timeout(REVIEW_READ_TIMEOUT)
    .build()
    .map_err(|_| "Could not initialize the privacy review client.")?
    .post(endpoint.url)
    .json(&payload);
  trace.request = Some(payload);
  let mut response = request.send().await.map_err(|_| "Privacy review request failed.")?;
  trace.http_status = Some(response.status().as_u16());
  let mut body = Vec::new();
  while let Some(chunk) = response.chunk().await.map_err(|_| "Could not read privacy review.")? {
    if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
      return Err("Privacy review response is too large.".into());
    }
    body.extend_from_slice(&chunk);
  }
  let reply = trace.response.insert(
    serde_json::from_slice(&body).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned())),
  );
  if !response.status().is_success() {
    return Err("GPU tools rejected the privacy review.".into());
  }
  let decisions = parse_response(reply, proposals.len())?;
  trace.response = None;
  trace.http_status = None;
  Ok(decisions)
}

pub(super) async fn review(
  config: &Config,
  context: &ReviewContext<'_>,
  earlier_tools: &[&str],
  proposals: &[Proposal<'_>],
  trace: &mut PrivacyReview,
) -> Vec<Verdict> {
  let failure = match request(config, context, earlier_tools, proposals, trace).await {
    Ok(decisions) => return decisions,
    Err(_) if trace.request.is_none() => "Could not prepare the GPU tools privacy review.",
    Err(_) if trace.http_status.is_none() => "Could not reach the GPU tools privacy reviewer.",
    Err(_) if trace.response.is_none() => "The GPU tools review was incomplete or too large.",
    Err(_) => "GPU tools could not complete a valid privacy review.",
  };
  require_approval(trace, proposals.len(), failure)
}

pub(super) fn require_approval(trace: &mut PrivacyReview, count: usize, failure: &str) -> Vec<Verdict> {
  trace.error = Some(failure.to_owned());
  // The normal approval path requires a human in chat and refuses unattended calls.
  // Never put an upstream error body or private configuration in a prompt.
  log::warn!("{failure} Requiring approval for {} external calls.", count);
  (0..count)
    .map(|id| Verdict { id, decision: Action::Ask, reason: failure.to_owned(), suggested_topic: None })
    .collect()
}

#[cfg(test)]
mod tests;

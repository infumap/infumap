// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Display data for one inference request. Never included in the messages sent to a provider.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::backend::{ChatEndpoint, ChatReasoning};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResponseInfo {
  pub provider: String,
  pub model: String,
  pub effort: Option<String>,
  #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
  pub generation: crate::query_configuration::GenerationSettings,
  pub context_length: Option<i64>,
  pub finish_reason: Option<String>,
  pub prompt_tokens: Option<i64>,
  pub cached_tokens: Option<i64>,
  pub completion_tokens: Option<i64>,
  pub reasoning_tokens: Option<i64>,
  pub prefill_tps: Option<f64>,
  pub generation_tps: Option<f64>,
  pub first_token_ms: Option<u64>,
  pub first_answer_ms: Option<u64>,
  pub last_token_ms: Option<u64>,
  pub duration_ms: Option<u64>,
}

impl ResponseInfo {
  pub(super) fn new(endpoint: &ChatEndpoint) -> Self {
    Self {
      provider: endpoint.label.clone(),
      model: endpoint.model.clone(),
      generation: endpoint.generation.clone(),
      effort: match endpoint.reasoning {
        ChatReasoning::ModelDefault => None,
        ChatReasoning::Disabled => Some("none".into()),
        ChatReasoning::Effort(effort) => Some(effort.into()),
      },
      context_length: endpoint.context_length,
      ..Self::default()
    }
  }

  // Some servers send timings on the finish chunk and usage in a separate event with no choices.
  // Read only known scalar fields. A vendor extension of an unexpected type must not break the chat.
  pub(super) fn observe(&mut self, model: &Value, usage: &Value, timings: &Value) {
    if let Some(name) = model.as_str().filter(|s| !s.trim().is_empty() && *s != "default" && s.len() <= 512)
      && self.model != name
    {
      self.model = name.to_owned();
    }
    // A value outside JavaScript's safe integer range would invalidate the entire stream event.
    let count = |n: &Value| n.as_i64().filter(|n| (0..(1 << 53)).contains(n));
    let rate = |n: &Value| n.as_f64().filter(|n| n.is_finite() && *n > 0.0);
    if usage.is_object() {
      self.prompt_tokens = count(&usage["prompt_tokens"]).or(self.prompt_tokens);
      self.completion_tokens = count(&usage["completion_tokens"]).or(self.completion_tokens);
      self.cached_tokens = count(&usage["prompt_tokens_details"]["cached_tokens"]).or(self.cached_tokens);
      self.reasoning_tokens = count(&usage["completion_tokens_details"]["reasoning_tokens"]).or(self.reasoning_tokens);
      self.prefill_tps = rate(&usage["prompt_tokens_per_second"]).or(self.prefill_tps);
      self.generation_tps = rate(&usage["generation_tokens_per_second"]).or(self.generation_tps);
    }
    if timings.is_object() {
      let per_second = |tokens: &Value, ms: &Value| {
        let speed = rate(tokens)? * 1000.0 / rate(ms)?;
        speed.is_finite().then_some(speed)
      };
      self.cached_tokens = count(&timings["cache_n"]).or(self.cached_tokens);
      self.prefill_tps = rate(&timings["prompt_per_second"])
        .or_else(|| per_second(&timings["prompt_n"], &timings["prompt_ms"]))
        .or(self.prefill_tps);
      self.generation_tps = rate(&timings["predicted_per_second"])
        .or_else(|| per_second(&timings["predicted_n"], &timings["predicted_ms"]))
        .or(self.generation_tps);
    }
  }

  // Use one timestamp per transport read. Several events buffered in one read provide no
  // evidence of generation speed, even if delivering them to subscribers takes time.
  pub(super) fn output(&mut self, elapsed_ms: u64, answer: bool) {
    self.first_token_ms.get_or_insert(elapsed_ms);
    self.last_token_ms = Some(elapsed_ms);
    if answer {
      self.first_answer_ms.get_or_insert(elapsed_ms);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn invalid_extensions_are_ignored_and_server_durations_use_processed_counts() {
    let mut info = ResponseInfo::default();
    let usage = json!({
      "prompt_tokens":125, "completion_tokens":20, "prompt_tokens_details":{"cached_tokens":100},
      "prompt_tokens_per_second":"n/a", "generation_tokens_per_second":-1,
      "completion_tokens_details":{"reasoning_tokens":9007199254740992_i64}
    });
    let timings = json!({"prompt_n":25,"prompt_ms":50,"predicted_n":20,"predicted_ms":0});
    info.observe(&Value::Null, &usage, &timings);
    assert_eq!(info.prefill_tps, Some(500.0));
    assert_eq!(info.reasoning_tokens, None);
    assert_eq!(info.generation_tps, None);
  }
}

// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! The activity shown for both a chat turn and a work item run.

use crate::ai::inference::{OpenAiToolCall, tool_call_arguments_value};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One model round, in the shape of the client's `QueryChatActivityModelRound`.
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ActivityRound {
  pub(crate) number: usize,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) info: Option<crate::ai::inference::ResponseInfo>,
  #[serde(rename = "privacyReview", default, skip_serializing_if = "Option::is_none")]
  pub(crate) privacy_review: Option<crate::ai::inference::PrivacyReview>,
  #[serde(default)]
  pub(crate) reasoning: String,
  #[serde(default)]
  pub(crate) answer: String,
  #[serde(rename = "toolCalls", default)]
  pub(crate) tool_calls: Vec<ActivityToolCall>,
  pub(crate) complete: bool,
}

/// One tool call, in the shape of the client's `QueryChatActivityToolCall`.
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ActivityToolCall {
  #[serde(rename = "callId")]
  pub(crate) call_id: String,
  pub(crate) name: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) source: Option<String>,
  pub(crate) status: ActivityToolCallStatus,
  #[serde(default)]
  pub(crate) summary: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) arguments: Option<Value>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) query: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) url: Option<String>,
  #[serde(rename = "durationMs", default, skip_serializing_if = "Option::is_none")]
  pub(crate) duration_ms: Option<u64>,
  #[serde(rename = "resultPreview", default, skip_serializing_if = "Option::is_none")]
  pub(crate) result_preview: Option<Value>,
  /// What a write call awaiting approval would do. Dropped once it is decided, so a transcript never keeps one.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) preview: Option<Value>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActivityToolCallStatus {
  Running,
  Complete,
  AwaitingApproval,
}

impl ActivityToolCall {
  /// Use the same object as an executed call, retaining malformed input when that caused a refusal.
  pub(crate) fn model_arguments(call: &OpenAiToolCall) -> Value {
    tool_call_arguments_value(call).ok().filter(Value::is_object).unwrap_or_else(|| call.function.arguments.clone())
  }

  pub(crate) fn from_call(call: &OpenAiToolCall) -> Self {
    Self {
      call_id: call.id.clone(),
      name: call.function.name.clone(),
      source: None,
      status: ActivityToolCallStatus::Complete,
      summary: None,
      arguments: Some(call.function.arguments.clone()),
      query: None,
      url: None,
      duration_ms: None,
      result_preview: None,
      preview: None,
    }
  }
}

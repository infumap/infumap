// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! The activity shown for both a chat turn and a work item run.

use crate::ai::inference::OpenAiToolCall;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One model round, in the shape of the client's `QueryChatActivityModelRound`.
#[derive(Clone, Deserialize, Serialize)]
pub(super) struct ActivityRound {
  pub(super) number: usize,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) info: Option<crate::ai::inference::ResponseInfo>,
  #[serde(rename = "privacyReview", default, skip_serializing_if = "Option::is_none")]
  pub(super) privacy_review: Option<crate::ai::inference::PrivacyReview>,
  #[serde(default)]
  pub(super) reasoning: String,
  #[serde(default)]
  pub(super) answer: String,
  #[serde(rename = "toolCalls", default)]
  pub(super) tool_calls: Vec<ActivityToolCall>,
  pub(super) complete: bool,
}

/// One tool call, in the shape of the client's `QueryChatActivityToolCall`.
#[derive(Clone, Deserialize, Serialize)]
pub(super) struct ActivityToolCall {
  #[serde(rename = "callId")]
  pub(super) call_id: String,
  pub(super) name: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) source: Option<String>,
  pub(super) status: ActivityToolCallStatus,
  #[serde(default)]
  pub(super) summary: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) arguments: Option<Value>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) query: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) url: Option<String>,
  #[serde(rename = "durationMs", default, skip_serializing_if = "Option::is_none")]
  pub(super) duration_ms: Option<u64>,
  #[serde(rename = "resultPreview", default, skip_serializing_if = "Option::is_none")]
  pub(super) result_preview: Option<Value>,
  /// What a write call awaiting approval would do. Dropped once it is decided, so a transcript never keeps one.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) preview: Option<Value>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ActivityToolCallStatus {
  Running,
  Complete,
  AwaitingApproval,
}

impl ActivityToolCall {
  pub(super) fn from_call(call: &OpenAiToolCall) -> Self {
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

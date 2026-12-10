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

//! One model request with no tool loop and nobody watching: a system message, a user message, and one tool the model
//! must call to give its answer. Work items run through this, on the same provider code as chat.

use config::Config;
use serde_json::Value;

use super::backend::{ChatModelSelection, resolve_chat_endpoint};
use super::{
  ChatProgressReporter, OpenAiChatMessage, OpenAiToolFunctionSpec, OpenAiToolSpec, chat_completion_payload,
  completed_model_round, new_chat_request_id, send_chat_completion, tool_call_arguments_value, without_thinking,
};

pub struct OneShotRequest {
  pub system: String,
  pub user: String,
  /// The tool the answer comes back through. The request sets `tool_choice: "required"`.
  pub tool_name: &'static str,
  pub tool_description: &'static str,
  pub tool_parameters: Value,
}

pub struct OneShotReply {
  /// The reply's text with any reasoning removed, if there is any left.
  pub text: Option<String>,
  /// Each tool call's name, and its arguments or why they couldn't be read.
  pub tool_calls: Vec<(String, Result<Value, String>)>,
  /// The reply as it came, for a log.
  pub raw: Value,
}

pub struct OneShotOutcome {
  /// The request body as sent, for a log: none if it failed before it was built.
  pub request: Option<Value>,
  pub reply: Result<OneShotReply, String>,
}

pub async fn one_shot(config: &Config, selection: &ChatModelSelection, request: OneShotRequest) -> OneShotOutcome {
  let endpoint = match resolve_chat_endpoint(config, selection).await {
    Ok(endpoint) => endpoint,
    Err(e) => return OneShotOutcome { request: None, reply: Err(e.to_string()) },
  };
  let messages = [OpenAiChatMessage::text("system", request.system), OpenAiChatMessage::text("user", request.user)];
  let tools = [OpenAiToolSpec {
    tool_type: "function".to_owned(),
    function: OpenAiToolFunctionSpec {
      name: request.tool_name.to_owned(),
      description: request.tool_description.to_owned(),
      parameters: request.tool_parameters,
    },
  }];
  let payload = chat_completion_payload(&endpoint, &messages, &tools, Some("required"));
  let logged_request = serde_json::to_value(&payload).ok();
  let progress = ChatProgressReporter::unobserved(new_chat_request_id());
  let reply = async {
    let message = send_chat_completion(&endpoint, &payload, 0, &progress).await.map_err(|e| e.to_string())?;
    let raw = serde_json::to_value(&message).unwrap_or(Value::Null);
    let completed = completed_model_round(&endpoint, message, 0, 0).map_err(|e| e.to_string())?;
    let text = completed
      .assistant_message
      .content
      .as_deref()
      .map(|content| without_thinking(content).trim().to_owned())
      .filter(|text| !text.is_empty());
    let tool_calls = completed
      .tool_calls
      .iter()
      .map(|call| (call.function.name.clone(), tool_call_arguments_value(call).map_err(|e| e.to_string())))
      .collect();
    Ok(OneShotReply { text, tool_calls, raw })
  }
  .await;
  OneShotOutcome { request: logged_request, reply }
}

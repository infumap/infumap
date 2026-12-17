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

//! Optional local diagnostics. Each caller chooses a request id and, for a continuing conversation, a stable id.

use log::warn;
use once_cell::sync::Lazy;
use serde::Serialize;
use serde_json::Value;
use std::io::Write as _;
use std::sync::{Mutex, OnceLock};

use super::{OpenAiChatCompletionRequest, OpenAiChatMessage, OpenAiToolCall, OpenAiToolSpec};

pub(crate) static LLM_LOG_ENABLED: Lazy<bool> =
  Lazy::new(|| std::env::var("INFUMAP_LLM_LOG").is_ok_and(|value| value == "1"));
const LLM_LOG_PATH: &str = "/tmp/llm.txt";

fn text_char_count(text: &str) -> usize {
  text.chars().count()
}

fn message_content_chars(message: &OpenAiChatMessage) -> usize {
  message.content.as_deref().map(text_char_count).unwrap_or(0)
}

fn message_reasoning_chars(message: &OpenAiChatMessage) -> usize {
  message.reasoning_content.as_deref().map(text_char_count).unwrap_or(0)
}

pub(crate) fn error_chain_for_log(error: &dyn std::error::Error) -> String {
  let mut result = error.to_string();
  let mut source_maybe = error.source();
  while let Some(source) = source_maybe {
    result.push_str(": ");
    result.push_str(&source.to_string());
    source_maybe = source.source();
  }
  result
}

pub(crate) fn reqwest_error_for_log(error: &reqwest::Error) -> String {
  let mut kinds = Vec::new();
  if error.is_timeout() {
    kinds.push("timeout");
  }
  if error.is_connect() {
    kinds.push("connect");
  }
  if error.is_builder() {
    kinds.push("builder");
  }
  if error.is_redirect() {
    kinds.push("redirect");
  }
  if error.is_status() {
    kinds.push("status");
  }
  if error.is_body() {
    kinds.push("body");
  }
  if error.is_decode() {
    kinds.push("decode");
  }
  let kind_suffix = if kinds.is_empty() { "".to_owned() } else { format!(" [kind={}]", kinds.join(",")) };
  format!("{}{}", error_chain_for_log(error), kind_suffix)
}

/// Starts the LLM log over for a run. Earlier turns are not lost: history is sent as it was, so the run's first request,
/// logged in full, holds the whole conversation.
pub(crate) fn reset_llm_log() {
  if !*LLM_LOG_ENABLED {
    return;
  }
  if let Err(e) = std::fs::write(LLM_LOG_PATH, "") {
    warn!("Could not reset LLM log '{}': {}", LLM_LOG_PATH, e);
  }
}

/// A tool result's log heading: the call's arguments, which say which call it answers at a glance, and its id, which
/// matches it to the call in the response above. Only the log shows this.
pub(crate) fn tool_result_log_title(tool_call: &OpenAiToolCall, arguments: &Value) -> String {
  format!("TOOL RESULT {} {} ({})", tool_call.function.name, arguments, tool_call.id)
}

pub(crate) fn append_llm_log_section(title: &str, body: &str) {
  let body = pretty_llm_log_body(body);
  match std::fs::OpenOptions::new().create(true).append(true).open(LLM_LOG_PATH) {
    Ok(mut file) => {
      if let Err(e) = writeln!(file, "\n===== {} =====\n{}", title, body) {
        warn!("Could not write LLM log '{}': {}", LLM_LOG_PATH, e);
      }
    }
    Err(e) => warn!("Could not open LLM log '{}': {}", LLM_LOG_PATH, e),
  }
}

fn pretty_llm_log_body(body: &str) -> String {
  serde_json::from_str::<Value>(body)
    .and_then(|value| serde_json::to_string_pretty(&value))
    .unwrap_or_else(|_| body.to_owned())
}

pub(crate) fn append_llm_json_log_section<T: Serialize>(title: &str, value: &T) {
  let body =
    serde_json::to_string_pretty(value).unwrap_or_else(|e| format!("Could not serialize LLM log value: {}", e));
  append_llm_log_section(title, &body);
}

/// The last logged request of a chat, so the next request can be compared with it: within a run, to log only what
/// changed; on the next turn, to say whether the provider's prompt cache still covers the earlier prompt. Keyed by
/// the chat's query item, or by the request for a chat without one. Only the most recently logged chats are kept;
/// a chat that dropped out is logged in full without a comparison.
const LOGGED_LLM_REQUEST_CHATS: usize = 16;

struct LoggedLlmRequest {
  chat_id: String,
  request_id: String,
  llm_turn: usize,
  messages: Vec<Value>,
  tools: Value,
}

fn last_logged_llm_requests() -> &'static Mutex<Vec<LoggedLlmRequest>> {
  static LAST: OnceLock<Mutex<Vec<LoggedLlmRequest>>> = OnceLock::new();
  LAST.get_or_init(|| Mutex::new(Vec::new()))
}

/// The request as logged. Tool schemas are the same every round and rarely worth reading, so only their names are
/// kept, with a note if they changed. Within a run, messages already logged unchanged by the previous request are
/// replaced by a marker. The first request of a run is logged in full, since the log starts over for each run, with
/// a `cache` note comparing it with the last request of the chat's previous turn. Either way, if an earlier message
/// differs, the log says so: the prompt was rewritten and the provider's cache stops there.
pub(crate) fn llm_request_log_value(
  payload: &OpenAiChatCompletionRequest,
  chat_id: &str,
  request_id: &str,
  llm_turn: usize,
) -> Value {
  let mut value = serde_json::to_value(payload).unwrap_or(Value::Null);
  let tools = value.get("tools").cloned().unwrap_or(Value::Null);
  if let Some(logged_tools) = value.get_mut("tools") {
    let names = payload.tools.iter().map(|tool| tool.function.name.as_str()).collect::<Vec<_>>();
    *logged_tools = Value::String(format!("<omitted: {}>", names.join(", ")));
  }
  let messages = value.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
  let mut logged = last_logged_llm_requests().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
  let previous = logged.iter().position(|previous| previous.chat_id == chat_id).map(|index| logged.remove(index));
  if let Some(previous) = previous {
    let same = messages.iter().zip(&previous.messages).take_while(|(message, last)| message == last).count();
    let same_run = previous.request_id == request_id;
    let since =
      if same_run { format!("request {}", previous.llm_turn) } else { "the previous turn's last request".to_owned() };
    let rewritten = same < previous.messages.len();
    let tools_changed = previous.tools != tools;
    let mut notes = vec![];
    if same > 0 {
      notes.push(format!("messages 0–{} unchanged since {since}", same - 1));
    }
    if tools_changed {
      notes.push(format!(
        "tool definitions differ from {since}; most templates put them before the messages, so the cache stops at the start"
      ));
    }
    if rewritten {
      notes.push(format!("message {same} onwards differs, so the prompt was rewritten and the cache stops here"));
    } else if !same_run && !tools_changed {
      notes.push(format!("this request extends {since}, so a cache still holding that request covers all of it"));
    }
    let note = notes.join("; ");
    if same_run && same > 0 {
      let marker = std::iter::once(Value::String(format!("<{note}>")));
      value["messages"] = Value::Array(marker.chain(messages[same..].iter().cloned()).collect());
    } else if !notes.is_empty() {
      value["cache"] = Value::String(note);
    }
  }
  if logged.len() >= LOGGED_LLM_REQUEST_CHATS {
    logged.remove(0);
  }
  logged.push(LoggedLlmRequest {
    chat_id: chat_id.to_owned(),
    request_id: request_id.to_owned(),
    llm_turn,
    messages,
    tools,
  });
  value
}

fn approx_chars_to_tokens(chars: usize) -> i64 {
  ((chars + 3) / 4) as i64
}

fn request_char_counts(messages: &[OpenAiChatMessage], tools: &[OpenAiToolSpec]) -> (usize, usize, usize) {
  let content_chars = messages.iter().map(message_content_chars).sum::<usize>();
  let reasoning_chars = messages.iter().map(message_reasoning_chars).sum::<usize>();
  let tool_schema_chars = serde_json::to_string(tools).map(|text| text_char_count(&text)).unwrap_or(0);
  (content_chars, reasoning_chars, tool_schema_chars)
}

pub(crate) fn approx_request_tokens(messages: &[OpenAiChatMessage], tools: &[OpenAiToolSpec]) -> i64 {
  let (content_chars, reasoning_chars, tool_schema_chars) = request_char_counts(messages, tools);
  approx_chars_to_tokens(content_chars + reasoning_chars + tool_schema_chars)
}

pub(crate) fn append_llm_request_metrics_log(
  llm_turn: usize,
  messages: &[OpenAiChatMessage],
  tools: &[OpenAiToolSpec],
) {
  let (content_chars, reasoning_chars, tool_schema_chars) = request_char_counts(messages, tools);
  let message_chars = content_chars + reasoning_chars;
  let total_request_chars = message_chars + tool_schema_chars;
  let tool_result_chars =
    messages.iter().filter(|message| message.role == "tool").map(message_content_chars).sum::<usize>();
  let metrics = serde_json::json!({
    "messageCount": messages.len(),
    "toolCount": tools.len(),
    "contentChars": content_chars,
    "reasoningChars": reasoning_chars,
    "messageChars": message_chars,
    "toolSchemaChars": tool_schema_chars,
    "totalRequestChars": total_request_chars,
    "approxContentTokens": approx_chars_to_tokens(content_chars),
    "approxReasoningTokens": approx_chars_to_tokens(reasoning_chars),
    "approxMessageTokens": approx_chars_to_tokens(message_chars),
    "approxRequestTokens": approx_chars_to_tokens(total_request_chars),
    "toolResultChars": tool_result_chars
  });
  append_llm_json_log_section(&format!("LLM REQUEST METRICS {}", llm_turn), &metrics);
}

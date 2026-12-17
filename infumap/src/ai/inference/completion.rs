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

//! OpenAI-compatible wire messages, request preparation and streaming completions.

use infusdk::util::infu::InfuResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::backend::{ChatAdapter, ChatEndpoint, ChatReasoning, OPENROUTER_APP_TITLE};
use super::logging::*;

pub(crate) fn new_chat_request_id() -> String {
  Uuid::new_v4().simple().to_string()
}

pub(crate) trait ModelProgress {
  fn request_id(&self) -> &str;
  fn conversation_id(&self) -> &str {
    self.request_id()
  }
  async fn model_round_started(&self, _round: usize) {}
  async fn context_tokens(&self, _tokens: i64, _exact: bool) {}
  async fn reasoning_delta(&self, _round: usize, _text: String) {}
  async fn answer_delta(&self, _round: usize, _text: String) {}
}

/// A request without a live observer still has an id for diagnostics.
pub(crate) struct Unobserved(String);

impl Unobserved {
  pub(crate) fn new() -> Self {
    Self(new_chat_request_id())
  }
}

impl ModelProgress for Unobserved {
  fn request_id(&self) -> &str {
    &self.0
  }
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct OpenAiChatMessage {
  #[serde(default)]
  pub(crate) role: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) content: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) reasoning_content: Option<String>,
  #[serde(rename = "tool_call_id", skip_serializing_if = "Option::is_none")]
  pub(crate) tool_call_id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) tool_calls: Option<Vec<OpenAiToolCall>>,
}

impl OpenAiChatMessage {
  /// A copy without reasoning text, which is not a portable signed reasoning block.
  pub(crate) fn without_reasoning(&self) -> Self {
    Self { reasoning_content: None, ..self.clone() }
  }

  /// Some llama.cpp chat templates only permit a system/developer message at the start. Messages the server adds
  /// later (such as the web-search reminder) stay system messages internally, so they
  /// are told apart from what the user wrote, but are sent to llama-server with a role its templates accept.
  fn for_llama_server(&self, is_first: bool) -> Self {
    let mut message = self.clone();
    if !is_first && message.role.eq_ignore_ascii_case("system") {
      message.role = "user".to_owned();
    }
    message
  }

  pub(crate) fn text(role: &str, content: String) -> Self {
    Self {
      role: role.to_owned(),
      content: Some(content),
      reasoning_content: None,
      tool_call_id: None,
      tool_calls: None,
    }
  }

  pub(crate) fn tool(tool_call_id: String, content: String) -> Self {
    Self {
      role: "tool".to_owned(),
      content: Some(content),
      reasoning_content: None,
      tool_call_id: Some(tool_call_id),
      tool_calls: None,
    }
  }
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct OpenAiToolCall {
  #[serde(default, skip_serializing_if = "String::is_empty")]
  pub(crate) id: String,
  #[serde(rename = "type", default, skip_serializing_if = "String::is_empty")]
  pub(crate) tool_type: String,
  pub(crate) function: OpenAiToolCallFunction,
}

pub(crate) fn default_tool_call_type() -> String {
  "function".to_owned()
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct OpenAiToolCallFunction {
  pub(crate) name: String,
  #[serde(default)]
  pub(crate) arguments: Value,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(crate) struct OpenAiToolSpec {
  #[serde(rename = "type")]
  pub(crate) tool_type: String,
  pub(crate) function: OpenAiToolFunctionSpec,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(crate) struct OpenAiToolFunctionSpec {
  pub(crate) name: String,
  pub(crate) description: String,
  pub(crate) parameters: Value,
}

#[derive(Serialize)]
pub(crate) struct OpenAiStreamOptions {
  pub(crate) include_usage: bool,
}

#[derive(Serialize)]
pub(crate) struct OpenAiChatCompletionRequest {
  pub(crate) model: String,
  pub(crate) messages: Vec<OpenAiChatMessage>,
  pub(crate) stream: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) stream_options: Option<OpenAiStreamOptions>,
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub(crate) tools: Vec<OpenAiToolSpec>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) reasoning: Option<OpenAiReasoning>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) reasoning_effort: Option<&'static str>,
  /// "none" keeps the tool definitions in the prompt, so the provider's cache still matches, while asking for no calls.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) tool_choice: Option<&'static str>,
}

/// OpenRouter's unified reasoning control.
#[derive(Serialize)]
pub(crate) struct OpenAiReasoning {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) effort: Option<&'static str>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) enabled: Option<bool>,
  /// Infumap streams reasoning to the client as it arrives, so it must not be withheld.
  pub(crate) exclude: bool,
}

impl OpenAiReasoning {
  fn from_config(reasoning: ChatReasoning) -> Option<Self> {
    match reasoning {
      ChatReasoning::ModelDefault => None,
      ChatReasoning::Disabled => Some(Self { effort: None, enabled: Some(false), exclude: false }),
      ChatReasoning::Effort(effort) => Some(Self { effort: Some(effort), enabled: None, exclude: false }),
    }
  }
}

#[derive(Deserialize)]
struct OpenAiChatCompletionChunk {
  #[serde(default)]
  id: Option<String>,
  #[serde(default)]
  choices: Vec<OpenAiChatCompletionChoice>,
  #[serde(default)]
  usage: Option<OpenAiChatCompletionUsage>,
  #[serde(default)]
  error: Option<Value>,
}

#[derive(Deserialize)]
struct OpenAiChatCompletionChoice {
  #[serde(default)]
  index: usize,
  delta: OpenAiChatCompletionDelta,
  #[serde(default)]
  finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiChatCompletionDelta {
  #[serde(default)]
  role: Option<String>,
  #[serde(default)]
  content: Option<String>,
  /// llama-server (and the Deepseek API it follows) names the reasoning stream this.
  #[serde(default)]
  reasoning_content: Option<String>,
  /// OpenRouter's normalized reasoning text.
  #[serde(default)]
  reasoning: Option<String>,
  /// OpenRouter's structured reasoning, used by providers that return summaries or signed blocks.
  #[serde(default)]
  reasoning_details: Vec<OpenAiReasoningDetail>,
  #[serde(default)]
  tool_calls: Vec<OpenAiToolCallDelta>,
  #[serde(default)]
  finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiReasoningDetail {
  #[serde(default)]
  text: Option<String>,
  #[serde(default)]
  summary: Option<String>,
}

impl OpenAiChatCompletionDelta {
  /// The reasoning text in this delta, whichever of the three shapes carried it. A provider can
  /// send more than one of them describing the same tokens, so only the first is taken - showing
  /// the reasoning twice would be worse than picking the wrong field.
  fn reasoning_text(&mut self) -> Option<String> {
    if let Some(text) = self.reasoning_content.take().filter(|text| !text.is_empty()) {
      return Some(text);
    }
    if let Some(text) = self.reasoning.take().filter(|text| !text.is_empty()) {
      return Some(text);
    }
    let details = std::mem::take(&mut self.reasoning_details)
      .into_iter()
      .filter_map(|detail| detail.text.or(detail.summary))
      .filter(|text| !text.is_empty())
      .collect::<Vec<_>>();
    if details.is_empty() { None } else { Some(details.concat()) }
  }
}

#[derive(Deserialize)]
struct OpenAiToolCallDelta {
  index: usize,
  #[serde(default)]
  id: Option<String>,
  #[serde(rename = "type", default)]
  tool_type: Option<String>,
  #[serde(default)]
  function: Option<OpenAiToolCallFunctionDelta>,
}

#[derive(Deserialize)]
struct OpenAiToolCallFunctionDelta {
  #[serde(default)]
  name: Option<String>,
  #[serde(default)]
  arguments: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct OpenAiChatCompletionUsage {
  #[serde(rename = "prompt_tokens")]
  pub(crate) prompt_tokens: Option<i64>,
  #[serde(rename = "completion_tokens")]
  pub(crate) completion_tokens: Option<i64>,
  #[serde(rename = "total_tokens")]
  pub(crate) total_tokens: Option<i64>,
}

/// A reasoning model can put its thinking in its reply, in `<think>` tags, even when it has nothing to think: the
/// answer is what follows the last closing tag. An opening tag that is never closed means it never got to an answer.
pub(crate) fn without_thinking(response: &str) -> &str {
  // ASCII lowercasing keeps byte offsets, so they index `response` too.
  let lower = response.to_ascii_lowercase();
  if let Some(end) = lower.rfind("</think>") {
    return &response[end + "</think>".len()..];
  }
  match lower.find("<think>") {
    Some(start) => &response[..start],
    None => response,
  }
}

fn truncate_for_error(text: &str, max_chars: usize) -> String {
  let mut chars = text.chars();
  let truncated: String = chars.by_ref().take(max_chars).collect();
  if chars.next().is_some() { format!("{}...", truncated) } else { truncated }
}

pub(crate) struct CompletedChatModelRound {
  pub(crate) number: usize,
  pub(crate) assistant_message: OpenAiChatMessage,
  pub(crate) tool_calls: Vec<OpenAiToolCall>,
}

/// Checks a model's reply and extracts the tool calls to run.
pub(crate) fn completed_model_round(
  endpoint: &ChatEndpoint,
  mut assistant_message: OpenAiChatMessage,
  round: usize,
  tool_rounds_completed: usize,
) -> InfuResult<CompletedChatModelRound> {
  let response_role = assistant_message.role.trim();
  if response_role.is_empty() {
    assistant_message.role = "assistant".to_owned();
  } else if !response_role.eq_ignore_ascii_case("assistant") {
    return Err(
      format!("{} returned unexpected chat response role '{}'.", endpoint.label, assistant_message.role).into(),
    );
  }
  let tool_calls = execution_tool_calls(&assistant_message, tool_rounds_completed);

  Ok(CompletedChatModelRound { number: round, assistant_message, tool_calls })
}

fn execution_tool_calls(message: &OpenAiChatMessage, tool_round: usize) -> Vec<OpenAiToolCall> {
  let Some(tool_calls) = &message.tool_calls else {
    return Vec::new();
  };

  tool_calls
    .iter()
    .enumerate()
    .map(|(index, tool_call)| {
      let mut execution_call = tool_call.clone();
      if execution_call.id.trim().is_empty() {
        execution_call.id = format!("call_{}_{}", tool_round + 1, index + 1);
      }
      if execution_call.tool_type.trim().is_empty() {
        execution_call.tool_type = default_tool_call_type();
      }
      execution_call
    })
    .collect()
}

#[derive(Default)]
pub(crate) struct OpenAiStreamingToolCall {
  pub(crate) id: String,
  pub(crate) tool_type: String,
  pub(crate) name: String,
  pub(crate) arguments: String,
}

#[derive(Default)]
pub(crate) struct OpenAiStreamingCompletion {
  pub(crate) completion_id: Option<String>,
  pub(crate) role: String,
  pub(crate) content: String,
  pub(crate) reasoning_content: String,
  pub(crate) tool_calls: Vec<Option<OpenAiStreamingToolCall>>,
  pub(crate) finish_reason: Option<String>,
  pub(crate) usage: Option<OpenAiChatCompletionUsage>,
  pub(crate) saw_choice: bool,
}

enum VisibleDelta {
  Reasoning(String),
  Answer(String),
}

impl OpenAiStreamingCompletion {
  fn apply_chunk(&mut self, chunk: OpenAiChatCompletionChunk) -> InfuResult<Vec<VisibleDelta>> {
    if let Some(error) = chunk.error {
      return Err(format!("The model server returned a streaming error: {}", error).into());
    }
    if let Some(completion_id) = chunk.id {
      self.completion_id = Some(completion_id);
    }
    if let Some(usage) = chunk.usage {
      self.usage = Some(usage);
    }

    let mut visible_deltas = Vec::new();
    for choice in chunk.choices {
      if choice.index != 0 {
        continue;
      }
      let mut delta = choice.delta;
      self.saw_choice = true;
      if let Some(finish_reason) = choice.finish_reason.or(delta.finish_reason.clone()) {
        self.finish_reason = Some(finish_reason);
      }
      if let Some(role) = delta.role.take() {
        self.role = role;
      }
      if let Some(reasoning_content) = delta.reasoning_text() {
        self.reasoning_content.push_str(&reasoning_content);
        visible_deltas.push(VisibleDelta::Reasoning(reasoning_content));
      }
      if let Some(content) = delta.content {
        self.content.push_str(&content);
        if !content.is_empty() {
          visible_deltas.push(VisibleDelta::Answer(content));
        }
      }
      for tool_call_delta in delta.tool_calls {
        if self.tool_calls.len() <= tool_call_delta.index {
          self.tool_calls.resize_with(tool_call_delta.index + 1, || None);
        }
        let tool_call = self.tool_calls[tool_call_delta.index].get_or_insert_with(Default::default);
        if let Some(id) = tool_call_delta.id {
          tool_call.id.push_str(&id);
        }
        if let Some(tool_type) = tool_call_delta.tool_type {
          tool_call.tool_type.push_str(&tool_type);
        }
        if let Some(function) = tool_call_delta.function {
          if let Some(name) = function.name {
            tool_call.name.push_str(&name);
          }
          if let Some(arguments) = function.arguments {
            tool_call.arguments.push_str(&arguments);
          }
        }
      }
    }

    Ok(visible_deltas)
  }

  fn response_log_value(&self) -> Value {
    serde_json::json!({
      "id": self.completion_id,
      "role": if self.role.is_empty() { "assistant" } else { self.role.as_str() },
      "reasoning_content": self.reasoning_content,
      "content": self.content,
      "tool_calls": self.tool_calls.iter().filter_map(|tool_call| tool_call.as_ref()).map(|tool_call| {
        serde_json::json!({
          "id": tool_call.id,
          "type": tool_call.tool_type,
          "function": {
            "name": tool_call.name,
            "arguments": tool_call.arguments,
          }
        })
      }).collect::<Vec<_>>(),
      "finish_reason": self.finish_reason,
      "stream_done": true,
    })
  }

  pub(crate) fn into_message(self) -> InfuResult<OpenAiChatMessage> {
    if !self.saw_choice {
      return Err("The model server returned no chat response choices.".into());
    }
    // A length stop before any answer text means the context window filled up (no max_tokens is sent).
    if self.finish_reason.as_deref() == Some("length") && self.content.trim().is_empty() {
      return Err("The model stopped at its context length before producing a response.".into());
    }

    let tool_calls = self
      .tool_calls
      .into_iter()
      .flatten()
      .map(|tool_call| OpenAiToolCall {
        id: tool_call.id,
        tool_type: tool_call.tool_type,
        function: OpenAiToolCallFunction { name: tool_call.name, arguments: Value::String(tool_call.arguments) },
      })
      .collect::<Vec<_>>();

    Ok(OpenAiChatMessage {
      role: if self.role.is_empty() { "assistant".to_owned() } else { self.role },
      content: if self.content.is_empty() { None } else { Some(self.content) },
      reasoning_content: if self.reasoning_content.is_empty() { None } else { Some(self.reasoning_content) },
      tool_call_id: None,
      tool_calls: if tool_calls.is_empty() { None } else { Some(tool_calls) },
    })
  }
}

#[derive(Default)]
struct OpenAiSseDecoder {
  pending_bytes: Vec<u8>,
  data_lines: Vec<String>,
}

impl OpenAiSseDecoder {
  fn push(&mut self, bytes: &[u8]) -> InfuResult<Vec<String>> {
    self.pending_bytes.extend_from_slice(bytes);
    self.consume_complete_lines(false)
  }

  fn finish(&mut self) -> InfuResult<Vec<String>> {
    self.consume_complete_lines(true)
  }

  fn consume_complete_lines(&mut self, flush: bool) -> InfuResult<Vec<String>> {
    let mut events = Vec::new();
    let mut consumed = 0usize;
    while let Some(relative_newline) = self.pending_bytes[consumed..].iter().position(|byte| *byte == b'\n') {
      let newline = consumed + relative_newline;
      process_sse_line(&self.pending_bytes[consumed..newline], &mut self.data_lines, &mut events)?;
      consumed = newline + 1;
    }
    if consumed > 0 {
      self.pending_bytes.drain(..consumed);
    }

    if flush {
      if !self.pending_bytes.is_empty() {
        process_sse_line(&self.pending_bytes, &mut self.data_lines, &mut events)?;
        self.pending_bytes.clear();
      }
      dispatch_sse_event(&mut self.data_lines, &mut events);
    }

    Ok(events)
  }
}

fn process_sse_line(raw_line: &[u8], data_lines: &mut Vec<String>, events: &mut Vec<String>) -> InfuResult<()> {
  let raw_line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
  let line = std::str::from_utf8(raw_line)
    .map_err(|e| format!("Chat SSE response contained invalid UTF-8: {}", error_chain_for_log(&e)))?;
  if line.is_empty() {
    dispatch_sse_event(data_lines, events);
    return Ok(());
  }
  if line.starts_with(':') {
    return Ok(());
  }

  let (field, value) = line.split_once(':').unwrap_or((line, ""));
  if field == "data" {
    data_lines.push(value.strip_prefix(' ').unwrap_or(value).to_owned());
  }
  Ok(())
}

fn dispatch_sse_event(data_lines: &mut Vec<String>, events: &mut Vec<String>) {
  if !data_lines.is_empty() {
    events.push(std::mem::take(data_lines).join("\n"));
  }
}

struct AppliedSseData {
  done: bool,
  visible_deltas: Vec<VisibleDelta>,
}

fn apply_sse_data(data: &str, completion: &mut OpenAiStreamingCompletion) -> InfuResult<AppliedSseData> {
  let trimmed = data.trim();
  if trimmed.is_empty() {
    return Ok(AppliedSseData { done: false, visible_deltas: Vec::new() });
  }
  if trimmed == "[DONE]" {
    return Ok(AppliedSseData { done: true, visible_deltas: Vec::new() });
  }

  let chunk: OpenAiChatCompletionChunk = serde_json::from_str(trimmed).map_err(|e| {
    format!(
      "Could not parse chat SSE data as a chat completion chunk: {}. Data: {}",
      error_chain_for_log(&e),
      truncate_for_error(trimmed, 1000),
    )
  })?;
  let visible_deltas = completion.apply_chunk(chunk)?;
  Ok(AppliedSseData { done: false, visible_deltas })
}

async fn apply_sse_events(
  events: Vec<String>,
  completion: &mut OpenAiStreamingCompletion,
  round: usize,
  progress: &impl ModelProgress,
) -> InfuResult<bool> {
  for data in events {
    let applied = apply_sse_data(&data, completion)?;
    for delta in applied.visible_deltas {
      match delta {
        VisibleDelta::Reasoning(text) => progress.reasoning_delta(round, text).await,
        VisibleDelta::Answer(text) => progress.answer_delta(round, text).await,
      }
    }
    if applied.done {
      return Ok(true);
    }
  }
  Ok(false)
}

/// The request body exactly as it is sent: messages in the form the provider gets them, and its own fields.
pub(crate) fn chat_completion_payload(
  endpoint: &ChatEndpoint,
  messages: &[OpenAiChatMessage],
  tools: &[OpenAiToolSpec],
  tool_choice: Option<&'static str>,
) -> OpenAiChatCompletionRequest {
  OpenAiChatCompletionRequest {
    model: endpoint.model.clone(),
    messages: match endpoint.adapter {
      ChatAdapter::LlamaCpp => {
        messages.iter().enumerate().map(|(index, message)| message.for_llama_server(index == 0)).collect()
      }
      _ => messages.iter().map(OpenAiChatMessage::without_reasoning).collect(),
    },
    stream: true,
    stream_options: Some(OpenAiStreamOptions { include_usage: true }),
    tools: tools.to_vec(),
    reasoning: if endpoint.adapter == ChatAdapter::Openrouter {
      OpenAiReasoning::from_config(endpoint.reasoning)
    } else {
      None
    },
    reasoning_effort: if endpoint.adapter == ChatAdapter::Openrouter {
      None
    } else {
      match endpoint.reasoning {
        ChatReasoning::ModelDefault => None,
        ChatReasoning::Disabled => Some("none"),
        ChatReasoning::Effort(effort) => Some(effort),
      }
    },
    tool_choice,
  }
}

pub(crate) async fn send_chat_completion(
  endpoint: &ChatEndpoint,
  payload: &OpenAiChatCompletionRequest,
  llm_turn: usize,
  progress: &impl ModelProgress,
) -> InfuResult<OpenAiChatMessage> {
  let backend_label = endpoint.label.as_str();
  let url = &endpoint.url;
  let (messages, tools) = (&payload.messages, &payload.tools);

  let client = reqwest::ClientBuilder::new()
    .redirect(reqwest::redirect::Policy::none())
    .connect_timeout(endpoint.connect_timeout)
    .read_timeout(endpoint.read_timeout)
    .build()
    .map_err(|e| format!("Could not build {} HTTP client: {}", backend_label, reqwest_error_for_log(&e)))?;
  if *LLM_LOG_ENABLED {
    append_llm_request_metrics_log(llm_turn, messages, tools);
    let chat_id = progress.conversation_id();
    let logged_request = llm_request_log_value(payload, chat_id, progress.request_id(), llm_turn);
    append_llm_json_log_section(&format!("LLM REQUEST {}", llm_turn), &logged_request);
  }
  progress.context_tokens(approx_request_tokens(messages, tools), false).await;
  let mut request = client.post(url.clone()).header(reqwest::header::ACCEPT, "text/event-stream").json(payload);
  if let Some(api_key) = endpoint.api_key.as_deref() {
    request = request.bearer_auth(api_key);
  }
  if endpoint.adapter == ChatAdapter::Openrouter {
    request = request.header("X-Title", OPENROUTER_APP_TITLE);
  }
  let response = request.send().await.map_err(|e| {
    format!("Could not send chat request to {} '{}': {}", backend_label, url, reqwest_error_for_log(&e))
  })?;

  let status = response.status();
  if !status.is_success() {
    let body = response
      .text()
      .await
      .map_err(|e| format!("Could not read {} error response body: {}", backend_label, reqwest_error_for_log(&e)))?;
    if *LLM_LOG_ENABLED {
      append_llm_log_section(&format!("LLM RESPONSE {}", llm_turn), &body);
    }
    return Err(
      format!("{} chat endpoint '{}' returned {}: {}", backend_label, url, status, truncate_for_error(&body, 1000))
        .into(),
    );
  }

  let mut response_stream = response.bytes_stream();
  let mut decoder = OpenAiSseDecoder::default();
  let mut completion = OpenAiStreamingCompletion::default();
  let mut saw_done = false;
  while let Some(chunk) = futures_util::StreamExt::next(&mut response_stream).await {
    let chunk = chunk
      .map_err(|e| format!("Could not read {} SSE response body: {}", backend_label, reqwest_error_for_log(&e)))?;
    saw_done = apply_sse_events(decoder.push(&chunk)?, &mut completion, llm_turn, progress).await?;
    if saw_done {
      break;
    }
  }
  if !saw_done {
    saw_done = apply_sse_events(decoder.finish()?, &mut completion, llm_turn, progress).await?;
  }
  if !saw_done {
    return Err(format!("{} SSE response ended before the [DONE] event.", backend_label).into());
  }

  if *LLM_LOG_ENABLED {
    append_llm_json_log_section(&format!("LLM RESPONSE {}", llm_turn), &completion.response_log_value());
  }
  if let Some(usage) = completion.usage.as_ref() {
    if *LLM_LOG_ENABLED {
      append_llm_json_log_section(&format!("LLM RESPONSE USAGE {}", llm_turn), usage);
    }
    if let Some(prompt_tokens) = usage.prompt_tokens {
      progress.context_tokens(prompt_tokens, true).await;
    }
  }
  completion.into_message()
}

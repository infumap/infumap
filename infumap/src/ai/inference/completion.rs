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
use std::time::Instant;
use uuid::Uuid;

use super::ResponseInfo;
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
  async fn model_round_started(&self, _round: usize, _info: &ResponseInfo) {}
  async fn response_info(&self, _round: usize, _info: &ResponseInfo) {}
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

#[derive(Deserialize, Serialize)]
pub(crate) struct OpenAiStreamOptions {
  pub(crate) include_usage: bool,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct OpenAiChatCompletionRequest {
  pub(crate) model: String,
  #[serde(default)]
  pub(crate) messages: Vec<OpenAiChatMessage>,
  pub(crate) stream: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) stream_options: Option<OpenAiStreamOptions>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub(crate) tools: Vec<OpenAiToolSpec>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) reasoning: Option<OpenAiReasoning>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) reasoning_effort: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) chat_template_kwargs: Option<ChatTemplateKwargs>,
  // Keys originate in the adapter allowlist. Flatten only at the wire boundary
  // so profiles and response info share the same provider-independent names.
  #[serde(flatten)]
  pub(crate) generation: std::collections::BTreeMap<String, Value>,
  /// Structured answers require a tool call. Chat lets the model choose.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) tool_choice: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ChatTemplateKwargs {
  pub(crate) enable_thinking: bool,
}

/// OpenRouter's unified reasoning control.
#[derive(Deserialize, Serialize)]
pub(crate) struct OpenAiReasoning {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) effort: Option<String>,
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
      ChatReasoning::Effort(effort) => Some(Self { effort: Some(effort.to_owned()), enabled: None, exclude: false }),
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
  usage: Value,
  #[serde(default)]
  model: Value,
  #[serde(default)]
  timings: Value,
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

/// A reasoning model can put its thinking in its reply, in `<think>` tags, even when it has nothing to think: the
/// answer is what follows the last closing tag. An opening tag that is never closed means it never got to an answer.
pub(crate) fn without_thinking(response: &str) -> &str {
  split_thinking(response).1
}

/// Inline reasoning and answer, including while a provider is still streaming the reasoning.
pub(crate) fn split_thinking(response: &str) -> (&str, &str) {
  // ASCII lowercasing keeps byte offsets, so they index `response` too.
  let lower = response.to_ascii_lowercase();
  if let Some(end) = lower.rfind("</think>") {
    let start = lower[..end].find("<think>").map_or(0, |i| i + "<think>".len());
    return (&response[start..end], &response[end + "</think>".len()..]);
  }
  match lower.find("<think>") {
    Some(start) => (&response[start + "<think>".len()..], &response[..start]),
    None => ("", response),
  }
}

fn truncate_for_error(text: &str, max_chars: usize) -> String {
  let mut chars = text.chars();
  let truncated: String = chars.by_ref().take(max_chars).collect();
  if chars.next().is_some() { format!("{}...", truncated) } else { truncated }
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
  pub(crate) info: ResponseInfo,
  pub(crate) total_tokens: Option<i64>,
  pub(crate) saw_choice: bool,
}

enum VisibleDelta {
  Reasoning(String),
  Answer(String),
}

impl OpenAiStreamingCompletion {
  fn apply_chunk(&mut self, chunk: OpenAiChatCompletionChunk, elapsed_ms: u64) -> InfuResult<Vec<VisibleDelta>> {
    if let Some(error) = chunk.error {
      return Err(format!("The model server returned a streaming error: {}", error).into());
    }
    if let Some(completion_id) = chunk.id {
      self.completion_id = Some(completion_id);
    }
    self.info.observe(&chunk.model, &chunk.usage, &chunk.timings);
    self.total_tokens = chunk.usage["total_tokens"].as_i64().or(self.total_tokens);

    let mut visible_deltas = Vec::new();
    for choice in chunk.choices {
      if choice.index != 0 {
        continue;
      }
      let mut delta = choice.delta;
      self.saw_choice = true;
      if let Some(finish_reason) = choice.finish_reason.or(delta.finish_reason.clone()) {
        self.info.finish_reason = Some(finish_reason);
      }
      if let Some(role) = delta.role.take() {
        self.role = role;
      }
      if let Some(reasoning_content) = delta.reasoning_text() {
        self.info.output(elapsed_ms, false);
        self.reasoning_content.push_str(&reasoning_content);
        visible_deltas.push(VisibleDelta::Reasoning(reasoning_content));
      }
      if let Some(content) = delta.content {
        self.content.push_str(&content);
        if !content.is_empty() {
          self.info.output(elapsed_ms, !content.trim().is_empty());
          visible_deltas.push(VisibleDelta::Answer(content));
        }
      }
      for tool_call_delta in delta.tool_calls {
        self.info.output(elapsed_ms, false);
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
      "finish_reason": self.info.finish_reason,
      "stream_done": true,
    })
  }

  pub(crate) fn into_message(self) -> InfuResult<OpenAiChatMessage> {
    if !self.saw_choice {
      return Err("The model server returned no chat response choices.".into());
    }
    // Either the context window or an explicit output limit can end generation.
    if self.info.finish_reason.as_deref() == Some("length") && self.content.trim().is_empty() {
      if self.info.generation.contains_key(&crate::query_configuration::GenerationParameter::MaxTokens) {
        return Err(
          "The model reached a token limit before producing an answer. Check the output limit and context size.".into(),
        );
      }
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

fn apply_sse_data(
  data: &str,
  completion: &mut OpenAiStreamingCompletion,
  elapsed_ms: u64,
) -> InfuResult<AppliedSseData> {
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
  let visible_deltas = completion.apply_chunk(chunk, elapsed_ms)?;
  Ok(AppliedSseData { done: false, visible_deltas })
}

async fn apply_sse_events(
  events: Vec<String>,
  elapsed_ms: u64,
  completion: &mut OpenAiStreamingCompletion,
  round: usize,
  progress: &impl ModelProgress,
) -> InfuResult<bool> {
  for data in events {
    let before = (completion.info.first_token_ms, completion.info.first_answer_ms);
    let applied = apply_sse_data(&data, completion, elapsed_ms)?;
    if before != (completion.info.first_token_ms, completion.info.first_answer_ms) {
      progress.response_info(round, &completion.info).await;
    }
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
pub(crate) fn messages_for_adapter(adapter: ChatAdapter, messages: &[OpenAiChatMessage]) -> Vec<OpenAiChatMessage> {
  match adapter {
    adapter if adapter.uses_llama_messages() => {
      messages.iter().enumerate().map(|(index, message)| message.for_llama_server(index == 0)).collect()
    }
    _ => messages.iter().map(OpenAiChatMessage::without_reasoning).collect(),
  }
}

pub(crate) fn chat_completion_payload(
  endpoint: &ChatEndpoint,
  messages: &[OpenAiChatMessage],
  tools: &[OpenAiToolSpec],
  tool_choice: Option<&'static str>,
) -> OpenAiChatCompletionRequest {
  OpenAiChatCompletionRequest {
    model: endpoint.model.clone(),
    messages: messages_for_adapter(endpoint.adapter, messages),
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
        ChatReasoning::Disabled => Some("none".to_owned()),
        ChatReasoning::Effort(effort) => Some(effort.to_owned()),
      }
    },
    generation: endpoint.adapter.generation_fields(&endpoint.generation),
    // llama-server treats a positive effort as a template parameter. It doesn't
    // override the shared server's --reasoning off without enable_thinking.
    chat_template_kwargs: match (endpoint.adapter.supports_generation_settings(), endpoint.reasoning) {
      (true, ChatReasoning::Effort(_)) => Some(ChatTemplateKwargs { enable_thinking: true }),
      (true, ChatReasoning::Disabled) => Some(ChatTemplateKwargs { enable_thinking: false }),
      _ => None,
    },
    tool_choice: tool_choice.map(str::to_owned),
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
  let mut completion = OpenAiStreamingCompletion { info: ResponseInfo::new(endpoint), ..Default::default() };
  progress.model_round_started(llm_turn, &completion.info).await;
  progress.context_tokens(approx_request_tokens(messages, tools), false).await;
  let mut request = client.post(url.clone()).header(reqwest::header::ACCEPT, "text/event-stream").json(payload);
  if let Some(api_key) = endpoint.api_key.as_deref() {
    request = request.bearer_auth(api_key);
  }
  if endpoint.adapter == ChatAdapter::Openrouter {
    request = request.header("X-Title", OPENROUTER_APP_TITLE);
  }
  let started = Instant::now();
  let elapsed_ms = || started.elapsed().as_millis() as u64;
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
  let mut saw_done = false;
  while let Some(chunk) = futures_util::StreamExt::next(&mut response_stream).await {
    let chunk = chunk
      .map_err(|e| format!("Could not read {} SSE response body: {}", backend_label, reqwest_error_for_log(&e)))?;
    let received = elapsed_ms();
    saw_done = apply_sse_events(decoder.push(&chunk)?, received, &mut completion, llm_turn, progress).await?;
    if saw_done {
      break;
    }
  }
  if !saw_done {
    saw_done = apply_sse_events(decoder.finish()?, elapsed_ms(), &mut completion, llm_turn, progress).await?;
  }
  if !saw_done {
    return Err(format!("{} SSE response ended before the [DONE] event.", backend_label).into());
  }

  completion.info.duration_ms = Some(elapsed_ms());
  progress.response_info(llm_turn, &completion.info).await;
  if *LLM_LOG_ENABLED {
    append_llm_json_log_section(&format!("LLM RESPONSE {}", llm_turn), &completion.response_log_value());
    if completion.info.prompt_tokens.is_some()
      || completion.info.completion_tokens.is_some()
      || completion.total_tokens.is_some()
    {
      let usage = serde_json::json!({
        "prompt_tokens": completion.info.prompt_tokens,
        "completion_tokens": completion.info.completion_tokens,
        "total_tokens": completion.total_tokens,
      });
      append_llm_json_log_section(&format!("LLM RESPONSE USAGE {}", llm_turn), &usage);
    }
  }
  if let Some(prompt_tokens) = completion.info.prompt_tokens {
    progress.context_tokens(prompt_tokens, true).await;
  }
  let mut message = completion.into_message()?;
  if !message.role.trim().is_empty() && !message.role.trim().eq_ignore_ascii_case("assistant") {
    return Err(format!("{backend_label} returned unexpected chat response role '{}'.", message.role).into());
  }
  message.role = "assistant".to_owned();
  // Some providers omit call ids. Fill them once so the transcript, tool results
  // and next request all refer to the same calls.
  for (index, call) in message.tool_calls.iter_mut().flatten().enumerate() {
    if call.id.trim().is_empty() {
      call.id = format!("call_{llm_turn}_{}", index + 1);
    }
    if call.tool_type.trim().is_empty() {
      call.tool_type = default_tool_call_type();
    }
  }
  Ok(message)
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn llama_timings_can_precede_usage_and_output_excludes_role_and_finish() {
    let mut stream = OpenAiStreamingCompletion::default();
    let mut event = |ms, chunk: Value| {
      apply_sse_data(&chunk.to_string(), &mut stream, ms).unwrap();
    };
    event(8, json!({"choices":[{"delta":{"role":"assistant","content":""}}]}));
    event(70, json!({"model":"qwen", "choices":[{"delta":{"reasoning_content":"thinking"}}]}));
    event(240, json!({"choices":[{"delta":{"content":"answer"}}]}));
    event(312, json!({"choices":[{"delta":{"content":"!"}}]}));
    event(
      320,
      json!({"choices":[{"delta":{},"finish_reason":"stop"}],
      "timings":{"prompt_per_second":2010.25,"predicted_per_second":68.0,"cache_n":100}}),
    );
    event(350, json!({"choices":[],"usage":{"prompt_tokens":110,"completion_tokens":15}}));
    assert_eq!(stream.info.first_token_ms, Some(70));
    assert_eq!(stream.info.first_answer_ms, Some(240));
    assert_eq!(stream.info.last_token_ms, Some(312));
    assert_eq!(stream.info.prefill_tps, Some(2010.25));
    assert_eq!(stream.info.generation_tps, Some(68.0));
    assert_eq!(stream.info.cached_tokens, Some(100));
    assert_eq!(stream.info.prompt_tokens, Some(110));
    assert_eq!(stream.info.model, "qwen");
    assert_eq!(stream.into_message().unwrap().content.as_deref(), Some("answer!"));
  }

  #[test]
  fn dwarfstar_usage_and_tool_output_do_not_imply_an_answer_or_native_rates() {
    let mut stream = OpenAiStreamingCompletion::default();
    apply_sse_data(
      r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"search"}}]}}]}"#,
      &mut stream,
      20,
    )
    .unwrap();
    apply_sse_data(
      r#"{"choices":[],"usage":{"prompt_tokens":103,"completion_tokens":10,
      "prompt_tokens_details":{"cached_tokens":78,"cache_write_tokens":25}}}"#,
      &mut stream,
      200,
    )
    .unwrap();
    assert_eq!(stream.info.first_token_ms, Some(20));
    assert_eq!(stream.info.first_answer_ms, None);
    assert_eq!(stream.info.last_token_ms, Some(20));
    assert_eq!(stream.info.cached_tokens, Some(78));
    assert_eq!(stream.info.completion_tokens, Some(10));
    assert!(stream.info.generation_tps.is_none() && stream.info.prefill_tps.is_none());
  }
}

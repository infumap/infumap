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

//! One model conversation, independent of where it runs or how it is stored.

use infusdk::util::infu::InfuResult;

use super::{
  CallCounts, ModelProgress, OpenAiChatCompletionRequest, OpenAiChatMessage, OpenAiToolSpec, ToolHost, Tools,
  backend::ChatEndpoint, chat_completion_payload, send_chat_completion,
};

/// Record before sending and before consuming the reply, including a failed request.
/// The caller owns the log format and any metadata associated with a tool result.
pub(crate) trait RunLog {
  async fn request(&mut self, endpoint: &ChatEndpoint, payload: &OpenAiChatCompletionRequest) -> InfuResult<usize>;
  async fn response(&mut self, number: usize, result: &InfuResult<OpenAiChatMessage>) -> InfuResult<()>;
  async fn message(&mut self, message: &OpenAiChatMessage) -> InfuResult<()>;
  /// Commit a pending user correction between requests, after all tool results are recorded.
  async fn apply_steer(&mut self, _messages: &mut Vec<OpenAiChatMessage>) -> InfuResult<Option<String>> {
    Ok(None)
  }
}

/// A structured run has one terminal tool. Its arguments go to the caller for
/// validation, never to the executor. On the last round only this tool is offered.
pub(crate) enum ToolLoop<'a> {
  Chat { max_rounds: usize },
  Structured { answer: &'a OpenAiToolSpec, max_rounds: usize, max_calls: usize },
}

/// Stop on a terminal call or a reply without tool calls. The caller interprets the final message.
pub(crate) async fn run_with_tools(
  endpoint: &ChatEndpoint,
  messages: &mut Vec<OpenAiChatMessage>,
  specs: &[OpenAiToolSpec],
  mut tools: Tools<'_, impl ToolHost>,
  mode: ToolLoop<'_>,
  progress: &impl ModelProgress,
  mut log: Option<impl RunLog>,
) -> InfuResult<()> {
  let counts = CallCounts::default();
  let mut round = 0;
  let mut tool_rounds = 0;
  let mut calls = 0;
  let (answer, max_rounds, max_calls) = match mode {
    ToolLoop::Chat { max_rounds } => (None, max_rounds, usize::MAX),
    ToolLoop::Structured { answer, max_rounds, max_calls } => (Some(answer), max_rounds, max_calls),
  };
  let structured = answer.map(|tool| {
    let mut offered = specs.to_vec();
    offered.push(tool.clone());
    offered
  });
  loop {
    if let Some(log) = &mut log
      && let Some(text) = log.apply_steer(messages).await?
    {
      // Only the user's own words belong in the privacy review, never the partial output.
      tools.review_context.user_instruction.push_str("\n\n");
      tools.review_context.user_instruction.push_str(&text);
    }
    round += 1;
    let final_only = tool_rounds >= max_rounds || calls >= max_calls || specs.is_empty();
    let available = match answer {
      Some(tool) if final_only => std::slice::from_ref(tool),
      _ => structured.as_deref().unwrap_or(specs),
    };
    let payload = chat_completion_payload(endpoint, messages, available, answer.map(|_| "required"));
    tools.host.before_request().await?;
    let recording = match &mut log {
      Some(log) => {
        let number = log.request(endpoint, &payload).await?;
        Some((log, number))
      }
      None => None,
    };
    // Only interrupt inference. Dropping execute_round could lose a completed write,
    // or leave a tool call without the corresponding result in the next request.
    let reply = tokio::select! {
      biased;
      _ = tools.host.steering() => continue,
      reply = send_chat_completion(endpoint, &payload, round, progress) => reply,
    };
    if let Some((log, number)) = recording {
      log.response(number, &reply).await?;
    }
    let reply = reply?;
    let tool_calls = reply.tool_calls.as_deref().unwrap_or_default();
    if tool_calls.is_empty()
      || answer.is_some_and(|tool| final_only || tool_calls.iter().any(|call| call.function.name == tool.function.name))
    {
      messages.push(reply);
      return Ok(());
    }
    calls += tool_calls.len();
    if calls > max_calls {
      return Err(format!("Exceeded the limit of {max_calls} tool calls.").into());
    }
    if tool_rounds >= max_rounds {
      return Err(format!("Chat tool loop exceeded maximum tool rounds ({max_rounds}).").into());
    }

    tool_rounds += 1;
    let added =
      tools.execute_round(tool_calls, round, &counts, progress.request_id(), &endpoint.model, messages).await?;
    messages.push(reply);
    if let Some(log) = &mut log {
      for message in &added {
        log.message(message).await?;
      }
    }
    messages.extend(added);
  }
}

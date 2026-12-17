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
  backend::ChatEndpoint, chat_completion_payload, completed_model_round, send_chat_completion,
};

/// Record before sending and before consuming the reply, including a failed request.
/// The caller owns the log format and any metadata associated with a tool result.
pub(crate) trait RunLog {
  async fn request(&mut self, endpoint: &ChatEndpoint, payload: &OpenAiChatCompletionRequest) -> InfuResult<usize>;
  async fn response(&mut self, number: usize, result: &InfuResult<OpenAiChatMessage>) -> InfuResult<()>;
  async fn message(&mut self, message: &OpenAiChatMessage) -> InfuResult<()>;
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
    let round = tool_rounds + 1;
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
    progress.model_round_started(round).await;
    let reply = send_chat_completion(endpoint, &payload, round, progress).await;
    if let Some((log, number)) = recording {
      log.response(number, &reply).await?;
    }
    let mut completed = completed_model_round(endpoint, reply?, round, tool_rounds)?;
    // Keep provider-omitted ids consistent between calls and results on the next request.
    if !completed.tool_calls.is_empty() {
      completed.assistant_message.tool_calls = Some(completed.tool_calls.clone());
    }
    if completed.tool_calls.is_empty()
      || answer.is_some_and(|tool| {
        final_only || completed.tool_calls.iter().any(|call| call.function.name == tool.function.name)
      })
    {
      messages.push(completed.assistant_message);
      return Ok(());
    }
    calls += completed.tool_calls.len();
    if calls > max_calls {
      return Err(format!("Exceeded the limit of {max_calls} tool calls.").into());
    }
    if tool_rounds >= max_rounds {
      return Err(format!("Chat tool loop exceeded maximum tool rounds ({max_rounds}).").into());
    }

    tool_rounds += 1;
    messages.push(completed.assistant_message);
    let added = tools
      .execute_round(completed.tool_calls, completed.number, &counts, progress.request_id(), &endpoint.model)
      .await?;
    if let Some(log) = &mut log {
      for message in &added {
        log.message(message).await?;
      }
    }
    messages.extend(added);
  }
}

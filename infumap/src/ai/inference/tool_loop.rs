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

/// Stop at the first reply without tool calls. The caller interprets the final message.
pub(crate) async fn run_with_tools(
  endpoint: &ChatEndpoint,
  messages: &mut Vec<OpenAiChatMessage>,
  specs: &[OpenAiToolSpec],
  mut tools: Tools<'_, impl ToolHost>,
  max_tool_rounds: usize,
  progress: &impl ModelProgress,
  mut log: Option<impl RunLog>,
) -> InfuResult<()> {
  let counts = CallCounts::default();
  let mut tool_rounds = 0;
  loop {
    let round = tool_rounds + 1;
    let payload = chat_completion_payload(endpoint, messages, specs, None);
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
    let completed = completed_model_round(endpoint, reply?, round, tool_rounds)?;
    if completed.tool_calls.is_empty() {
      messages.push(completed.assistant_message);
      return Ok(());
    }
    if tool_rounds >= max_tool_rounds {
      return Err(format!("Chat tool loop exceeded maximum tool rounds ({max_tool_rounds}).").into());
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

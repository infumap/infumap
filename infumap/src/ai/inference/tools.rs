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

//! Execution of a batch of model tool calls. Hosts decide which calls are allowed
//! and supply local tools. MCP overrides must be applied before asking for approval.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use config::Config;
use futures_util::future::join_all;
use infusdk::util::infu::InfuResult;
use serde_json::Value;

use super::{OpenAiChatMessage, OpenAiToolCall, logging::*, mcp};
use crate::query_configuration::PrivacyMode;

pub(crate) fn tool_call_arguments_value(tool_call: &OpenAiToolCall) -> InfuResult<Value> {
  match &tool_call.function.arguments {
    Value::String(arguments) if arguments.trim().is_empty() => Ok(serde_json::json!({})),
    Value::String(arguments) => serde_json::from_str(arguments).map_err(|e| {
      format!("Could not parse arguments for tool '{}': {}", tool_call.function.name, error_chain_for_log(&e)).into()
    }),
    Value::Object(_) => Ok(tool_call.function.arguments.clone()),
    Value::Null => Ok(serde_json::json!({})),
    other => Err(
      format!(
        "Tool '{}' arguments must be a JSON object or JSON-encoded object string, got: {}",
        tool_call.function.name, other
      )
      .into(),
    ),
  }
}

/// A denied call returns its explanation to the model without executing or counting the call.
/// An approval may carry private host state bound to this particular call.
pub(crate) trait ToolHost {
  type Approval;
  async fn before_request(&self) -> InfuResult<()> {
    Ok(())
  }
  fn local_read_only(&self, name: &str) -> bool;
  fn local_external(&self, _name: &str, _arguments: &Value) -> bool {
    false
  }
  async fn authorize(
    &self,
    round: usize,
    call: &OpenAiToolCall,
    arguments: &Value,
    needs_approval: bool,
  ) -> Result<Self::Approval, String>;
  async fn local(&self, call: &OpenAiToolCall, arguments: &Value, approval: Self::Approval) -> InfuResult<String>;
  async fn started(&self, round: usize, call: &OpenAiToolCall, arguments: &Value);
  async fn finished(&self, round: usize, call: &OpenAiToolCall, arguments: &Value, result: &str, duration_ms: u64);
  fn after_round(&mut self, _counts: &CallCounts) -> Option<OpenAiChatMessage> {
    None
  }
}

#[derive(Default)]
pub(crate) struct CallCounts {
  call_counts: Mutex<HashMap<(String, String), usize>>,
}

impl CallCounts {
  fn next_call_number(&self, target: &mcp::MappedMcpToolTarget) -> usize {
    let mut counts = self.call_counts.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let count = counts.entry((target.server_id.clone(), target.mcp_name.clone())).or_default();
    *count += 1;
    *count
  }

  pub(crate) fn total(&self, tool: &str) -> usize {
    let counts = self.call_counts.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    counts.iter().filter(|((_, name), _)| name == tool).map(|(_, count)| *count).sum()
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
  Allow,
  Ask,
  Block,
}

fn tool_decision(privacy: PrivacyMode, external: bool, mandatory: bool) -> Decision {
  match (privacy, external) {
    (PrivacyMode::Private, true) => Decision::Block,
    // Until automated review is available every external call gets the existing interactive review.
    (PrivacyMode::Guarded, true) => Decision::Ask,
    _ if mandatory => Decision::Ask,
    _ => Decision::Allow,
  }
}

pub(crate) struct Tools<'a, H> {
  pub config: &'a Config,
  pub targets: &'a HashMap<String, mcp::MappedMcpToolTarget>,
  pub host: H,
  /// Only independently launched work has no initiating chat policy.
  pub privacy: Option<PrivacyMode>,
  pub mode: &'a str,
}

impl<H: ToolHost> Tools<'_, H> {
  /// Parallelize adjacent read-only calls, waiting at each write. Keep the model's
  /// order even if the calls finish out of order.
  pub(super) async fn execute_round(
    &mut self,
    calls: &[OpenAiToolCall],
    round: usize,
    counts: &CallCounts,
    request_id: &str,
    model: &str,
  ) -> InfuResult<Vec<OpenAiChatMessage>> {
    let read_only = |call: &OpenAiToolCall| {
      let name = &call.function.name;
      self.targets.get(name).map_or_else(|| self.host.local_read_only(name), |target| target.read_only)
    };
    let execute = |call| self.execute(call, round, counts, request_id, model);
    let mut messages = Vec::with_capacity(calls.len());
    let mut calls = calls.iter().peekable();
    while let Some(call) = calls.next() {
      if !read_only(&call) {
        messages.push(execute(call).await?);
        continue;
      }
      let mut batch = vec![call];
      while let Some(call) = calls.next_if(|call| read_only(call)) {
        batch.push(call);
      }
      for result in join_all(batch.into_iter().map(execute)).await {
        messages.push(result?);
      }
    }
    // A host reminder must never split a tool call from its result.
    messages.extend(self.host.after_round(counts));
    Ok(messages)
  }

  async fn authorize(
    &self,
    target: Option<&mcp::MappedMcpToolTarget>,
    round: usize,
    call: &OpenAiToolCall,
    arguments: &Value,
  ) -> Result<(Option<mcp::ChatToolServer>, H::Approval), String> {
    let server = target
      .map(|target| mcp::server_for_call(self.config, &target.server_id))
      .transpose()
      .map_err(|error| serde_json::json!({ "error": error.to_string() }).to_string())?;
    let decision = self.privacy.map_or(Decision::Allow, |privacy| {
      let (external, mandatory) = match &server {
        Some(server) => (server.external_requests, server.require_approval),
        None => (self.host.local_external(&call.function.name, arguments), false),
      };
      tool_decision(privacy, external, mandatory)
    });
    if decision == Decision::Block {
      return Err(serde_json::json!({ "error": "Private mode blocks external requests." }).to_string());
    }
    let approval = self.host.authorize(round, call, arguments, decision == Decision::Ask).await?;
    Ok((server, approval))
  }

  async fn execute(
    &self,
    tool_call: &OpenAiToolCall,
    round: usize,
    counts: &CallCounts,
    request_id: &str,
    model: &str,
  ) -> InfuResult<OpenAiChatMessage> {
    let target = self.targets.get(&tool_call.function.name);
    let mut arguments = tool_call_arguments_value(tool_call).unwrap_or_else(|_| serde_json::json!({}));
    if let (Some(target), Some(arguments)) = (target, arguments.as_object_mut()) {
      arguments.extend(target.argument_overrides.clone());
    }
    let (tool_result, duration_ms) = match self.authorize(target, round, tool_call, &arguments).await {
      Err(reason) => (reason, 0),
      Ok((server, approval)) => {
        self.host.started(round, tool_call, &arguments).await;
        let started_at = Instant::now();
        let result = if let (Some(target), Some(server)) = (target, server) {
          let number = counts.next_call_number(target);
          if *LLM_LOG_ENABLED {
            append_llm_json_log_section(
              "TOOL CALL CONTEXT",
              &serde_json::json!({
                "requestId": request_id,
                "callId": tool_call.id,
                "server": target.server_id,
                "tool": target.mcp_name,
                "number": number,
                "mode": self.mode,
                "model": model,
                "arguments": arguments,
              }),
            );
          }
          mcp::call_mapped_tool(&server, &target.mcp_name, arguments.clone()).await?
        } else {
          self.host.local(tool_call, &arguments, approval).await?
        };
        (result, started_at.elapsed().as_millis() as u64)
      }
    };
    self.host.finished(round, tool_call, &arguments, &tool_result, duration_ms).await;
    if *LLM_LOG_ENABLED {
      append_llm_log_section(&tool_result_log_title(tool_call, &arguments), &tool_result);
    }
    Ok(OpenAiChatMessage::tool(tool_call.id.clone(), tool_result))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use Decision::*;
  use PrivacyMode::*;

  #[test]
  fn privacy_and_mandatory_approval_are_independent() {
    for mode in [Private, Guarded, Unrestricted] {
      assert_eq!(tool_decision(mode, false, false), Allow);
      assert_eq!(tool_decision(mode, false, true), Ask);
    }
    for mandatory in [false, true] {
      assert_eq!(tool_decision(Private, true, mandatory), Block);
      assert_eq!(tool_decision(Guarded, true, mandatory), Ask);
    }
    assert_eq!(tool_decision(Unrestricted, true, true), Ask);
    assert_eq!(tool_decision(Unrestricted, true, false), Allow);
  }
}

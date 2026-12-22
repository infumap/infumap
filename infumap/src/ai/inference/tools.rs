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
//! and supply local tools.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use config::Config;
use futures_util::future::join_all;
use infusdk::util::infu::InfuResult;
use serde_json::Value;

use super::{
  OpenAiChatMessage, OpenAiToolCall,
  logging::*,
  mcp,
  privacy::{self, Action, Proposal, RecordedAction, ReviewContext},
};
use crate::query_configuration::{MAX_CHAT_TOPICS, PrivacyMode};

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
  async fn steering(&self) {
    std::future::pending().await
  }
  async fn before_request(&self) -> InfuResult<()> {
    Ok(())
  }
  fn local_read_only(&self, name: &str) -> bool;
  /// Only the externally transmitted part of a local operation, e.g. download URLs.
  fn local_disclosure(&self, _name: &str, _arguments: &Value) -> Option<Value> {
    None
  }
  async fn reviewing(&self) -> InfuResult<Vec<String>>;
  async fn reviewed(&self, review: privacy::PrivacyReview);
  async fn authorize(
    &self,
    round: usize,
    call: &OpenAiToolCall,
    arguments: &Value,
    approval_reason: Option<&str>,
    suggested_topic: Option<&str>,
  ) -> Result<Self::Approval, String>;
  async fn local(&self, call: &OpenAiToolCall, arguments: &Value, approval: Self::Approval) -> InfuResult<String>;
  async fn started(&self, round: usize, call: &OpenAiToolCall, arguments: &Value);
  /// A refused call has no execution time, even though an executed call can finish in zero milliseconds.
  async fn finished(
    &self,
    round: usize,
    call: &OpenAiToolCall,
    arguments: &Value,
    result: &str,
    duration_ms: Option<u64>,
  );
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
  Review,
  Block,
}

fn tool_decision(privacy: PrivacyMode, external: bool, mandatory: bool) -> Decision {
  match (privacy, external) {
    (PrivacyMode::Private, true) => Decision::Block,
    (PrivacyMode::Guarded, true) => Decision::Review,
    _ if mandatory => Decision::Ask,
    _ => Decision::Allow,
  }
}

enum Disclosure {
  AllArguments,
  Downloads(Value),
}

/// Review and dispatch the same arguments. A missing verdict can
/// never turn into permission. The host still checks scope immediately before dispatch.
struct PreparedCall<'a> {
  call: &'a OpenAiToolCall,
  arguments: Value,
  route: Option<(&'a mcp::MappedMcpToolTarget, mcp::ChatToolServer)>,
  disclosure: Option<Disclosure>,
  approval_reason: Option<String>,
  suggested_topic: Option<String>,
  refusal: Option<String>,
}

impl PreparedCall<'_> {
  fn proposal(&self, id: usize) -> Option<Proposal<'_>> {
    let arguments = match self.disclosure.as_ref()? {
      Disclosure::AllArguments => &self.arguments,
      Disclosure::Downloads(urls) => urls,
    };
    let (destination, tool) =
      self.route.as_ref().map_or(("web_download_url", self.call.function.name.as_str()), |(target, server)| {
        (server.id.as_str(), target.mcp_name.as_str())
      });
    Some(Proposal { id, destination, tool, arguments })
  }
}

pub(crate) struct Tools<'a, H> {
  pub config: &'a Config,
  pub targets: &'a HashMap<String, mcp::MappedMcpToolTarget>,
  pub host: H,
  /// Only independently launched work has no initiating chat policy.
  pub privacy: Option<PrivacyMode>,
  pub review_context: ReviewContext<'a>,
  pub mode: &'a str,
}

impl<'t, H: ToolHost> Tools<'t, H> {
  /// Parallelize adjacent read-only calls, waiting at each write. Keep the model's
  /// order even if the calls finish out of order.
  pub(super) async fn execute_round(
    &mut self,
    calls: &[OpenAiToolCall],
    round: usize,
    counts: &CallCounts,
    request_id: &str,
    model: &str,
    history: &[OpenAiChatMessage],
  ) -> InfuResult<Vec<OpenAiChatMessage>> {
    let mut prepared = calls.iter().map(|call| self.prepare(call)).collect::<Vec<_>>();
    // Review once, including calls on both sides of write barriers. Never use
    // model-supplied call IDs to bind decisions to requests.
    let mut proposals = Vec::new();
    for item in &prepared {
      if let Some(proposal) = item.proposal(proposals.len()) {
        proposals.push(proposal);
      }
    }
    if !proposals.is_empty() {
      let earlier_tools = history
        .iter()
        .rev()
        .filter_map(|message| message.tool_calls.as_ref())
        .flatten()
        .map(|call| call.function.name.as_str())
        .take(32)
        .collect::<Vec<_>>();
      let started = Instant::now();
      let mut trace = privacy::PrivacyReview { round, ..Default::default() };
      let verdicts = match self.host.reviewing().await {
        Ok(topics) => {
          self.review_context.authorized_topics = topics;
          tokio::select! {
            biased;
            _ = self.host.steering() => privacy::require_approval(&mut trace, proposals.len(), "User changed the request."),
            verdicts = privacy::review(self.config, &self.review_context, &earlier_tools, &proposals, &mut trace) => verdicts,
          }
        }
        Err(_) => privacy::require_approval(&mut trace, proposals.len(), "Could not load topic permissions."),
      };
      trace.duration_ms = started.elapsed().as_millis() as u64;
      for (item, verdict) in prepared.iter_mut().filter(|item| item.disclosure.is_some()).zip(verdicts) {
        let mandatory = item.route.as_ref().is_some_and(|(_, server)| server.require_approval);
        let decision = match verdict.decision {
          Action::Allow => {
            if !mandatory {
              item.approval_reason = None;
            }
            RecordedAction::Allow
          }
          Action::Ask => {
            item.approval_reason = Some(verdict.reason.clone());
            item.suggested_topic = verdict.suggested_topic.filter(|topic| {
              let topics = &self.review_context.authorized_topics;
              !mandatory && topics.len() < MAX_CHAT_TOPICS && !topics.iter().any(|t| t.eq_ignore_ascii_case(topic))
            });
            RecordedAction::Ask
          }
        };
        trace.calls.push(privacy::ReviewedCall {
          call_id: item.call.id.clone(),
          decision,
          reason: verdict.reason,
          approval: item.approval_reason.is_some().then_some(privacy::ReviewApproval::Required),
        });
      }
      self.host.reviewed(trace).await;
    }
    let read_only = |item: &PreparedCall| {
      item
        .route
        .as_ref()
        .map_or_else(|| self.host.local_read_only(&item.call.function.name), |(target, _)| target.read_only)
    };
    let execute = |item| self.execute(item, round, counts, request_id, model);
    let mut messages = Vec::with_capacity(calls.len());
    let mut calls = prepared.into_iter().peekable();
    while let Some(call) = calls.next() {
      if !read_only(&call) {
        messages.push(execute(call).await?);
        continue;
      }
      let mut batch = vec![call];
      while let Some(call) = calls.next_if(&read_only) {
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

  fn prepare<'a>(&self, call: &'a OpenAiToolCall) -> PreparedCall<'a>
  where
    't: 'a,
  {
    let name = &call.function.name;
    let mut item = PreparedCall {
      call,
      arguments: Value::Null,
      route: None,
      disclosure: None,
      approval_reason: None,
      suggested_topic: None,
      refusal: None,
    };
    item.arguments = match tool_call_arguments_value(call) {
      Ok(arguments @ Value::Object(_)) => arguments,
      _ => {
        item.refusal = Some("Tool arguments must be a JSON object.".into());
        return item;
      }
    };
    if let Some(target) = self.targets.get(name) {
      let server = match mcp::server_for_call(self.config, &target.server_id) {
        Ok(server) => server,
        Err(error) => {
          item.refusal = Some(error.to_string());
          return item;
        }
      };
      item.route = Some((target, server));
    }
    // Independently started work skips chat privacy review. Source approval still applies.
    let privacy = self.privacy.unwrap_or(PrivacyMode::Unrestricted);
    let (disclosure, mandatory) = match &item.route {
      Some((_, server)) => (server.external_requests.then_some(Disclosure::AllArguments), server.require_approval),
      None => (self.host.local_disclosure(name, &item.arguments).map(Disclosure::Downloads), false),
    };
    match tool_decision(privacy, disclosure.is_some(), mandatory) {
      Decision::Allow => {}
      Decision::Block => item.refusal = Some("Private mode blocks external requests.".into()),
      Decision::Ask => item.approval_reason = Some("This server requires approval.".into()),
      Decision::Review => {
        item.approval_reason =
          Some(if mandatory { "This server requires approval." } else { "Privacy review required." }.into());
        item.disclosure = disclosure;
      }
    }
    item
  }

  async fn execute(
    &self,
    item: PreparedCall<'_>,
    round: usize,
    counts: &CallCounts,
    request_id: &str,
    model: &str,
  ) -> InfuResult<OpenAiChatMessage> {
    let PreparedCall { call: tool_call, arguments, route, approval_reason, suggested_topic, refusal, .. } = item;
    let authorization = match refusal {
      Some(reason) => Err(serde_json::json!({ "error": reason }).to_string()),
      None => {
        self.host.authorize(round, tool_call, &arguments, approval_reason.as_deref(), suggested_topic.as_deref()).await
      }
    };
    let (tool_result, duration_ms) = match authorization {
      Err(reason) => (reason, None),
      Ok(approval) => {
        self.host.started(round, tool_call, &arguments).await;
        let started_at = Instant::now();
        let result = if let Some((target, server)) = route {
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
        (result, Some(started_at.elapsed().as_millis() as u64))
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
      assert_eq!(tool_decision(Guarded, true, mandatory), Review);
    }
    assert_eq!(tool_decision(Unrestricted, true, true), Ask);
    assert_eq!(tool_decision(Unrestricted, true, false), Allow);
  }
}

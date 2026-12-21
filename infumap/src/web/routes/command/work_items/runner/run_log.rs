// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! One log per attempt. The editor reads the same exchanges while the runner fills them
//! and after the last-run file replaces them. Never include these in item or container sync.

use super::super::super::workspace_tools::tool_finished_activity;
use super::*;
use crate::ai::inference::{
  ModelProgress, OpenAiChatCompletionRequest, OpenAiChatMessage, OpenAiToolCall, RunLog, backend::ChatEndpoint,
  new_chat_request_id, split_thinking, tool_call_arguments_value,
};
use crate::ai::model_activity::{ActivityRound, ActivityToolCall, ActivityToolCallStatus};
use crate::web::serve::{forbidden_response, full_body, internal_server_error_response, not_found_response};
use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use hyper::Response;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkLog {
  work_item_id: Uid,
  started_at: i64,
  finished_at: Option<i64>,
  outcome: String,
  model: Option<ChatModelSelection>,
  exchanges: Vec<Exchange>,
}

#[derive(Serialize, Deserialize)]
struct Exchange {
  request: Value,
  #[serde(default, rename = "privacyReview", skip_serializing_if = "Option::is_none")]
  privacy_review: Option<crate::ai::inference::PrivacyReview>,
  reply: Option<OpenAiChatMessage>,
  #[serde(skip_serializing_if = "Option::is_none")]
  error: Option<String>,
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  partial: bool,
  // Until the next request includes them, or if the run fails before sending it.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  results: Vec<OpenAiChatMessage>,
}

pub(super) struct Running {
  pub(super) stop: Notify,
  pub(super) owner_id: Uid,
  request_id: String,
  log: Mutex<WorkLog>,
}

impl Running {
  pub(super) fn new(id: &Uid, owner_id: Uid) -> Self {
    Self {
      stop: Notify::new(),
      owner_id,
      request_id: new_chat_request_id(),
      log: Mutex::new(WorkLog {
        work_item_id: id.clone(),
        started_at: unix_now_secs_i64().unwrap_or_default(),
        finished_at: None,
        outcome: "running".to_owned(),
        model: None,
        exchanges: vec![],
      }),
    }
  }

  pub(super) fn set_model(&self, model: ChatModelSelection) {
    self.log.lock().unwrap().model = Some(model);
  }

  pub(super) fn finish(&self, finished_at: i64, outcome: String) {
    let mut log = self.log.lock().unwrap();
    log.finished_at = Some(finished_at);
    log.outcome = outcome;
  }

  pub(super) fn bytes(&self, activity: bool) -> InfuResult<Vec<u8>> {
    let log = self.log.lock().unwrap();
    if activity { log.activity() } else { Ok(serde_json::to_vec_pretty(&*log)?) }
  }

  pub(super) fn record_review(&self, mut review: crate::ai::inference::PrivacyReview) {
    let mut log = self.log.lock().unwrap();
    // Repair attempts restart the tool loop counter. The log numbers exchanges continuously.
    review.round = log.exchanges.len();
    log.exchanges.last_mut().unwrap().privacy_review = Some(review);
  }

  pub(super) fn record_result(&self, call: &OpenAiToolCall, text: &str) {
    let mut log = self.log.lock().unwrap();
    let exchange = log.exchanges.last_mut().unwrap();
    exchange.results.push(OpenAiChatMessage::tool(call.id.clone(), text.to_owned()));
  }

  fn delta(&self, text: String, reasoning: bool) {
    let mut log = self.log.lock().unwrap();
    // A repair starts numbering rounds at 1 again. The latest request is always the one streaming.
    let exchange = log.exchanges.last_mut().unwrap();
    exchange.partial = true;
    let reply = exchange.reply.get_or_insert_with(|| OpenAiChatMessage::text("assistant", String::new()));
    let field = if reasoning { &mut reply.reasoning_content } else { &mut reply.content };
    field.get_or_insert_default().push_str(&text);
  }
}

impl ModelProgress for Running {
  fn request_id(&self) -> &str {
    &self.request_id
  }

  async fn reasoning_delta(&self, _: usize, text: String) {
    self.delta(text, true);
  }

  async fn answer_delta(&self, _: usize, text: String) {
    self.delta(text, false);
  }
}

impl RunLog for &Running {
  async fn request(&mut self, _: &ChatEndpoint, payload: &OpenAiChatCompletionRequest) -> InfuResult<usize> {
    let mut log = self.log.lock().unwrap();
    let index = log.exchanges.len();
    // The first request gives the endpoint settings and inputs. Subsequent requests
    // need only new messages and the tools still offered (the last can be answer-only).
    let request = if let Some(previous) = log.exchanges.last_mut() {
      let offset = payload.messages.iter().rposition(|m| m.role == "assistant").map_or(0, |i| i + 1);
      previous.results.clear();
      json!({
        "messagesFrom": offset,
        "messages": &payload.messages[offset..],
        "tools": payload.tools,
        "tool_choice": payload.tool_choice,
      })
    } else {
      serde_json::to_value(payload)?
    };
    log.exchanges.push(Exchange {
      request,
      privacy_review: None,
      reply: None,
      partial: false,
      error: None,
      results: vec![],
    });
    Ok(index)
  }

  async fn response(&mut self, number: usize, result: &InfuResult<OpenAiChatMessage>) -> InfuResult<()> {
    let mut log = self.log.lock().unwrap();
    let exchange = &mut log.exchanges[number];
    match result {
      Ok(message) => {
        exchange.reply = Some(message.clone());
        exchange.partial = false;
      }
      Err(error) => exchange.error = Some(error.to_string()),
    }
    Ok(())
  }

  async fn message(&mut self, _: &OpenAiChatMessage) -> InfuResult<()> {
    // ToolHost records each result as it arrives, even while other calls are still running.
    Ok(())
  }
}

impl WorkLog {
  fn activity(&self) -> InfuResult<Vec<u8>> {
    let mut rounds = Vec::new();
    for (index, exchange) in self.exchanges.iter().enumerate() {
      let Some(reply) = &exchange.reply else { continue };
      let mut reasoning = reply.reasoning_content.clone().unwrap_or_default();
      let (inline, answer) = split_thinking(reply.content.as_deref().unwrap_or_default());
      if !inline.is_empty() && !reasoning.is_empty() {
        reasoning.push('\n');
      }
      reasoning.push_str(inline);

      // Call ids can repeat in another round. Only look in the immediately following request.
      let next = self.exchanges.get(index + 1);
      let mut tool_calls = Vec::new();
      for call in reply.tool_calls.as_deref().unwrap_or_default() {
        let mut activity = ActivityToolCall::from_call(call);
        let args = tool_call_arguments_value(call).unwrap_or_else(|_| call.function.arguments.clone());
        let result = match next {
          Some(next) => next.request["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["role"] == "tool" && m["tool_call_id"] == call.id)
            .and_then(|m| m["content"].as_str()),
          None => exchange
            .results
            .iter()
            .find(|m| m.tool_call_id.as_ref() == Some(&call.id))
            .and_then(|m| m.content.as_deref()),
        };
        if let Some(result) = result {
          let (summary, preview) = tool_finished_activity(&activity.name, &args, result);
          activity.summary = Some(if activity.name == ANSWER_TOOL { "Retry requested".to_owned() } else { summary });
          activity.result_preview = Some(preview);
        } else if call.function.name != ANSWER_TOOL {
          if self.finished_at.is_none() && next.is_none() {
            activity.status = ActivityToolCallStatus::Running;
          } else {
            activity.summary = Some("No result recorded".to_owned());
          }
        }
        activity.arguments = Some(args);
        tool_calls.push(activity);
      }
      rounds.push(ActivityRound {
        number: index + 1,
        info: None,
        privacy_review: exchange.privacy_review.clone(),
        reasoning,
        answer: answer.to_owned(),
        tool_calls,
        complete: !exchange.partial || self.finished_at.is_some(),
      });
    }
    Ok(serde_json::to_vec(&json!({
      "startedAt": self.started_at, "finishedAt": self.finished_at, "outcome": self.outcome, "rounds": rounds
    }))?)
  }
}

pub(crate) async fn serve_work_run(
  user_id: Option<&Uid>,
  id: &Uid,
  activity: bool,
) -> Response<BoxBody<Bytes, hyper::Error>> {
  let Some(user_id) = user_id else { return forbidden_response() };
  let Ok(runner) = runner() else { return internal_server_error_response("Work runner unavailable.") };
  match runner.read_log(user_id, id, activity).await {
    Ok(Some(bytes)) => Response::builder()
      .header(hyper::header::CONTENT_TYPE, if activity { "application/json" } else { "text/plain; charset=utf-8" })
      .header(hyper::header::CONTENT_DISPOSITION, format!("inline; filename=\"{id}.json\""))
      .header("X-Content-Type-Options", "nosniff")
      .header(hyper::header::CACHE_CONTROL, "private, no-store")
      .body(full_body(bytes))
      .unwrap(),
    Ok(None) => not_found_response(),
    Err(error) => {
      warn!("Could not read work item '{id}' log: {error}");
      internal_server_error_response("Could not read the work item log.")
    }
  }
}

impl WorkRunner {
  pub(in crate::web::routes::command::work_items) async fn read_log(
    &self,
    user_id: &Uid,
    id: &Uid,
    activity: bool,
  ) -> InfuResult<Option<Vec<u8>>> {
    let (path, live) = {
      let db = self.db.lock().await;
      // Even when the answer is shared, its inputs and tool results are private to the owner.
      let Ok(item) = db.item.get(id) else { return Ok(None) };
      if &item.owner_id != user_id || item.item_type != infusdk::item::ItemType::Work || super::super::is_recipe(item) {
        return Ok(None);
      }
      let Some(run) = item.work.as_ref().and_then(|work| work.run.as_ref()) else { return Ok(None) };
      if run.status == WorkStatus::Queued {
        return Ok(None);
      }
      let live = self.queue().running.get(id).cloned();
      let live = live.filter(|log| &log.owner_id == user_id && run.error.as_deref() != Some("Cancelled."));
      (last_run_log_path(db.item.data_dir(), user_id, id)?, live)
    };
    if let Some(live) = live {
      return live.bytes(activity).map(Some);
    }
    let bytes = match tokio::fs::read(path).await {
      Ok(bytes) => bytes,
      Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
      Err(error) => return Err(error.into()),
    };
    if !activity {
      return Ok(Some(bytes));
    }
    serde_json::from_slice::<WorkLog>(&bytes)?.activity().map(Some)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn work_review_is_activity_and_raw_log_data_only() {
    let id = infusdk::util::uid::new_uid();
    let running = Running::new(&id, id.clone());
    let exchange = || Exchange {
      request: json!({"messages":[]}),
      reply: Some(OpenAiChatMessage::text("assistant", "text".into())),
      error: None,
      partial: false,
      results: vec![],
      privacy_review: None,
    };
    running.log.lock().unwrap().exchanges.extend([exchange(), exchange()]);
    running.record_review(crate::ai::inference::PrivacyReview {
      round: 1,
      request: Some(json!({"model":"local-judge"})),
      ..Default::default()
    });
    let bytes = running.bytes(false).unwrap();
    let saved: WorkLog = serde_json::from_slice(&bytes).unwrap();
    let raw: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(raw["exchanges"][0].get("privacyReview").is_none());
    let reviewed = &raw["exchanges"][1];
    assert_eq!(reviewed["privacyReview"]["round"], 2);
    assert!(!reviewed["request"].to_string().contains("local-judge"));
    let activity: Value = serde_json::from_slice(&saved.activity().unwrap()).unwrap();
    assert_eq!(activity["rounds"][1]["privacyReview"], reviewed["privacyReview"]);
  }
}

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

//! Collects a live chat turn's activity (model rounds and tool calls) from the stream events it sends, so the
//! transcript records what the turn dropdown showed. This mirrors `reduceQueryChatStreamEvent` in the client's
//! chat.ts; keep the two in step.

use serde::Serialize;
use serde_json::Value;

use super::ChatStreamEventKind;
use crate::ai::chat_transcripts::ContextTokenCount;
use crate::ai::model_activity::{ActivityRound, ActivityToolCall, ActivityToolCallStatus};

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ActivityPhase {
  #[default]
  Submitted,
  Thinking,
  Answering,
  AwaitingApproval,
  UsingTools,
  Materializing,
  Complete,
  Cancelled,
  Error,
  Interrupted,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ActivitySnapshot {
  pub(super) phase: ActivityPhase,
  pub(super) status_text: String,
  pub(super) rounds: Vec<ActivityRound>,
  pub(super) answer_preview: String,
  pub(super) context_tokens: Option<ContextTokenCount>,
}

#[derive(Default)]
pub(super) struct ChatActivity {
  rounds: Vec<ActivityRound>,
  context_tokens: Option<ContextTokenCount>,
  phase: ActivityPhase,
  status_text: String,
}

impl ChatActivity {
  pub(super) fn apply(&mut self, event: &ChatStreamEventKind) {
    match event {
      ChatStreamEventKind::ContextTokens { tokens, exact } => {
        self.context_tokens = Some(ContextTokenCount { tokens: *tokens, exact: *exact });
      }
      ChatStreamEventKind::ModelRoundStarted { round, info } => {
        self.complete_rounds();
        let current = self.round(*round);
        current.complete = false;
        current.info = Some(info.as_ref().clone());
      }
      ChatStreamEventKind::ReasoningDelta { round, text } => self.round(*round).reasoning.push_str(text),
      ChatStreamEventKind::AnswerDelta { round, text } => self.round(*round).answer.push_str(text),
      ChatStreamEventKind::ToolApprovalRequired { round, call_id, name, source, query, url, arguments, preview } => {
        let round = self.round(*round);
        round.complete = true;
        round.tool_calls.retain(|tool_call| tool_call.call_id != *call_id);
        round.tool_calls.push(ActivityToolCall {
          call_id: call_id.clone(),
          name: name.clone(),
          source: source.clone(),
          status: ActivityToolCallStatus::AwaitingApproval,
          summary: None,
          arguments: non_null(arguments),
          query: query.clone(),
          url: url.clone(),
          duration_ms: None,
          result_preview: None,
          preview: preview.clone(),
        });
      }
      ChatStreamEventKind::ToolCallStarted { round, call_id, name, arguments } => {
        let round = self.round(*round);
        round.complete = true;
        let existing_index = round.tool_calls.iter().position(|tool_call| tool_call.call_id == *call_id);
        let existing = existing_index.map(|index| round.tool_calls.remove(index));
        round.tool_calls.push(ActivityToolCall {
          call_id: call_id.clone(),
          name: name.clone(),
          status: ActivityToolCallStatus::Running,
          source: existing.as_ref().and_then(|e| e.source.clone()),
          summary: None,
          arguments: non_null(arguments).or_else(|| existing.as_ref().and_then(|e| e.arguments.clone())),
          query: existing.as_ref().and_then(|e| e.query.clone()),
          url: existing.as_ref().and_then(|e| e.url.clone()),
          duration_ms: None,
          result_preview: None,
          // Only while it waits: once decided, the call's result says what it did.
          preview: None,
        });
      }
      ChatStreamEventKind::ToolCallFinished {
        round,
        call_id,
        name,
        summary,
        arguments,
        duration_ms,
        result_preview,
      } => {
        let round = self.round(*round);
        round.complete = true;
        let existing_index = round.tool_calls.iter().position(|tool_call| tool_call.call_id == *call_id);
        let existing = existing_index.map(|index| &round.tool_calls[index]);
        let completed = ActivityToolCall {
          call_id: call_id.clone(),
          name: name.clone(),
          status: ActivityToolCallStatus::Complete,
          source: existing.and_then(|e| e.source.clone()),
          summary: Some(summary.clone()),
          arguments: existing.and_then(|e| e.arguments.clone()).or_else(|| arguments.clone()),
          query: existing.and_then(|e| e.query.clone()),
          url: existing.and_then(|e| e.url.clone()),
          duration_ms: Some(*duration_ms),
          result_preview: non_null(result_preview),
          preview: None,
        };
        match existing_index {
          Some(index) => round.tool_calls[index] = completed,
          None => round.tool_calls.push(completed),
        }
      }
      ChatStreamEventKind::Materializing
      | ChatStreamEventKind::FinalItems { .. }
      | ChatStreamEventKind::Cancelled
      | ChatStreamEventKind::Error { .. } => self.complete_rounds(),
      _ => {}
    }
    let status = match event {
      ChatStreamEventKind::Status { text, privacy, response } => {
        if let Some(update) = response {
          self.round(update.round).info = Some(update.info.clone());
        }
        match privacy.as_deref() {
          Some(super::ReviewUpdate::Reviewed { review }) => {
            self.round(review.round).privacy_review = Some(review.clone());
          }
          Some(super::ReviewUpdate::Approval { round, call_id, outcome }) => {
            if let Some(review) = &mut self.round(*round).privacy_review
              && let Some(call) = review.calls.iter_mut().find(|call| &call.call_id == call_id)
            {
              call.approval = Some(*outcome);
            }
          }
          None => {}
        }
        self.status_text = text.clone();
        return;
      }
      ChatStreamEventKind::Steered { .. } => (ActivityPhase::Thinking, "Applying your message".to_owned()),
      ChatStreamEventKind::ModelRoundStarted { .. } => (ActivityPhase::Thinking, "Asking model".to_owned()),
      ChatStreamEventKind::ReasoningDelta { .. } => (ActivityPhase::Thinking, "Thinking".to_owned()),
      ChatStreamEventKind::AnswerDelta { .. } => (ActivityPhase::Answering, "Writing response".to_owned()),
      ChatStreamEventKind::ToolApprovalRequired { .. } => {
        (ActivityPhase::AwaitingApproval, "Waiting for approval".to_owned())
      }
      ChatStreamEventKind::ToolCallStarted { name, .. } => (ActivityPhase::UsingTools, format!("Running {name}")),
      ChatStreamEventKind::ToolCallFinished { summary, .. } => (ActivityPhase::UsingTools, summary.clone()),
      ChatStreamEventKind::Materializing => (ActivityPhase::Materializing, "Adding response".to_owned()),
      ChatStreamEventKind::FinalItems { .. } => (ActivityPhase::Complete, "Chat complete".to_owned()),
      ChatStreamEventKind::Cancelled => (ActivityPhase::Cancelled, "Chat cancelled".to_owned()),
      ChatStreamEventKind::Error { .. } => (ActivityPhase::Error, "Chat failed".to_owned()),
      _ => return,
    };
    (self.phase, self.status_text) = status;
  }

  pub(super) fn response_info(&self, number: usize) -> Option<super::ResponseInfo> {
    self.get_round(number)?.info.clone()
  }

  pub(super) fn get_round(&self, number: usize) -> Option<&ActivityRound> {
    self.rounds.iter().rev().find(|round| round.number == number)
  }

  pub(super) fn snapshot(&self) -> ActivitySnapshot {
    ActivitySnapshot {
      phase: self.phase,
      status_text: if self.status_text.is_empty() { "Preparing request".to_owned() } else { self.status_text.clone() },
      rounds: self.rounds.clone(),
      answer_preview: self.rounds.last().map(|round| round.answer.clone()).unwrap_or_default(),
      context_tokens: self.context_tokens,
    }
  }

  /// The rounds as the client has them once the turn ends, however it ended: every round complete. A tool call
  /// that was running or awaiting approval keeps that status, but not a write preview: the preview is for deciding,
  /// and a 200-item one would otherwise sit in the transcript for good.
  pub(super) fn finished_rounds(&self) -> Vec<ActivityRound> {
    let finish = |mut round: ActivityRound| {
      round.complete = true;
      round.tool_calls.iter_mut().for_each(|call| call.preview = None);
      round
    };
    self.rounds.iter().cloned().map(finish).collect()
  }

  pub(super) fn context_tokens(&self) -> Option<ContextTokenCount> {
    self.context_tokens
  }

  fn complete_rounds(&mut self) {
    for round in &mut self.rounds {
      round.complete = true;
    }
  }

  fn round(&mut self, number: usize) -> &mut ActivityRound {
    let index = match self.rounds.iter().position(|round| round.number == number) {
      Some(index) => index,
      None => {
        self.rounds.push(ActivityRound {
          number,
          info: None,
          privacy_review: None,
          reasoning: String::new(),
          answer: String::new(),
          tool_calls: vec![],
          complete: false,
        });
        self.rounds.len() - 1
      }
    };
    &mut self.rounds[index]
  }
}

fn non_null(value: &Value) -> Option<Value> {
  (!value.is_null()).then(|| value.clone())
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  fn apply_all(events: Vec<ChatStreamEventKind>) -> ChatActivity {
    let mut activity = ChatActivity::default();
    for event in &events {
      activity.apply(event);
    }
    activity
  }

  #[test]
  fn review_survives_reconnect_and_records_the_human_decision_for_its_round() {
    use super::super::{ReviewUpdate, TurnOutcome, end_record};
    use crate::ai::inference::{PrivacyReview, ReviewApproval};
    let mut activity = ChatActivity::default();
    for round in 1..=2 {
      let review: PrivacyReview = serde_json::from_value(json!({
        "round":round, "durationMs":34,"request":{"model":"judge"},"response":{"usage":{"prompt_tokens":431}},
        "calls":[{"callId":"reused","decision":"ask","reason":"Health","approval":"required"}]
      }))
      .unwrap();
      let event = ChatStreamEventKind::Status {
        text: "reviewed".into(),
        response: None,
        privacy: Some(Box::new(ReviewUpdate::Reviewed { review })),
      };
      assert_eq!(serde_json::to_value(&event).unwrap()["privacy"]["review"]["round"], round);
      activity.apply(&event);
      let outcome = if round == 1 { ReviewApproval::Approved } else { ReviewApproval::Declined };
      let decision = ChatStreamEventKind::Status {
        text: "decided".into(),
        response: None,
        privacy: Some(Box::new(ReviewUpdate::Approval { round, call_id: "reused".into(), outcome })),
      };
      assert_eq!(serde_json::to_value(&decision).unwrap()["privacy"]["callId"], "reused");
      activity.apply(&decision);
    }
    let snapshot = serde_json::to_value(activity.snapshot()).unwrap();
    let end =
      serde_json::to_value(end_record("turn", TurnOutcome::Completed, None, activity.finished_rounds(), None)).unwrap();
    for (i, result) in ["approved", "declined"].iter().enumerate() {
      assert_eq!(snapshot["rounds"][i]["privacyReview"], end["privacyReviews"][i]);
      assert_eq!(end["privacyReviews"][i]["calls"][0]["approval"], *result);
    }
  }

  #[test]
  fn rejected_call_keeps_malformed_arguments() {
    let call = serde_json::from_value(json!({
      "id":"bad","function":{"name":"search","arguments":"{bad json"}
    }))
    .unwrap();
    let event = ChatStreamEventKind::tool_call_finished(1, &call, "Invalid arguments".into(), None, Value::Null);
    let activity = apply_all(vec![event]);
    assert_eq!(activity.snapshot().rounds[0].tool_calls[0].arguments, Some(json!("{bad json")));
  }

  #[test]
  fn collects_rounds_text_and_tool_calls() {
    let executed = serde_json::from_value(json!({
      "id":"c1","function":{"name":"web_search","arguments":{"query":"rust"}}
    }))
    .unwrap();
    let refused = serde_json::from_value(json!({
      "id":"c2","function":{"name":"search","arguments":"{\"text\":\"blocked\"}"}
    }))
    .unwrap();
    let finished = ChatStreamEventKind::tool_call_finished(1, &executed, "3 results".into(), Some(42), json!({"n":3}));
    let rejected = ChatStreamEventKind::tool_call_finished(1, &refused, "Blocked".into(), None, Value::Null);
    assert!(serde_json::to_value(&finished).unwrap().get("arguments").is_none());
    assert_eq!(serde_json::to_value(&rejected).unwrap()["arguments"], json!({"text":"blocked"}));
    let activity = apply_all(vec![
      ChatStreamEventKind::status("Preparing request"),
      ChatStreamEventKind::ModelRoundStarted { round: 1, info: Box::default() },
      ChatStreamEventKind::ReasoningDelta { round: 1, text: "think ".to_owned() },
      ChatStreamEventKind::ReasoningDelta { round: 1, text: "more".to_owned() },
      ChatStreamEventKind::tool_approval_required(
        1,
        "c1",
        "web_search",
        Some("rust".to_owned()),
        None,
        json!({ "query": "rust" }),
        None,
      ),
      ChatStreamEventKind::tool_call_started(1, "c1", "web_search", Value::Null),
      finished,
      rejected,
      ChatStreamEventKind::ModelRoundStarted { round: 2, info: Box::default() },
      ChatStreamEventKind::AnswerDelta { round: 2, text: "The ".to_owned() },
      ChatStreamEventKind::AnswerDelta { round: 2, text: "answer".to_owned() },
      ChatStreamEventKind::context_tokens(100, true),
    ]);

    assert_eq!(activity.rounds.len(), 2);
    let first = &activity.rounds[0];
    assert_eq!(first.reasoning, "think more");
    assert!(first.complete);
    assert_eq!(first.tool_calls.len(), 2);
    let web = &first.tool_calls[0];
    assert_eq!(web.status, ActivityToolCallStatus::Complete);
    assert_eq!(web.summary.as_deref(), Some("3 results"));
    assert_eq!(web.arguments, Some(json!({ "query": "rust" })));
    assert_eq!(web.query.as_deref(), Some("rust"));
    assert_eq!(web.duration_ms, Some(42));
    assert_eq!(web.result_preview, Some(json!({ "n": 3 })));
    assert_eq!(first.tool_calls[1].call_id, "c2");
    assert_eq!(first.tool_calls[1].arguments, Some(json!({"text":"blocked"})));
    assert_eq!(first.tool_calls[1].result_preview, None);

    let second = &activity.rounds[1];
    assert_eq!(second.answer, "The answer");
    assert!(!second.complete);
    assert!(activity.finished_rounds().iter().all(|round| round.complete));
    assert_eq!(activity.context_tokens(), Some(ContextTokenCount { tokens: 100, exact: true }));
  }

  #[test]
  fn interrupted_tool_calls_keep_their_status() {
    let activity = apply_all(vec![
      ChatStreamEventKind::ModelRoundStarted { round: 1, info: Box::default() },
      ChatStreamEventKind::tool_approval_required(
        1,
        "c1",
        "fetch_page",
        None,
        Some("https://x".to_owned()),
        json!({}),
        None,
      ),
      ChatStreamEventKind::tool_approval_required(
        1,
        "c3",
        "infumap_update",
        None,
        None,
        json!({}),
        Some(json!({ "summary": "Trashed 1 item." })),
      ),
      ChatStreamEventKind::ModelRoundStarted { round: 2, info: Box::default() },
      ChatStreamEventKind::tool_call_started(2, "c2", "search", json!({ "text": "q" })),
    ]);
    // A client that attaches while the call waits is shown the preview; the transcript never keeps it.
    let waiting = serde_json::to_value(activity.snapshot()).unwrap();
    assert_eq!(waiting["rounds"][0]["toolCalls"][1]["preview"]["summary"], "Trashed 1 item.", "{waiting}");
    assert_eq!(activity.finished_rounds()[0].tool_calls[1].preview, None);
    let rounds = activity.finished_rounds();
    assert_eq!(rounds[0].tool_calls[0].status, ActivityToolCallStatus::AwaitingApproval);
    assert_eq!(rounds[0].tool_calls[0].url.as_deref(), Some("https://x"));
    assert_eq!(rounds[1].tool_calls[0].status, ActivityToolCallStatus::Running);
    assert_eq!(rounds[1].tool_calls[0].arguments, Some(json!({ "text": "q" })));
  }
}

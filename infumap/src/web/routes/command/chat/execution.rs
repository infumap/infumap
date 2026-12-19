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

//! Chat-specific approvals, activity and transcript records for the inference loop.

use super::*;

pub(super) struct ChatTools<'a> {
  pub db: &'a Arc<tokio::sync::Mutex<Db>>,
  pub session: &'a Session,
  pub query_item_id: Option<&'a Uid>,
  pub guarded: bool,
  pub config: &'a Config,
  pub resources: &'a ChatResources,
  pub progress: &'a ChatProgressReporter,
  pub search_reminder_sent: bool,
}

impl<'a> inference::ToolHost for ChatTools<'a> {
  type Approval = Option<(&'a InfumapData, String)>;

  fn local_read_only(&self, name: &str) -> bool {
    matches!(name, "infumap_search" | "infumap_get_fragment" | help::TOOL_NAME)
  }

  fn local_disclosure(&self, name: &str, arguments: &Value) -> Option<Value> {
    if name == add::TOOL_NAME { add::download_requests(arguments) } else { None }
  }

  async fn reviewing(&self) -> InfuResult<Vec<String>> {
    self.progress.status("Reviewing external requests").await;
    authorized_topics(self.db, &self.session.user_id, self.query_item_id, None).await
  }

  async fn reviewed(&self, review: inference::PrivacyReview) {
    self.progress.review_update("External requests reviewed", ReviewUpdate::Reviewed { review }).await;
  }

  async fn authorize(
    &self,
    round: usize,
    tool_call: &OpenAiToolCall,
    arguments: &Value,
    approval_reason: Option<&str>,
    suggested_topic: Option<&str>,
  ) -> Result<Self::Approval, String> {
    let (db, session, config, progress) = (self.db, self.session, self.config, self.progress);
    let ChatResources { infumap_data, name_map, .. } = self.resources;
    let infumap_data = infumap_data.as_ref();
    let mut rename_approval = None;
    if let Some(reason) = approval_reason {
      let (query, url) = web_tool_approval_prompt(&tool_call.function.name, arguments);
      let source = name_map.get(&tool_call.function.name).map_or("Infumap", |target| target.server_id.as_str());
      // A write call is planned without writing, so the user approves what it would do rather than its arguments.
      let writes = infumap_data.filter(|data| data.write && !name_map.contains_key(&tool_call.function.name));
      let preview = match (tool_call.function.name.as_str(), writes) {
        (add::TOOL_NAME, Some(data)) => {
          Some(add::preview(&*db.lock().await, &session.user_id, data.scope(), &data.granted(), arguments))
        }
        (update::TOOL_NAME, Some(data)) => {
          let mut preview =
            update::preview(&*db.lock().await, &session.user_id, data.scope(), &data.granted(), arguments);
          // Keep the UI's scope token on the server. An invalid preview must never authorize a later valid rename.
          if arguments["changes"][0]["renameField"] != Value::Null {
            let token = preview.as_object_mut().and_then(|map| map.remove("renameToken")).unwrap_or_default();
            let token = token.as_str().unwrap_or_default().to_owned();
            rename_approval = Some((data, token));
          }
          Some(preview)
        }
        (name @ (work::APPLY_TOOL_NAME | work::TOOL_NAME), Some(data)) => {
          let default_model = if arguments["action"] == "run" || arguments["run"] == true {
            let profiles = db.lock().await.user.get(&session.user_id).and_then(|user| user.query_profiles.clone());
            default_model_selection(config, profiles.as_ref(), data.privacy_mode).await
          } else {
            None
          };
          Some(work::preview(
            &*db.lock().await,
            &session.user_id,
            data.scope(),
            WriteContext { default_model, granted: &data.granted(), chat: Some((data, &tool_call.id)) },
            name,
            arguments,
          ))
        }
        _ => None,
      };
      let mut preview = preview.unwrap_or_else(|| serde_json::json!({}));
      preview["privacyReason"] = Value::String(reason.to_owned());
      let mut suggestion = self.query_item_id.zip(suggested_topic).filter(|_| self.guarded);
      if let Some((_, topic)) = suggestion {
        preview["suggestedTopic"] = Value::String(topic.to_owned());
      }
      let decision = loop {
        let pending = register_tool_approval(&progress.request_id, &tool_call.id, &session.user_id);
        progress
          .tool_approval_required(
            round,
            &tool_call.id,
            &tool_call.function.name,
            source,
            query.clone(),
            url.clone(),
            arguments.clone(),
            Some(preview.clone()),
          )
          .await;
        let decision = wait_for_tool_approval(&progress.request_id, &tool_call.id, &session.user_id, pending).await;
        let ToolApprovalDecision::AllowTopic(ref topic) = decision else { break decision };
        // Only the accepted decision for this live call can save its exact suggestion.
        let Some((id, offered)) = suggestion.take().filter(|(_, offered)| *offered == topic) else {
          break ToolApprovalDecision::Denied;
        };
        if privacy::grant_topic(db, session, id, offered.to_owned()).await.is_ok() {
          break decision;
        }
        preview["suggestedTopic"] = Value::Null;
        preview["privacyReason"] =
          Value::String(format!("{reason} Couldn't save the topic. Choose whether to allow this request once."));
      };
      if self.guarded {
        use inference::ReviewApproval;
        let (text, outcome) = match decision {
          ToolApprovalDecision::Approved => ("Request approved", ReviewApproval::Approved),
          ToolApprovalDecision::AllowTopic(_) => ("Request approved and topic saved", ReviewApproval::Approved),
          ToolApprovalDecision::Denied => ("Request declined", ReviewApproval::Declined),
          ToolApprovalDecision::TimedOut => ("Approval timed out", ReviewApproval::TimedOut),
        };
        self
          .progress
          .review_update(text, ReviewUpdate::Approval { round, call_id: tool_call.id.clone(), outcome })
          .await;
      }
      match decision {
        ToolApprovalDecision::Approved | ToolApprovalDecision::AllowTopic(_) => {}
        ToolApprovalDecision::TimedOut => return Err(tool_error_json("Tool approval timed out.")),
        ToolApprovalDecision::Denied => return Err(tool_error_json("User declined.")),
      }
    }
    Ok(rename_approval)
  }

  async fn local(&self, call: &OpenAiToolCall, arguments: &Value, approval: Self::Approval) -> InfuResult<String> {
    if let Some((data, token)) = approval {
      return Ok(
        update::run_with_approval(
          self.db,
          &self.session.user_id,
          data.scope(),
          &data.granted(),
          arguments,
          Some(&token),
        )
        .await
        .0,
      );
    }
    execute_chat_tool_call(
      self.db,
      self.session,
      self.config,
      call,
      self.resources.infumap_data.as_ref(),
      &self.resources.name_map,
    )
    .await
  }

  async fn started(&self, round: usize, call: &OpenAiToolCall, arguments: &Value) {
    self.progress.tool_call_started(round, &call.id, &call.function.name, arguments.clone()).await;
  }

  async fn finished(&self, round: usize, call: &OpenAiToolCall, arguments: &Value, result: &str, duration_ms: u64) {
    let (summary, preview) = chat_tool_finished_activity(&call.function.name, arguments, result);
    self.progress.tool_call_finished(round, &call.id, &call.function.name, &summary, duration_ms, preview).await;
  }

  fn after_round(&mut self, counts: &inference::CallCounts) -> Option<OpenAiChatMessage> {
    if self.search_reminder_sent || counts.total("web_search") < 4 {
      return None;
    }
    self.search_reminder_sent = true;
    Some(OpenAiChatMessage::text("system", CHAT_WEB_SEARCH_REMINDER.to_owned()))
  }
}

fn web_tool_approval_prompt(name: &str, arguments: &Value) -> (Option<String>, Option<String>) {
  match name {
    "web_search" => {
      (json_object_string_raw(arguments, "query").or_else(|| json_object_string_raw(arguments, "text")), None)
    }
    "web_fetch" => (None, json_object_string_raw(arguments, "url")),
    _ => (None, None),
  }
}

pub(super) struct ChatLog<'a> {
  pub turn: &'a mut LiveChatTurn,
  pub data: Option<&'a InfumapData>,
}

impl inference::RunLog for ChatLog<'_> {
  async fn request(&mut self, endpoint: &ChatEndpoint, payload: &OpenAiChatCompletionRequest) -> InfuResult<usize> {
    self.turn.record_request(endpoint, payload, payload.messages.len()).await
  }

  async fn response(&mut self, number: usize, result: &InfuResult<OpenAiChatMessage>) -> InfuResult<()> {
    self.turn.record_response(number, result).await
  }

  async fn message(&mut self, message: &OpenAiChatMessage) -> InfuResult<()> {
    let id = message.tool_call_id.as_deref();
    let made = self.data.map_or_else(Vec::new, |data| data.take_made(id));
    if let Some(work) = self.data.and_then(|data| data.take_made_work(id)) {
      let record = self.turn.message_record(message, made);
      self.turn.transcript.append_work_message(record, work).await
    } else {
      self.turn.record_message(message, made).await
    }
  }
}

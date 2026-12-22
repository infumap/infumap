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
  type Approval = Option<String>;

  async fn steering(&self) {
    self.progress.steering().await;
  }

  fn local_read_only(&self, name: &str) -> bool {
    read::NAMES.contains(&name) || name == help::TOOL_NAME
  }

  fn local_disclosure(&self, name: &str, arguments: &Value) -> Option<Value> {
    self.resources.infumap_data.as_ref()?.downloader.as_ref()?;
    write::download_requests(name, arguments)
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
    let steering = || {
      progress
        .activity
        .as_ref()
        .is_some_and(|state| state.lock().unwrap_or_else(|e| e.into_inner()).pending_steer().is_some())
    };
    let skipped = || tool_error_json("Skipped because the user changed the request.");
    if steering() {
      return Err(skipped());
    }
    let ChatResources { infumap_data, name_map, .. } = self.resources;
    let infumap_data = infumap_data.as_ref();
    let mut rename_approval = None;
    if let Some(reason) = approval_reason {
      let (query, url) = web_tool_approval_prompt(&tool_call.function.name, arguments);
      let source = name_map.get(&tool_call.function.name).map_or("Infumap", |target| target.server_id.as_str());
      // A write call is planned without writing, so the user approves what it would do rather than its arguments.
      let writes = infumap_data.filter(|data| data.write && !name_map.contains_key(&tool_call.function.name));
      let preview = if let Some(data) = writes {
        let granted = data.granted();
        let mut writes = data.writes(&session.user_id, &granted, &tool_call.id);
        if write::needs_default_model(&tool_call.function.name, arguments) {
          let profiles = db.lock().await.user.get(&session.user_id).and_then(|user| user.query_profiles.clone());
          writes.context.default_model = default_model_selection(config, profiles.as_ref(), data.privacy_mode).await;
        }
        writes.preview(&*db.lock().await, &tool_call.function.name, arguments).map(|preview| {
          rename_approval = preview.rename_token;
          preview.display
        })
      } else {
        None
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
        let decision = tokio::select! {
          decision = wait_for_tool_approval(&progress.request_id, &tool_call.id, &session.user_id, pending) => decision,
          _ = progress.steering() => {
            resolve_pending_tool_approval(&progress.request_id, &tool_call.id, &session.user_id, ToolApprovalDecision::Denied);
            ToolApprovalDecision::Denied
          }
        };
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
        ToolApprovalDecision::Denied if steering() => return Err(skipped()),
        ToolApprovalDecision::Denied => return Err(tool_error_json("User declined.")),
      }
    }
    if steering() { Err(skipped()) } else { Ok(rename_approval) }
  }

  async fn local(&self, call: &OpenAiToolCall, arguments: &Value, approval: Self::Approval) -> InfuResult<String> {
    // A plugin name can coincide with a disabled local tool. Only the inference loop
    // handles plugin calls and checks approval before dispatch.
    if self.resources.name_map.contains_key(&call.function.name) {
      return Err("A plugin tool cannot be executed as a built-in tool.".into());
    }

    execute_chat_tool_call(
      self.db,
      self.session,
      self.config,
      call,
      self.resources.infumap_data.as_ref(),
      arguments,
      approval.as_deref(),
    )
    .await
  }

  async fn started(&self, round: usize, call: &OpenAiToolCall, arguments: &Value) {
    self.progress.tool_call_started(round, &call.id, &call.function.name, arguments.clone()).await;
  }

  async fn finished(
    &self,
    round: usize,
    call: &OpenAiToolCall,
    arguments: &Value,
    result: &str,
    duration_ms: Option<u64>,
  ) {
    let (summary, preview) = tool_finished_activity(&call.function.name, arguments, result);
    self.progress.send(ChatStreamEventKind::tool_call_finished(round, call, summary, duration_ms, preview)).await;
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
  async fn apply_steer(&mut self, messages: &mut Vec<OpenAiChatMessage>) -> InfuResult<Option<String>> {
    let turn = &mut self.turn;
    let (text, partial) = {
      let state = turn.activity.lock().unwrap_or_else(|e| e.into_inner());
      let Some(text) = state.pending_steer() else { return Ok(None) };
      let partial = match turn.last_request {
        Some((number, false)) => Some(state.partial_reply(&turn.request_id, number)),
        _ => None,
      };
      (text.to_owned(), partial)
    };
    if let Some(partial) = partial {
      let number = partial.number;
      messages.push(partial.interrupted_reply());
      turn.transcript.append_response(partial).await?;
      turn.last_request = Some((number, true));
    }
    let message = OpenAiChatMessage::text("user", text.clone());
    turn.record_message(&message, vec![]).await?;
    if turn.last_request.is_none() {
      let first = turn.transcript.transcript().and_then(|t| t.turns.last()).ok_or("Missing chat turn.")?;
      *messages.last_mut().ok_or("Missing chat prompt.")? = first.user_message().into_wire("user");
    } else {
      messages.push(message);
    }
    turn.activity.lock().unwrap_or_else(|e| e.into_inner()).steered(&turn.request_id);
    Ok(Some(text))
  }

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

impl InfumapData {
  fn writes<'a>(&'a self, user_id: &'a Uid, granted: &'a HashSet<Uid>, call_id: &'a str) -> write::Writes<'a> {
    write::Writes {
      user_id,
      scope: self.scope(),
      context: write::WriteContext {
        store: self.object_store.as_ref(),
        granted,
        model: self.work_model.as_ref(),
        default_model: None,
        history: Some((self, call_id)),
      },
      downloader: self.downloader.as_ref(),
    }
  }
}

/// The Infumap tools return plain text, not JSON: Markdown escaped inside JSON strings is harder for small models to
/// read, and they copy the escapes into answers. Errors are JSON, as for every other tool.
pub(super) async fn execute_chat_tool_call(
  db: &Arc<tokio::sync::Mutex<Db>>,
  session: &Session,
  config: &Config,
  tool_call: &OpenAiToolCall,
  infumap_data: Option<&InfumapData>,
  arguments: &Value,
  approved_rename: Option<&str>,
) -> InfuResult<String> {
  match tool_call.function.name.as_str() {
    name if read::NAMES.contains(&name) => {
      let Some(data) = infumap_data else {
        return Ok(tool_error_json("Infumap data is not enabled for this chat."));
      };
      let access = Access { user_id: &session.user_id, scope: data.scope(), granted: Some(&data.granted()) };
      Ok(read::execute(db, &access, name, arguments).await?.text)
    }
    help::TOOL_NAME => {
      let Some(data) = infumap_data.filter(|data| data.write) else {
        return Ok(tool_error_json("Infumap writing help is unavailable in this chat."));
      };
      Ok(help::run(arguments, data.downloader.is_some(), config))
    }
    name if crate::ai::write_contract::TOOLS.contains(&name) => {
      let Some(infumap_data) = infumap_data.filter(|data| data.write) else {
        return Ok(tool_error_json("Infumap writes are not enabled for this chat."));
      };
      let granted = infumap_data.granted();
      let enqueue = async |ids: Vec<Uid>| -> Result<usize, String> {
        let runner = super::super::work_items::runner().map_err(|e| e.message().to_owned())?;
        let origin = infumap_data.work_origin.as_ref();
        let topics = if infumap_data.privacy_mode == PrivacyMode::Guarded {
          queued_topics(db, &session.user_id, origin.map(|turn| &turn.query_item_id))
            .await
            .map_err(|_| "Could not read chat permissions.")?
        } else {
          None
        };
        let grant =
          workspace_tools::Grant { user_id: &session.user_id, scope: infumap_data.scope(), granted: &granted };
        runner.enqueue_from_chat(&ids, grant, infumap_data.privacy_mode, topics, origin.cloned()).await
      };
      let writes = infumap_data.writes(&session.user_id, &granted, &tool_call.id);
      let (result, pages) = writes.execute(db, name, arguments, approved_rename, enqueue).await;
      infumap_data.made_pages(&tool_call.id, pages);
      Ok(result)
    }
    name => Ok(tool_error_json(&format!("Unknown tool '{name}'."))),
  }
}

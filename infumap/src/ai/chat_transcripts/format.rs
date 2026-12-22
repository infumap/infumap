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

//! Live chat transcripts: one JSONL file per conversation, at
//! `user_{id}/chats/{query_item_id}.chat`. The file is the authoritative transcript of the chat: a request carries
//! only the new message and the revision it expects, and the model history is built from the file. If the client
//! sent the history, a reload, a second tab or a cancelled turn would leave two copies that disagree.
//!
//! Local files hold the latest edits. If a published file is lost, recover its exact snapshot before
//! reading or appending. A local-only transcript is still primary data.
//!
//! JSONL rather than Markdown: a transcript holds tool calls, reasoning and activity, and Markdown can't be parsed
//! back reliably, since separators such as `**You**` can appear in user text.
//!
//! Each append is one complete newline-terminated record, followed by a sync. A reader ignores an
//! incomplete last line. The next writer truncates it under the chat lock before appending.

use super::{ChatHistoryMessage, TurnSettings, complete_len};
use crate::ai::inference::{OpenAiToolSpec, ResponseInfo, backend::ChatAdapter, mcp::MappedMcpToolTarget};
use crate::ai::model_activity::{ActivityRound, ActivityToolCall, ActivityToolCallStatus};
use crate::query_configuration::ScopeRef;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Version 7 stores only the applied profile ID and name. Earlier files keep
/// their headers and may contain compact turns appended after the upgrade.
/// Version 6 introduced privacy mode. Version 5 still needs approval conversion.
pub(super) const TRANSCRIPT_FORMAT_VERSION: u32 = 7;
/// Skill snapshots use the existing transcript attachment storage so a chat can reopen the exact instructions.
/// This media type is reserved to the server and gives snapshots their own role in the model's user message.
pub(crate) const SKILL_SNAPSHOT_MIME_TYPE: &str = "text/vnd.infumap.skill+markdown";
/// The title of an inline snapshot is the slash token in the user's message. Earlier skills have their page title
/// here and need an attachment row so the user can see what was selected.
pub(crate) const INLINE_SKILL_SNAPSHOT_MIME_TYPE: &str = "text/vnd.infumap.inline-skill+markdown";

/// A transcript is the record of what the model was given and what it returned. Each request a turn makes can be
/// rebuilt from that turn's system prompt and tools, the history up to the request and the request's other
/// fields. Messages are stored in the server's form. The recorded adapter
/// determines which message roles and reasoning fields the provider received.
#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum TranscriptRecord {
  Header(TranscriptHeader),
  User(UserRecord),
  Request(RequestRecord),
  Response(ResponseRecord),
  Message {
    #[serde(flatten)]
    record: MessageRecord,
    #[serde(rename = "madeWork", default, skip_serializing_if = "Vec::is_empty")]
    made_work: Vec<Uid>,
  },
  End(EndRecord),
}

/// The first line of the file, and only there.
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct TranscriptHeader {
  pub(crate) version: u32,
  /// Deleting turns advances the revision even as the turn count shrinks. Otherwise an old tab can
  /// silently send into a different conversation once it grows back to the same length.
  #[serde(rename = "revisionBase", default, skip_serializing_if = "Option::is_none")]
  pub(crate) revision_base: Option<usize>,
  /// The query item the transcript was created for.
  #[serde(rename = "queryItemId")]
  pub(crate) query_item_id: Uid,
  /// When the chat started, in Unix milliseconds. The system prompt gives this date on every turn.
  #[serde(rename = "createdAt")]
  pub(crate) created_at: i64,
  /// The server that wrote the header.
  #[serde(rename = "serverVersion", default)]
  pub(crate) server_version: String,
  /// The initial prompt and tools. Older chats may have no saved setup.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) setup: Option<ChatSetup>,
}

/// Keep the exact prompt, schemas and dispatch targets until the user changes tools. Rebuilding them
/// from live sources on every turn could invalidate the provider's cached prefix even with the same selection.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatSetup {
  pub(crate) system_prompt: String,
  pub(crate) tools: Vec<OpenAiToolSpec>,
  /// How each tool from a tool server is called, by its name in `tools`. A call to a server that has since gone away
  /// returns an error to the model rather than changing the tools offered.
  pub(crate) tool_targets: BTreeMap<String, MappedMcpToolTarget>,
  pub(crate) scope: ScopeRef,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub(crate) scope_item_ids: Vec<Uid>,
  pub(crate) capabilities: Vec<String>,
}

impl ChatSetup {
  pub(crate) fn matches_scope(&self, settings: &TurnSettings) -> bool {
    settings.configuration.scope == self.scope && settings.scope_item_ids == self.scope_item_ids
  }

  pub(crate) fn matches_tools(&self, settings: &TurnSettings) -> bool {
    settings.configuration.capabilities == self.capabilities
  }
}

/// Written, and synced, before inference starts. The message is stored as the model got it, wrappers and all, so it
/// is never rebuilt: a later change to how messages are put together can't change what an old chat sends. Each
/// attachment's text is a span of it, so the text is stored once.
#[derive(Clone, Deserialize, Serialize)]
#[serde(into = "StoredUserRecord", try_from = "StoredUserRecord")]
pub(crate) struct UserRecord {
  pub(crate) request_id: String,
  /// Unix time in milliseconds.
  pub(crate) started_at: i64,
  pub(crate) text: String,
  /// Text attached to the message, sent to the model before it.
  pub(crate) attachments: Vec<ChatAttachment>,
  /// A new prompt and tool set take effect atomically with the message that changed them.
  pub(crate) setup: Option<Box<ChatSetup>>,
  pub(crate) settings: TurnSettings,
  /// The page the user sent this message from, named in the message as context for it. It also lets the chat read and
  /// change that page for the rest of the chat (see `grant::Grant`). None for a message sent from the Chats page, in
  /// a chat that could do nothing with it, or in a turn recorded before this was sent.
  pub(crate) sent_from: Option<SentFrom>,
  content: String,
  // The following turn records the choice because the failed turn may predate recovery. A missing flag on
  // an existing follow-up means it skipped the error, and its original prompt must still be reproducible.
  pub(super) includes_previous_error: bool,
}

/// The page a message was sent from, as it was when the message was sent.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SentFrom {
  pub(crate) item_id: Uid,
  /// Its title as a one-line label.
  pub(crate) title: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredUserRecord {
  request_id: String,
  started_at: i64,
  text: String,
  content: String,
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  includes_previous_error: bool,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  attachments: Vec<StoredAttachment>,
  settings: TurnSettings,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  setup: Option<Box<ChatSetup>>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  sent_from: Option<SentFrom>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredAttachment {
  id: Uid,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  item_id: Option<Uid>,
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  attached_by_user: bool,
  title: String,
  mime_type: String,
  /// Where its text is in the message, in bytes.
  start: usize,
  end: usize,
}

impl UserRecord {
  /// The user message the model gets: the selected skills as instructions, then the attachments, the page it was sent
  /// from and the message. Attachments are
  /// inline rather than a reference to read with a tool, because weak models skip reads, and for a summary a part
  /// left unread is the worst failure; they also work in a chat without tools. Nothing is cut to fit the context: a
  /// summary of part of a text, presented as a summary of all of it, is worse than the backend's error.
  pub(crate) fn new(
    request_id: String,
    started_at: i64,
    text: String,
    attachments: Vec<ChatAttachment>,
    settings: TurnSettings,
    sent_from: Option<SentFrom>,
  ) -> Self {
    let (content, _) = render_user_content(&text, &attachments, sent_from.as_ref());
    Self {
      request_id,
      started_at,
      text,
      attachments,
      settings,
      setup: None,
      sent_from,
      content,
      includes_previous_error: false,
    }
  }

  /// The message exactly as the model got it.
  pub(crate) fn model_content(&self) -> String {
    self.content.clone()
  }
}

/// The message and, for each attachment, where its text is in it. The page it was sent from goes after the
/// attachments, just before the text it is context for, so the spans don't depend on it.
fn render_user_content(
  text: &str,
  attachments: &[ChatAttachment],
  sent_from: Option<&SentFrom>,
) -> (String, Vec<(usize, usize)>) {
  let mut content = String::new();
  let mut spans = vec![(0, 0); attachments.len()];
  let mut wrap = |content: &mut String, index: usize, tag: &str| {
    let attachment = &attachments[index];
    content.push_str(&format!("<{tag} name=\"{}\">\n", attachment.title.replace('"', "'")));
    let start = content.len();
    content.push_str(&attachment.text);
    spans[index] = (start, content.len());
    if !attachment.text.ends_with('\n') {
      content.push('\n');
    }
    content.push_str(&format!("</{tag}>"));
  };
  let skills = (0..attachments.len()).filter(|&index| attachments[index].is_skill()).collect::<Vec<_>>();
  if !skills.is_empty() {
    content.push_str("The user selected these skill instructions for this message:\n\n");
    for (n, &index) in skills.iter().enumerate() {
      if n > 0 {
        content.push_str("\n\n");
      }
      wrap(&mut content, index, "skill");
    }
  }
  for index in (0..attachments.len()).filter(|&index| !attachments[index].is_skill()) {
    if !content.is_empty() {
      content.push_str("\n\n");
    }
    wrap(&mut content, index, "attachment");
  }
  if let Some(sent_from) = sent_from {
    if !content.is_empty() {
      content.push_str("\n\n");
    }
    content.push_str(&format!(
      "The user sent this message from the page [{}](infumap://{}).",
      sent_from.title.replace('[', "\\[").replace(']', "\\]"),
      sent_from.item_id
    ));
  }
  if !text.is_empty() {
    if !content.is_empty() {
      content.push_str("\n\n");
    }
    content.push_str(text);
  }
  (content, spans)
}

impl From<UserRecord> for StoredUserRecord {
  fn from(user: UserRecord) -> Self {
    let (_, spans) = render_user_content(&user.text, &user.attachments, user.sent_from.as_ref());
    let attachments = user
      .attachments
      .into_iter()
      .zip(spans)
      .map(|(attachment, (start, end))| StoredAttachment {
        id: attachment.id,
        item_id: attachment.item_id,
        attached_by_user: attachment.attached_by_user,
        title: attachment.title,
        mime_type: attachment.mime_type,
        start,
        end,
      })
      .collect();
    Self {
      request_id: user.request_id,
      started_at: user.started_at,
      text: user.text,
      content: user.content,
      includes_previous_error: user.includes_previous_error,
      attachments,
      settings: user.settings,
      setup: user.setup,
      sent_from: user.sent_from,
    }
  }
}

impl TryFrom<StoredUserRecord> for UserRecord {
  type Error = String;

  fn try_from(stored: StoredUserRecord) -> Result<Self, String> {
    let attachments = stored
      .attachments
      .into_iter()
      .map(|attachment| {
        let text = stored
          .content
          .get(attachment.start..attachment.end)
          .ok_or_else(|| format!("Attachment '{}' is outside its message.", attachment.id))?
          .to_owned();
        Ok(ChatAttachment {
          id: attachment.id,
          item_id: attachment.item_id,
          attached_by_user: attachment.attached_by_user,
          title: attachment.title,
          mime_type: attachment.mime_type,
          size_bytes: text.len(),
          text,
        })
      })
      .collect::<Result<Vec<_>, String>>()?;
    Ok(Self {
      request_id: stored.request_id,
      started_at: stored.started_at,
      text: stored.text,
      attachments,
      settings: stored.settings,
      setup: stored.setup,
      sent_from: stored.sent_from,
      content: stored.content,
      includes_previous_error: stored.includes_previous_error,
    })
  }
}

#[derive(Clone)]
pub(crate) struct ChatAttachment {
  /// A uid made by the client, or by the server for an item in scope, unique within the transcript.
  pub(crate) id: Uid,
  /// The item whose content this is: one in the chat's scope, read when the turn started, or one the user attached
  /// (`attached_by_user`), read when they attached it. None for text the user attached.
  pub(crate) item_id: Option<Uid>,
  /// The user attached this, as an item or as text, rather than the server reading it from the chat's scope. Without
  /// it, an item the user attached would be taken for one read from scope, and reported back as one.
  pub(crate) attached_by_user: bool,
  pub(crate) title: String,
  pub(crate) mime_type: String,
  /// The UTF-8 length of `text`.
  pub(crate) size_bytes: usize,
  pub(crate) text: String,
}

impl ChatAttachment {
  /// An item in the chat's scope that the server read and attached.
  pub(crate) fn is_from_scope(&self) -> bool {
    self.item_id.is_some() && !self.attached_by_user
  }

  pub(crate) fn is_skill(&self) -> bool {
    self.mime_type == SKILL_SNAPSHOT_MIME_TYPE || self.is_inline_skill()
  }

  pub(crate) fn is_inline_skill(&self) -> bool {
    self.mime_type == INLINE_SKILL_SNAPSHOT_MIME_TYPE
  }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TurnOutcome {
  Completed,
  /// Includes a client disconnect.
  Cancelled,
  Error,
}

/// Written, and synced, before a model request is sent.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestRecord {
  pub(crate) request_id: String,
  /// The model request's number in its turn, from 1.
  pub(crate) number: usize,
  /// The provider it went to.
  pub(crate) provider: String,
  /// Provider IDs can be reconfigured. Older requests without an adapter still contribute to chat history.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(crate) adapter: Option<ChatAdapter>,
  /// How many messages it sent: see `TranscriptRecord`.
  pub(crate) messages: usize,
  /// Whether it sent the turn's tools.
  pub(crate) tools: bool,
  /// Every other field of the request body, as sent.
  pub(crate) params: Value,
  pub(crate) started_at: i64,
}

/// A model request's reply. `partial` is what had arrived when a turn was stopped or failed during the request.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResponseRecord {
  pub(crate) request_id: String,
  pub(crate) number: usize,
  pub(crate) ended_at: i64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) message: Option<ChatHistoryMessage>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) info: Option<ResponseInfo>,
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  pub(crate) partial: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) error: Option<String>,
}

/// A message the turn added other than the model's: a tool result, or a system message the server added.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MessageRecord {
  pub(crate) request_id: String,
  pub(crate) message: ChatHistoryMessage,
  /// For a write call's result: the pages it made, which the chat may fill for the rest of the chat (see
  /// `grant::Grant`). Recorded rather than read from the result, which is text for the model.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub(crate) made: Vec<Uid>,
}

/// Written, and synced, when a turn ends, before completion is reported.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EndRecord {
  pub(crate) request_id: String,
  pub(crate) outcome: TurnOutcome,
  /// Unix time in milliseconds.
  pub(crate) ended_at: i64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) error: Option<String>,
  /// The last context token count reported during the turn.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) context_tokens: Option<ContextTokenCount>,
  /// How each tool call went, for showing the turn's activity: summaries, durations and previews. Not model input.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub(crate) tool_calls: Vec<ActivityToolCall>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub(crate) privacy_reviews: Vec<crate::ai::inference::PrivacyReview>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct ContextTokenCount {
  pub(crate) tokens: i64,
  /// Whether the count came from the backend, rather than being estimated.
  pub(crate) exact: bool,
}

pub(crate) struct Transcript {
  pub(crate) header: TranscriptHeader,
  pub(crate) turns: Vec<TranscriptTurn>,
}

/// What a turn recorded after its user message, in order.
#[derive(Clone)]
pub(crate) enum TurnEntry {
  Request(RequestRecord),
  Response(ResponseRecord),
  /// Work creation proves provenance for removal. Unlike a created page it grants no access.
  Message(MessageRecord, Vec<Uid>),
}

pub(crate) struct TranscriptTurn {
  pub(crate) user: UserRecord,
  pub(crate) entries: Vec<TurnEntry>,
  /// None while the turn runs, or if the server stopped before the turn ended.
  pub(crate) end: Option<EndRecord>,
}

impl TranscriptTurn {
  pub(crate) fn completed(&self) -> bool {
    self.end.as_ref().is_some_and(|end| end.outcome == TurnOutcome::Completed)
  }

  pub(super) fn failed(&self) -> bool {
    self.end.as_ref().is_some_and(|end| end.outcome == TurnOutcome::Error)
  }

  /// The answer of a completed turn: its last reply.
  pub(crate) fn assistant_text(&self) -> Option<String> {
    if !self.completed() {
      return None;
    }
    self.entries.iter().rev().find_map(|entry| match entry {
      TurnEntry::Response(response) if !response.partial => {
        response.message.as_ref().filter(|message| message.role == "assistant").and_then(|m| m.content.clone())
      }
      _ => None,
    })
  }

  /// The recorded tool message, including its original formatting. Call IDs can repeat across rounds.
  pub(crate) fn tool_result(&self, round: usize, call_id: &str) -> Option<&str> {
    let mut in_round = false;
    for entry in &self.entries {
      match entry {
        TurnEntry::Request(request) => in_round = request.number == round,
        TurnEntry::Message(record, _) if in_round => {
          let message = &record.message;
          if message.role == "tool" && message.tool_call_id.as_deref() == Some(call_id) {
            return message.content.as_deref();
          }
        }
        _ => {}
      }
    }
    None
  }

  /// The turn's activity, for showing it: a round per model request, with its reasoning, answer and tool calls.
  pub(crate) fn rounds(&self) -> Vec<ActivityRound> {
    // End records list annotations in round order. Match each one only once, like the grouped transcript view.
    let mut annotations = HashMap::<_, VecDeque<_>>::new();
    for (index, call) in self.end.iter().flat_map(|end| &end.tool_calls).enumerate() {
      annotations.entry((&call.call_id, &call.name)).or_default().push_back((index, call));
    }
    let mut rounds: Vec<ActivityRound> = vec![];
    let mut started_at = None;
    for entry in &self.entries {
      match entry {
        TurnEntry::Request(request) => {
          started_at = Some(request.started_at);
          rounds.push(ActivityRound {
            number: request.number,
            info: request.params["model"].as_str().map(|model| ResponseInfo {
              provider: request.provider.clone(),
              generation: request.adapter.unwrap_or_default().generation_from_fields(&request.params),
              model: model.to_owned(),
              effort: request.params["reasoning_effort"]
                .as_str()
                .or_else(|| request.params["reasoning"]["effort"].as_str())
                .or_else(|| (request.params["reasoning"]["enabled"] == false).then_some("none"))
                .map(str::to_owned),
              ..Default::default()
            }),
            privacy_review: self
              .end
              .as_ref()
              .and_then(|end| end.privacy_reviews.iter().find(|r| r.round == request.number))
              .cloned(),
            reasoning: String::new(),
            answer: String::new(),
            tool_calls: vec![],
            complete: false,
          })
        }
        TurnEntry::Response(response) => {
          let Some(round) = rounds.iter_mut().rev().find(|round| round.number == response.number) else { continue };
          if let Some(info) = &response.info {
            round.info = Some(info.clone());
          } else if let Some(info) = &mut round.info
            && let Some(start) = started_at
          {
            info.duration_ms = u64::try_from(response.ended_at.saturating_sub(start)).ok();
          }
          let message = response.message.as_ref();
          round.reasoning = message.and_then(|message| message.reasoning_content.clone()).unwrap_or_default();
          round.answer = message.and_then(|message| message.content.clone()).unwrap_or_default();
          round.complete = !response.partial;
          round.tool_calls = message
            .and_then(|message| message.tool_calls.as_ref())
            .into_iter()
            .flatten()
            .map(|call| {
              annotations
                .get_mut(&(&call.id, &call.function.name))
                .and_then(VecDeque::pop_front)
                .map(|(_, activity)| {
                  // A refusal before execution can have a summary but no start event carrying the arguments.
                  let mut activity = activity.clone();
                  activity.arguments.get_or_insert_with(|| ActivityToolCall::model_arguments(call));
                  activity
                })
                .unwrap_or_else(|| {
                  let mut activity = ActivityToolCall::from_call(call);
                  // A model can request a tool just before the server stops. The request alone
                  // doesn't establish that the call finished.
                  if !self.completed() && self.tool_result(response.number, &call.id).is_none() {
                    activity.status = ActivityToolCallStatus::Running;
                  }
                  activity
                })
            })
            .collect();
        }
        TurnEntry::Message(..) => {}
      }
    }
    // A partial reply saves only the text streamed so far. Its calls, if any, are
    // recorded in the end event after the preceding rounds' matched annotations.
    if let Some(last) = rounds.last_mut()
      && !last.complete
      && !self.completed()
    {
      let mut remaining = annotations.into_values().flatten().collect::<Vec<_>>();
      remaining.sort_by_key(|(index, _)| *index);
      last.tool_calls.extend(remaining.into_iter().map(|(_, call)| call.clone()));
    }
    rounds
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TurnStatus {
  Running,
  Completed,
  Cancelled,
  Error,
  /// The turn never ended, and is not running: the server stopped during it.
  Interrupted,
}

impl Transcript {
  /// Looking only at retained turns also restores the previous setup when later turns are deleted.
  pub(super) fn setup_after(&self, turn_count: usize) -> Option<&ChatSetup> {
    self.turns[..turn_count].iter().rev().find_map(|turn| turn.user.setup.as_deref()).or(self.header.setup.as_ref())
  }

  pub(crate) fn current_setup(&self) -> Option<&ChatSetup> {
    self.setup_after(self.turns.len())
  }

  /// Advances on each new user record and deletion. New request IDs must match
  /// this revision; an existing ID recovers its original operation before the submitted revision is checked.
  pub(crate) fn revision(&self) -> usize {
    self.header.revision_base.unwrap_or(0) + self.turns.len()
  }

  /// Identity is scoped by the owning user and chat file. Keeping the first accepted user record authoritative
  /// lets retries recover after registry cleanup or a restart without a separate durable idempotency store.
  pub(crate) fn request_index(&self, request_id: &str) -> Option<usize> {
    self.turns.iter().position(|turn| turn.user.request_id == request_id)
  }

  /// `turn_running` is whether a turn holds the chat lock now. Only the last turn can be running;
  /// an earlier turn without an end was interrupted. Derived on read: nothing is written for it.
  pub(crate) fn turn_status(&self, index: usize, turn_running: bool) -> TurnStatus {
    let turn = &self.turns[index];
    match &turn.end {
      Some(end) => match end.outcome {
        TurnOutcome::Completed => TurnStatus::Completed,
        TurnOutcome::Cancelled => TurnStatus::Cancelled,
        TurnOutcome::Error => TurnStatus::Error,
      },
      None if turn_running && index + 1 == self.turns.len() => TurnStatus::Running,
      None => TurnStatus::Interrupted,
    }
  }

  /// What the user gave this chat, and what it made, which it may read and write whatever its scope (see
  /// `grant::Grant`): the page each message was sent from, the items the user attached, and the pages write calls
  /// made. From every turn, the running one and those that didn't complete included: a grant isn't taken back.
  /// Items attached by the server from a scope of chosen items are not given: a scope says what to read.
  pub(crate) fn granted_ids(&self) -> HashSet<Uid> {
    let mut granted = HashSet::new();
    for turn in &self.turns {
      granted.extend(turn.user.sent_from.iter().map(|sent_from| sent_from.item_id.clone()));
      let attached = turn.user.attachments.iter().filter(|attachment| attachment.attached_by_user);
      granted.extend(attached.filter_map(|attachment| attachment.item_id.clone()));
      for entry in &turn.entries {
        if let TurnEntry::Message(message, _) = entry {
          granted.extend(message.made.iter().cloned());
        }
      }
    }
    granted
  }

  pub(crate) fn made_work_ids(&self) -> HashSet<Uid> {
    self
      .turns
      .iter()
      .flat_map(|turn| &turn.entries)
      .filter_map(|entry| match entry {
        TurnEntry::Message(_, ids) => Some(ids),
        _ => None,
      })
      .flatten()
      .cloned()
      .collect()
  }

  /// Whether an attachment with this id is in any turn.
  pub(crate) fn has_attachment(&self, id: &str) -> bool {
    self.turns.iter().any(|turn| turn.user.attachments.iter().any(|attachment| attachment.id == id))
  }

  pub(super) fn check(&self, record: &TranscriptRecord) -> InfuResult<()> {
    let open_turn = |request_id: &str| match self.turns.last() {
      Some(last) if last.end.is_none() && last.user.request_id == request_id => Ok(()),
      _ => Err(format!("Record for '{}' is not for the last, running turn.", request_id).into()),
    };
    match record {
      TranscriptRecord::Header(_) => Err("A transcript header is only allowed on the first line.".into()),
      TranscriptRecord::User(_) => Ok(()),
      TranscriptRecord::Request(record) => open_turn(&record.request_id),
      TranscriptRecord::Response(record) => open_turn(&record.request_id),
      TranscriptRecord::Message { record, .. } => open_turn(&record.request_id),
      TranscriptRecord::End(record) => open_turn(&record.request_id),
    }
  }

  pub(super) fn apply(&mut self, record: TranscriptRecord) -> InfuResult<()> {
    self.check(&record)?;
    match record {
      TranscriptRecord::Header(_) => unreachable!(),
      TranscriptRecord::User(user) => self.turns.push(TranscriptTurn { user, entries: vec![], end: None }),
      TranscriptRecord::Request(request) => self.turns.last_mut().unwrap().entries.push(TurnEntry::Request(request)),
      TranscriptRecord::Response(response) => {
        self.turns.last_mut().unwrap().entries.push(TurnEntry::Response(response))
      }
      TranscriptRecord::Message { record, made_work } => {
        self.turns.last_mut().unwrap().entries.push(TurnEntry::Message(record, made_work))
      }
      TranscriptRecord::End(end) => self.turns.last_mut().unwrap().end = Some(end),
    }
    Ok(())
  }
}

#[cfg(test)]
thread_local! {
  pub(crate) static PARSE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Parses the complete records. None if there is not even a complete header line. A malformed record
/// before the last line is an error, never skipped.
pub(super) fn parse_transcript(bytes: &[u8]) -> InfuResult<Option<Transcript>> {
  let complete = &bytes[..complete_len(bytes)];
  if complete.is_empty() {
    return Ok(None);
  }
  #[cfg(test)]
  PARSE_COUNT.set(PARSE_COUNT.get() + 1);
  let mut lines = complete[..complete.len() - 1].split(|byte| *byte == b'\n').enumerate();
  let mut transcript = match lines.next().map(|(_, line)| serde_json::from_slice::<Value>(line)) {
    Some(Ok(header)) => {
      let version = header.get("version").and_then(Value::as_u64).unwrap_or(0);
      if !(5..=u64::from(TRANSCRIPT_FORMAT_VERSION)).contains(&version) {
        return Err(
          format!("This chat was saved in transcript format {version}, which this version of Infumap can't read.")
            .into(),
        );
      }
      match serde_json::from_value::<TranscriptRecord>(header) {
        Ok(TranscriptRecord::Header(header)) => Transcript { header, turns: vec![] },
        Ok(_) => return Err("A transcript must start with a header record.".into()),
        Err(e) => return Err(format!("Malformed transcript header: {}", e).into()),
      }
    }
    Some(Err(e)) => return Err(format!("Malformed transcript header: {}", e).into()),
    None => return Ok(None),
  };
  for (index, line) in lines {
    let record = if transcript.header.version == 5 {
      parse_v5_record(line)
    } else {
      serde_json::from_slice::<TranscriptRecord>(line).map_err(Into::into)
    }
    .map_err(|e| format!("Malformed transcript record on line {}: {}", index + 1, e))?;
    transcript.apply(record).map_err(|e| format!("Transcript line {}: {}", index + 1, e))?;
  }
  if transcript.header.revision_base.unwrap_or(0).checked_add(transcript.turns.len() + 1).is_none() {
    return Err("Invalid transcript revision.".into());
  }
  Ok(Some(transcript))
}

fn parse_v5_record(line: &[u8]) -> InfuResult<TranscriptRecord> {
  let mut value = serde_json::from_slice::<Value>(line)?;
  if value["type"] == "user" {
    let configuration =
      value.get_mut("settings").and_then(|s| s.get_mut("configuration")).ok_or("Missing configuration.")?;
    // Turns appended to a v5 file already carry privacyMode.
    if configuration.get("toolApproval").is_some() {
      crate::query_configuration::upgrade_privacy_mode(configuration)?;
    }
  }
  Ok(serde_json::from_value(value)?)
}

/// Unlike a live append, an immutable snapshot must contain only complete records.
pub(super) fn validate_chat_snapshot(bytes: &[u8], id: &Uid) -> InfuResult<Transcript> {
  if !bytes.ends_with(b"\n") {
    return Err("Incomplete published transcript.".into());
  }
  parse_for_query(bytes, id)?.ok_or_else(|| "Incomplete published transcript.".into())
}

pub(super) fn parse_for_query(bytes: &[u8], id: &Uid) -> InfuResult<Option<Transcript>> {
  let transcript = parse_transcript(bytes)?;
  if transcript.as_ref().is_some_and(|t| &t.header.query_item_id != id) {
    return Err("Transcript belongs to a different query.".into());
  }
  Ok(transcript)
}

pub(super) fn record_line(record: &TranscriptRecord) -> InfuResult<String> {
  let mut line = serde_json::to_string(record)?;
  line.push('\n');
  Ok(line)
}

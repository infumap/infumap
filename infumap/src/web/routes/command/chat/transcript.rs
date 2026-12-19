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

//! Live chat transcripts: one JSONL file per query item in the Queries page, at
//! `user_{id}/chats/{query_item_id}.chat`. The file is the authoritative transcript of the chat: a request carries
//! only the new message and the revision it expects, and the model history is built from the file. If the client
//! sent the history, a reload, a second tab or a cancelled turn would leave two copies that disagree.
//!
//! A live chat is kept here rather than in the object store because object content is immutable. Rewriting a blob
//! on every turn would need writes to every configured store with no atomicity across them, and would invalidate
//! everything derived from the content by item id: fragments, the content index and the search startup check.
//! Persisting a chat freezes the file into a `.chat` item. Unlike objects, these files are not backed up or
//! encrypted, although they are primary data.
//!
//! JSONL rather than Markdown: a transcript holds tool calls, reasoning and activity, and Markdown can't be parsed
//! back reliably, since separators such as `**You**` can appear in user text.
//!
//! Each append is one complete newline-terminated record, followed by a sync. A reader ignores an
//! incomplete last line; taking the chat lock truncates it before anything else is appended.
//! Readers do not take the lock.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio::sync::OwnedMutexGuard;

pub(super) use super::super::model_activity::{ActivityRound, ActivityToolCall, ActivityToolCallStatus};
use super::configuration::TurnSettings;
use super::mcp::MappedMcpToolTarget;
use super::{ChatHistoryMessage, OpenAiChatMessage, OpenAiToolSpec, ResponseInfo};
use crate::ai::artifact_io::atomic_write;
use crate::ai::inference::{OpenAiChatCompletionRequest, backend::ChatAdapter, messages_for_adapter};
use crate::query_configuration::ScopeRef;
use crate::util::fs::expand_tilde;

/// Version 7 stores only the applied profile ID and name. Earlier files keep
/// their headers and may contain compact turns appended after the upgrade.
/// Version 6 introduced privacy mode. Version 5 still needs approval conversion.
pub(super) const TRANSCRIPT_FORMAT_VERSION: u32 = 7;
const CHATS_DIR_NAME: &str = "chats";
/// Skill snapshots use the existing transcript attachment storage so a saved chat can reopen the exact instructions.
/// This media type is reserved to the server and gives snapshots their own role in the model's user message.
pub(super) const SKILL_SNAPSHOT_MIME_TYPE: &str = "text/vnd.infumap.skill+markdown";
/// The title of an inline snapshot is the slash token in the user's message. Earlier skills have their page title
/// here and need an attachment row so the user can see what was selected.
pub(super) const INLINE_SKILL_SNAPSHOT_MIME_TYPE: &str = "text/vnd.infumap.inline-skill+markdown";

/// A transcript is the record of what the model was given and what it returned. Each request a turn makes can be
/// rebuilt from the header's system prompt and tools, the history before the turn, the messages of this turn up
/// to the request and the request's other fields. Messages are stored in the server's form. The recorded adapter
/// determines which message roles and reasoning fields the provider received.
#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum TranscriptRecord {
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
pub(super) struct TranscriptHeader {
  pub(super) version: u32,
  /// Deleting turns advances the revision even as the turn count shrinks. Otherwise an old tab can
  /// silently send into a different conversation once it grows back to the same length.
  #[serde(rename = "revisionBase", default, skip_serializing_if = "Option::is_none")]
  pub(super) revision_base: Option<usize>,
  /// The query item the transcript was created for. A persisted `.chat` item keeps it, but it is not
  /// that item's id.
  #[serde(rename = "queryItemId")]
  pub(super) query_item_id: Uid,
  /// When the chat started, in Unix milliseconds. The system prompt gives this date on every turn. A chat continued
  /// from a saved `.chat` item keeps the start of the chat it continues.
  #[serde(rename = "createdAt")]
  pub(super) created_at: i64,
  /// The server that wrote the header.
  #[serde(rename = "serverVersion", default)]
  pub(super) server_version: String,
  /// What every turn sends unchanged, fixed by the first turn. None only in tests.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) setup: Option<ChatSetup>,
}

/// A chat's scope and tools are fixed by its first turn, and every turn sends the system prompt and tool
/// definitions that turn sent. They are the start of every request, so changing them part-way through a chat would
/// make the provider's prompt cache miss for the whole conversation. To change them, the user starts a new chat.
/// The model, its reasoning effort and privacy mode can still change: they are not in the prompt.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ChatSetup {
  pub(super) system_prompt: String,
  pub(super) tools: Vec<OpenAiToolSpec>,
  /// How each tool from a tool server is called, by its name in `tools`. A call to a server that has since gone away
  /// returns an error to the model rather than changing the tools offered.
  pub(super) tool_targets: BTreeMap<String, MappedMcpToolTarget>,
  pub(super) scope: ScopeRef,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub(super) scope_item_ids: Vec<Uid>,
  pub(super) capabilities: Vec<String>,
}

impl ChatSetup {
  /// Whether `settings` select this chat's scope and tools.
  pub(super) fn matches(&self, settings: &TurnSettings) -> bool {
    settings.configuration.scope == self.scope
      && settings.configuration.capabilities == self.capabilities
      && settings.scope_item_ids == self.scope_item_ids
  }
}

/// Written, and synced, before inference starts. The message is stored as the model got it, wrappers and all, so it
/// is never rebuilt: a later change to how messages are put together can't change what an old chat sends. Each
/// attachment's text is a span of it, so the text is stored once.
#[derive(Clone, Deserialize, Serialize)]
#[serde(into = "StoredUserRecord", try_from = "StoredUserRecord")]
pub(super) struct UserRecord {
  pub(super) request_id: String,
  /// Unix time in milliseconds.
  pub(super) started_at: i64,
  pub(super) text: String,
  /// Text attached to the message, sent to the model before it. Kept in the transcript rather than as text items,
  /// which a live chat must not create, so that a persisted `.chat` item stays one self-contained blob.
  pub(super) attachments: Vec<ChatAttachment>,
  /// The model, effort and privacy mode this turn used. Scope and tools are the chat's (`ChatSetup`).
  pub(super) settings: TurnSettings,
  /// The page the user sent this message from, named in the message as context for it. It also lets the chat read and
  /// change that page for the rest of the chat (see `grant::Grant`). None for a message sent from the Queries page, in
  /// a chat that could do nothing with it, or in a turn recorded before this was sent.
  pub(super) sent_from: Option<SentFrom>,
  content: String,
  // The following turn records the choice because the failed turn may predate recovery. A missing flag on
  // an existing follow-up means it skipped the error, and its original prompt must still be reproducible.
  includes_previous_error: bool,
}

/// The page a message was sent from, as it was when the message was sent.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SentFrom {
  pub(super) item_id: Uid,
  /// Its title as a one-line label.
  pub(super) title: String,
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
  pub(super) fn new(
    request_id: String,
    started_at: i64,
    text: String,
    attachments: Vec<ChatAttachment>,
    settings: TurnSettings,
    sent_from: Option<SentFrom>,
  ) -> Self {
    let (content, _) = render_user_content(&text, &attachments, sent_from.as_ref());
    Self { request_id, started_at, text, attachments, settings, sent_from, content, includes_previous_error: false }
  }

  /// The message exactly as the model got it.
  pub(super) fn model_content(&self) -> String {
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
      sent_from: stored.sent_from,
      content: stored.content,
      includes_previous_error: stored.includes_previous_error,
    })
  }
}

#[derive(Clone)]
pub(super) struct ChatAttachment {
  /// A uid made by the client, or by the server for an item in scope, unique within the transcript.
  pub(super) id: Uid,
  /// The item whose content this is: one in the chat's scope, read when the turn started, or one the user attached
  /// (`attached_by_user`), read when they attached it. None for text the user attached.
  pub(super) item_id: Option<Uid>,
  /// The user attached this, as an item or as text, rather than the server reading it from the chat's scope. Without
  /// it, an item the user attached would be taken for one read from scope, and reported back as one.
  pub(super) attached_by_user: bool,
  pub(super) title: String,
  pub(super) mime_type: String,
  /// The UTF-8 length of `text`.
  pub(super) size_bytes: usize,
  pub(super) text: String,
}

impl ChatAttachment {
  /// An item in the chat's scope that the server read and attached.
  pub(super) fn is_from_scope(&self) -> bool {
    self.item_id.is_some() && !self.attached_by_user
  }

  pub(super) fn is_skill(&self) -> bool {
    self.mime_type == SKILL_SNAPSHOT_MIME_TYPE || self.is_inline_skill()
  }

  pub(super) fn is_inline_skill(&self) -> bool {
    self.mime_type == INLINE_SKILL_SNAPSHOT_MIME_TYPE
  }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TurnOutcome {
  Completed,
  /// Includes a client disconnect.
  Cancelled,
  Error,
}

/// Written, and synced, before a model request is sent.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RequestRecord {
  pub(super) request_id: String,
  /// The model request's number in its turn, from 1.
  pub(super) number: usize,
  /// The provider it went to.
  pub(super) provider: String,
  /// Provider IDs can be reconfigured. Older requests without an adapter still contribute to chat history.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub(super) adapter: Option<ChatAdapter>,
  /// How many messages it sent: see `TranscriptRecord`.
  pub(super) messages: usize,
  /// Whether it sent the chat's tools.
  pub(super) tools: bool,
  /// Every other field of the request body, as sent.
  pub(super) params: Value,
  pub(super) started_at: i64,
}

/// A model request's reply. `partial` is what had arrived when a turn was stopped or failed during the request.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResponseRecord {
  pub(super) request_id: String,
  pub(super) number: usize,
  pub(super) ended_at: i64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) message: Option<ChatHistoryMessage>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) info: Option<ResponseInfo>,
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  pub(super) partial: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) error: Option<String>,
}

/// A message the turn added other than the model's: a tool result, or a system message the server added.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MessageRecord {
  pub(super) request_id: String,
  pub(super) message: ChatHistoryMessage,
  /// For a write call's result: the pages it made, which the chat may fill for the rest of the chat (see
  /// `grant::Grant`). Recorded rather than read from the result, which is text for the model.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub(super) made: Vec<Uid>,
}

/// Written, and synced, when a turn ends, before completion is reported.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EndRecord {
  pub(super) request_id: String,
  pub(super) outcome: TurnOutcome,
  /// Unix time in milliseconds.
  pub(super) ended_at: i64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) error: Option<String>,
  /// The last context token count reported during the turn.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(super) context_tokens: Option<ContextTokenCount>,
  /// How each tool call went, for showing the turn's activity: summaries, durations and previews. Not model input.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub(super) tool_calls: Vec<ActivityToolCall>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub(super) privacy_reviews: Vec<crate::ai::inference::PrivacyReview>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ContextTokenCount {
  pub(super) tokens: i64,
  /// Whether the count came from the backend, rather than being estimated.
  pub(super) exact: bool,
}

pub(super) struct Transcript {
  pub(super) header: TranscriptHeader,
  pub(super) turns: Vec<TranscriptTurn>,
}

/// What a turn recorded after its user message, in order.
#[derive(Clone)]
pub(super) enum TurnEntry {
  Request(RequestRecord),
  Response(ResponseRecord),
  /// Work creation proves provenance for removal. Unlike a created page it grants no access.
  Message(MessageRecord, Vec<Uid>),
}

pub(super) struct TranscriptTurn {
  pub(super) user: UserRecord,
  pub(super) entries: Vec<TurnEntry>,
  /// None while the turn runs, or if the server stopped before the turn ended.
  pub(super) end: Option<EndRecord>,
}

impl TranscriptTurn {
  pub(super) fn completed(&self) -> bool {
    self.end.as_ref().is_some_and(|end| end.outcome == TurnOutcome::Completed)
  }

  fn failed(&self) -> bool {
    self.end.as_ref().is_some_and(|end| end.outcome == TurnOutcome::Error)
  }

  /// The messages the turn added after its user message, as later requests in it send them.
  pub(super) fn added_messages(&self) -> Vec<ChatHistoryMessage> {
    self
      .entries
      .iter()
      .filter_map(|entry| match entry {
        TurnEntry::Response(response) if !response.partial => response.message.clone(),
        TurnEntry::Message(message, _) => Some(message.message.clone()),
        _ => None,
      })
      .collect()
  }

  /// A model reply is logged before its calls run. An error during execution can leave a reply without
  /// all its results. Replay only whole rounds, in the order execute_round writes them, including reminders.
  fn recovered_messages(&self) -> Vec<ChatHistoryMessage> {
    let mut messages = self.added_messages();
    let mut keep = 0;
    while let Some(reply) = messages.get(keep) {
      let Some(calls) = reply.tool_calls.as_deref().filter(|calls| !calls.is_empty()) else { break };
      let results = &messages[keep + 1..];
      if reply.role != "assistant"
        || results.len() < calls.len()
        || !calls.iter().zip(results).all(|(call, result)| {
          !call.id.trim().is_empty() && result.role == "tool" && result.tool_call_id.as_ref() == Some(&call.id)
        })
      {
        break;
      }
      keep += 1 + calls.len();
      while messages.get(keep).is_some_and(|message| message.role == "system") {
        keep += 1;
      }
    }
    messages.truncate(keep);
    // Some llama.cpp templates require an assistant message before the next user message. Keep this fixed
    // for exact replay and never send the provider's diagnostic or present a partial answer as complete.
    messages.push(ChatHistoryMessage::from_wire(&OpenAiChatMessage::text(
      "assistant",
      "[This response ended early due to an error.]".to_owned(),
    )));
    messages
  }

  /// The answer of a completed turn: its last reply.
  pub(super) fn assistant_text(&self) -> Option<String> {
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

  /// The turn's activity, for showing it: a round per model request, with its reasoning, answer and tool calls.
  pub(super) fn rounds(&self) -> Vec<ActivityRound> {
    let annotations = self.end.as_ref().map(|end| end.tool_calls.as_slice()).unwrap_or_default();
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
                .iter()
                .find(|annotation| annotation.call_id == call.id)
                .cloned()
                .unwrap_or_else(|| ActivityToolCall::from_call(call))
            })
            .collect();
        }
        TurnEntry::Message(..) => {}
      }
    }
    rounds
  }

  fn records(&self) -> Vec<TranscriptRecord> {
    let mut records = vec![TranscriptRecord::User(self.user.clone())];
    records.extend(self.entries.iter().cloned().map(|entry| match entry {
      TurnEntry::Request(request) => TranscriptRecord::Request(request),
      TurnEntry::Response(response) => TranscriptRecord::Response(response),
      TurnEntry::Message(record, made_work) => TranscriptRecord::Message { record, made_work },
    }));
    records.extend(self.end.clone().map(TranscriptRecord::End));
    records
  }
}

fn user_message(user: &UserRecord) -> ChatHistoryMessage {
  ChatHistoryMessage {
    role: "user".to_owned(),
    content: Some(user.model_content()),
    reasoning_content: None,
    tool_call_id: None,
    tool_calls: None,
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TurnStatus {
  Running,
  Completed,
  Cancelled,
  Error,
  /// The turn never ended, and is not running: the server stopped during it.
  Interrupted,
}

impl Transcript {
  /// Advances on each new user record and deletion. New request IDs must match
  /// this revision; an existing ID recovers its original operation before the submitted revision is checked.
  pub(super) fn revision(&self) -> usize {
    self.header.revision_base.unwrap_or(0) + self.turns.len()
  }

  /// Identity is scoped by the owning user and chat file. Keeping the first accepted user record authoritative
  /// lets retries recover after registry cleanup or a restart without a separate durable idempotency store.
  pub(super) fn request_index(&self, request_id: &str) -> Option<usize> {
    self.turns.iter().position(|turn| turn.user.request_id == request_id)
  }

  /// `turn_running` is whether a turn holds the chat lock now. Only the last turn can be running;
  /// an earlier turn without an end was interrupted. Derived on read: nothing is written for it.
  pub(super) fn turn_status(&self, index: usize, turn_running: bool) -> TurnStatus {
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

  /// A trailing error is recovered on the next send. Once a follow-up exists, use what it recorded.
  pub(super) fn in_history(&self, index: usize) -> bool {
    let turn = &self.turns[index];
    turn.completed()
      || (turn.failed() && self.turns.get(index + 1).is_none_or(|next| next.user.includes_previous_error))
  }

  /// Tool results stay whole for the rest of the chat. Replacing earlier turns' results with short stubs was tried:
  /// weak models then answered follow-ups from the stubs instead of reading again, and made up what they had read.
  fn history_before(&self, index: usize) -> Vec<ChatHistoryMessage> {
    let mut messages = vec![];
    for (i, turn) in self.turns[..index].iter().enumerate() {
      if self.in_history(i) {
        messages.push(user_message(&turn.user));
        messages.extend(if turn.failed() { turn.recovered_messages() } else { turn.added_messages() });
      }
    }
    messages
  }

  pub(super) fn history(&self) -> Vec<ChatHistoryMessage> {
    self.history_before(self.turns.len())
  }

  /// Rebuild the original request without consulting current provider settings.
  #[cfg_attr(not(test), allow(dead_code))]
  pub(super) fn rebuild_request(&self, request_id: &str, number: usize) -> InfuResult<OpenAiChatCompletionRequest> {
    let index = self.request_index(request_id).ok_or("Unknown chat turn.")?;
    let turn = &self.turns[index];
    let request = turn
      .entries
      .iter()
      .find_map(|entry| match entry {
        TurnEntry::Request(request) if request.number == number => Some(request),
        _ => None,
      })
      .ok_or("Unknown model request.")?;
    let adapter =
      request.adapter.ok_or("Exact reconstruction unavailable because the request has no recorded adapter.")?;
    let setup = self.header.setup.as_ref().ok_or("Missing chat setup.")?;
    let mut messages = vec![OpenAiChatMessage::text("system", setup.system_prompt.clone())];
    let mut history = self.history_before(index);
    history.push(user_message(&turn.user));
    history.extend(turn.added_messages());
    messages.extend(history.iter().map(|message| message.into_wire(&message.role)));
    if request.messages > messages.len() {
      return Err("Missing messages in recorded chat request.".into());
    }
    let mut payload: OpenAiChatCompletionRequest = serde_json::from_value(request.params.clone())?;
    payload.messages = messages_for_adapter(adapter, &messages[..request.messages]);
    if request.tools {
      payload.tools = setup.tools.clone();
    }
    Ok(payload)
  }

  /// Whether the content of this item is in the model history: attached to a message, read from
  /// scope or attached by the user. Either way the model has it, so a scope item is not attached again.
  pub(super) fn has_item_in_history(&self, item_id: &str) -> bool {
    self
      .turns
      .iter()
      .enumerate()
      .filter(|(index, _)| self.in_history(*index))
      .any(|(_, turn)| turn.user.attachments.iter().any(|attachment| attachment.item_id.as_deref() == Some(item_id)))
  }

  /// What the user gave this chat, and what it made, which it may read and write whatever its scope (see
  /// `grant::Grant`): the page each message was sent from, the items the user attached, and the pages write calls
  /// made. From every turn, the running one and those that didn't complete included: a grant isn't taken back.
  /// Items attached by the server from a scope of chosen items are not given: a scope says what to read.
  pub(super) fn granted_ids(&self) -> HashSet<Uid> {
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

  pub(super) fn made_work_ids(&self) -> HashSet<Uid> {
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
  pub(super) fn has_attachment(&self, id: &str) -> bool {
    self.turns.iter().any(|turn| turn.user.attachments.iter().any(|attachment| attachment.id == id))
  }

  fn check(&self, record: &TranscriptRecord) -> InfuResult<()> {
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

  fn apply(&mut self, record: TranscriptRecord) -> InfuResult<()> {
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

pub(super) fn transcript_path(data_dir: &str, user_id: &Uid, query_item_id: &Uid) -> InfuResult<PathBuf> {
  crate::ai::chat_transcripts::transcript_path(data_dir, user_id, query_item_id)
}

/// The length of the complete records: everything up to and including the last newline.
fn complete_len(bytes: &[u8]) -> usize {
  bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |index| index + 1)
}

/// Parses the complete records. None if there is not even a complete header line. A malformed record
/// before the last line is an error, never skipped.
pub(super) fn parse_transcript(bytes: &[u8]) -> InfuResult<Option<Transcript>> {
  let complete = &bytes[..complete_len(bytes)];
  if complete.is_empty() {
    return Ok(None);
  }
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

/// Reads a transcript without the chat lock. A record being appended concurrently is an incomplete
/// last line and is ignored.
pub(super) async fn read_transcript(
  data_dir: &str,
  user_id: &Uid,
  query_item_id: &Uid,
) -> InfuResult<Option<Transcript>> {
  match read_transcript_bytes(data_dir, user_id, query_item_id).await? {
    Some(bytes) => parse_transcript(&bytes),
    None => Ok(None),
  }
}

/// A snapshot of the complete records, without taking the chat lock or changing the file.
pub(super) async fn read_transcript_bytes(
  data_dir: &str,
  user_id: &Uid,
  query_item_id: &Uid,
) -> InfuResult<Option<Vec<u8>>> {
  let path = transcript_path(data_dir, user_id, query_item_id)?;
  let mut bytes = match fs::read(&path).await {
    Ok(bytes) => bytes,
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
    Err(e) => return Err(e.into()),
  };
  bytes.truncate(complete_len(&bytes));
  Ok(Some(bytes))
}

type ChatLockKey = (Uid, Uid);

fn chat_locks() -> &'static Mutex<HashMap<ChatLockKey, Weak<tokio::sync::Mutex<()>>>> {
  static LOCKS: OnceLock<Mutex<HashMap<ChatLockKey, Weak<tokio::sync::Mutex<()>>>>> = OnceLock::new();
  LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn chat_lock(user_id: &Uid, query_item_id: &Uid) -> Arc<tokio::sync::Mutex<()>> {
  let mut locks = chat_locks().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
  let key = (user_id.clone(), query_item_id.clone());
  if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
    return lock;
  }
  locks.retain(|_, lock| lock.strong_count() > 0);
  let lock = Arc::new(tokio::sync::Mutex::new(()));
  locks.insert(key, Arc::downgrade(&lock));
  lock
}

/// Whether the chat lock is held: a turn is running, or, briefly, a persist or delete.
pub(super) fn chat_is_locked(user_id: &Uid, query_item_id: &Uid) -> bool {
  let locks = chat_locks().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
  let key = (user_id.clone(), query_item_id.clone());
  locks.get(&key).and_then(Weak::upgrade).is_some_and(|lock| lock.try_lock().is_err())
}

/// Takes the chat lock, or returns None if it is held. A turn holds it for its whole length, and a
/// second turn, a persist or a delete is rejected rather than queued. Truncates an incomplete last
/// line left by a failed append before anything else can be appended.
pub(super) async fn try_lock_transcript(
  data_dir: &str,
  user_id: &Uid,
  query_item_id: &Uid,
) -> InfuResult<Option<LockedTranscript>> {
  let path = transcript_path(data_dir, user_id, query_item_id)?;
  let Ok(guard) = chat_lock(user_id, query_item_id).try_lock_owned() else {
    return Ok(None);
  };
  let bytes = match fs::read(&path).await {
    Ok(bytes) => bytes,
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
    Err(e) => return Err(e.into()),
  };
  let transcript = parse_transcript(&bytes)?;
  let complete_len = complete_len(&bytes);
  if transcript.is_some() && complete_len < bytes.len() {
    let file = fs::OpenOptions::new().write(true).open(&path).await?;
    file.set_len(complete_len as u64).await?;
    file.sync_all().await?;
  }
  Ok(Some(LockedTranscript { _guard: guard, path, transcript, failed: false }))
}

/// A transcript under the chat lock.
pub(super) struct LockedTranscript {
  _guard: OwnedMutexGuard<()>,
  path: PathBuf,
  /// None if the file does not exist, or has no complete header line.
  transcript: Option<Transcript>,
  /// Set when a write fails, after which the file may not match `transcript`. Taking the lock again
  /// re-reads and repairs it.
  failed: bool,
}

impl LockedTranscript {
  pub(super) fn transcript(&self) -> Option<&Transcript> {
    self.transcript.as_ref()
  }

  /// Creates the file with its header, atomically and synced. A file without a complete header line
  /// is replaced.
  pub(super) async fn create(&mut self, header: TranscriptHeader) -> InfuResult<()> {
    if self.transcript.is_some() {
      return Err(format!("Transcript '{}' already exists.", self.path.display()).into());
    }
    if header.version != TRANSCRIPT_FORMAT_VERSION {
      return Err(format!("Unsupported transcript format version {}.", header.version).into());
    }
    let line = record_line(&TranscriptRecord::Header(header.clone()))?;
    atomic_write(&self.path, line.as_bytes()).await?;
    self.transcript = Some(Transcript { header, turns: vec![] });
    Ok(())
  }

  /// Creates the file as a copy of `source`'s turns under a new header, atomically and synced: for continuing a
  /// persisted chat in a new live chat.
  pub(super) async fn create_copy(&mut self, header: TranscriptHeader, source: &Transcript) -> InfuResult<()> {
    if self.transcript.is_some() {
      return Err(format!("Transcript '{}' already exists.", self.path.display()).into());
    }
    let content = transcript_content(header, source)?;
    let transcript = parse_transcript(content.as_bytes())?.ok_or("The copied transcript has no header.")?;
    atomic_write(&self.path, content.as_bytes()).await?;
    self.transcript = Some(transcript);
    Ok(())
  }

  /// The file's bytes: its complete records, since taking the lock truncated any incomplete last line.
  pub(super) async fn bytes(&self) -> InfuResult<Vec<u8>> {
    Ok(fs::read(&self.path).await?)
  }

  /// Replace the file atomically so unlocked readers see a complete transcript on either side of the edit.
  pub(super) async fn delete_from(&mut self, request_id: &str, expected_revision: usize) -> InfuResult<bool> {
    let Some(chat) = self.transcript.as_mut() else { return Ok(false) };
    if chat.revision() != expected_revision {
      return Ok(false);
    }
    let Some(index) = chat.request_index(request_id) else { return Ok(false) };
    let mut header = chat.header.clone();
    header.revision_base = Some(expected_revision + 1 - index);
    let mut bytes = record_line(&TranscriptRecord::Header(header.clone()))?.into_bytes();
    // Copy retained records verbatim, including fields from earlier transcript versions.
    let original = fs::read(&self.path).await?;
    let keep = chat.turns[..index].iter().map(|t| 1 + t.entries.len() + usize::from(t.end.is_some())).sum();
    for line in original.split_inclusive(|b| *b == b'\n').skip(1).take(keep) {
      bytes.extend_from_slice(line);
    }
    atomic_write(&self.path, &bytes).await?;
    chat.header = header;
    chat.turns.truncate(index);
    Ok(true)
  }

  /// Removes the file, under the lock.
  pub(super) async fn remove(self) -> InfuResult<()> {
    remove_file_if_present(&self.path.with_extension("topics.json")).await?;
    remove_file_if_present(&self.path).await?;
    remove_file_if_present(&self.path.with_extension("sources.json")).await
  }

  pub(super) async fn append_user(&mut self, mut user: UserRecord) -> InfuResult<()> {
    user.includes_previous_error = self.transcript().and_then(|t| t.turns.last()).is_some_and(TranscriptTurn::failed);
    self.append(TranscriptRecord::User(user)).await
  }

  /// Records a model request of the last turn, before it is sent.
  pub(super) async fn append_request(&mut self, request: RequestRecord) -> InfuResult<()> {
    self.append(TranscriptRecord::Request(request)).await
  }

  pub(super) async fn append_response(&mut self, response: ResponseRecord) -> InfuResult<()> {
    self.append(TranscriptRecord::Response(response)).await
  }

  pub(super) async fn append_message(&mut self, message: MessageRecord) -> InfuResult<()> {
    self.append_work_message(message, vec![]).await
  }

  pub(super) async fn append_work_message(&mut self, record: MessageRecord, made_work: Vec<Uid>) -> InfuResult<()> {
    self.append(TranscriptRecord::Message { record, made_work }).await
  }

  /// Ends the last turn, which must have the same request id and must not have ended.
  pub(super) async fn append_end(&mut self, end: EndRecord) -> InfuResult<()> {
    self.append(TranscriptRecord::End(end)).await
  }

  async fn append(&mut self, record: TranscriptRecord) -> InfuResult<()> {
    if self.failed {
      return Err(format!("An earlier write to transcript '{}' failed.", self.path.display()).into());
    }
    let transcript = self.transcript.as_mut().ok_or("Transcript does not exist.")?;
    transcript.check(&record)?;
    let line = record_line(&record)?;
    let result: InfuResult<()> = async {
      let mut file = fs::OpenOptions::new().append(true).open(&self.path).await?;
      file.write_all(line.as_bytes()).await?;
      file.sync_data().await?;
      Ok(())
    }
    .await;
    if result.is_err() {
      self.failed = true;
      return result;
    }
    transcript.apply(record)
  }
}

async fn remove_file_if_present(path: &std::path::Path) -> InfuResult<()> {
  match fs::remove_file(path).await {
    Ok(()) => Ok(()),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
    Err(e) => Err(e.into()),
  }
}

/// Removes a transcript, unless the chat lock is held: a turn still running keeps its file. Returns whether the
/// transcript is gone. Does not read the file, so a malformed transcript is removed too.
pub(super) async fn remove_transcript_unless_locked(
  data_dir: &str,
  user_id: &Uid,
  query_item_id: &Uid,
) -> InfuResult<bool> {
  let path = transcript_path(data_dir, user_id, query_item_id)?;
  let Ok(_guard) = chat_lock(user_id, query_item_id).try_lock_owned() else {
    return Ok(false);
  };
  remove_file_if_present(&path.with_extension("topics.json")).await?;
  remove_file_if_present(&path).await?;
  remove_file_if_present(&path.with_extension("sources.json")).await?;
  Ok(true)
}

/// Removes the transcripts of a user whose query item is not live, and temporary files left by an interrupted
/// create. Returns the number of transcripts removed. For use at startup, before any chat can run.
pub(super) async fn remove_orphan_transcripts(
  data_dir: &str,
  user_id: &Uid,
  is_live: impl Fn(&Uid) -> bool,
) -> InfuResult<usize> {
  let mut dir = expand_tilde(data_dir).ok_or("Could not interpret path.")?;
  dir.push(format!("user_{}", user_id));
  dir.push(CHATS_DIR_NAME);
  let mut entries = match fs::read_dir(&dir).await {
    Ok(entries) => entries,
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
    Err(e) => return Err(e.into()),
  };
  let mut removed = 0;
  while let Some(entry) = entries.next_entry().await? {
    let name = entry.file_name().to_string_lossy().into_owned();
    if name.starts_with(".artifact-") && name.ends_with(".tmp") {
      remove_file_if_present(&entry.path()).await?;
      continue;
    }
    if let Some(id) =
      name.strip_suffix(".sources.json").or_else(|| name.strip_suffix(".topics.json")).filter(|id| is_uid(id))
    {
      if !is_live(&id.to_owned()) {
        remove_file_if_present(&entry.path()).await?;
      }
      continue;
    }
    let Some(query_item_id) = name.strip_suffix(".chat").filter(|id| is_uid(id)).map(str::to_owned) else {
      continue;
    };
    if !is_live(&query_item_id) && remove_transcript_unless_locked(data_dir, user_id, &query_item_id).await? {
      removed += 1;
    }
  }
  Ok(removed)
}

fn transcript_content(header: TranscriptHeader, source: &Transcript) -> InfuResult<String> {
  let mut content = record_line(&TranscriptRecord::Header(header))?;
  for record in source.turns.iter().flat_map(TranscriptTurn::records) {
    content.push_str(&record_line(&record)?);
  }
  Ok(content)
}

fn record_line(record: &TranscriptRecord) -> InfuResult<String> {
  let mut line = serde_json::to_string(record)?;
  line.push('\n');
  Ok(line)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::query_configuration::QueryConfiguration;
  use infusdk::util::uid::new_uid;
  use std::path::Path;

  struct TempDir(PathBuf);

  impl Drop for TempDir {
    fn drop(&mut self) {
      let _ = std::fs::remove_dir_all(&self.0);
    }
  }

  struct Fixture {
    dir: TempDir,
    user_id: Uid,
    query_item_id: Uid,
  }

  impl Fixture {
    fn new() -> Self {
      let dir = TempDir(std::env::temp_dir().join(format!("infumap-transcript-test-{}", new_uid())));
      Fixture { dir, user_id: new_uid(), query_item_id: new_uid() }
    }

    fn data_dir(&self) -> &str {
      self.dir.0.to_str().unwrap()
    }

    fn path(&self) -> PathBuf {
      transcript_path(self.data_dir(), &self.user_id, &self.query_item_id).unwrap()
    }

    async fn lock(&self) -> LockedTranscript {
      try_lock_transcript(self.data_dir(), &self.user_id, &self.query_item_id).await.unwrap().unwrap()
    }

    async fn read(&self) -> Option<Transcript> {
      read_transcript(self.data_dir(), &self.user_id, &self.query_item_id).await.unwrap()
    }

    async fn create(&self) -> LockedTranscript {
      let mut locked = self.lock().await;
      let header = TranscriptHeader {
        version: TRANSCRIPT_FORMAT_VERSION,
        revision_base: None,
        query_item_id: self.query_item_id.clone(),
        created_at: 1,
        server_version: "test".to_owned(),
        setup: None,
      };
      locked.create(header).await.unwrap();
      locked
    }
  }

  fn settings() -> TurnSettings {
    TurnSettings {
      configuration: QueryConfiguration {
        scope: crate::query_configuration::ScopeRef::Everything,
        model: None,
        capabilities: vec![],
        privacy_mode: crate::query_configuration::PrivacyMode::Guarded,
      },
      scope_item_ids: vec![],
      applied_profile: None,
    }
  }

  fn user(request_id: &str, text: &str) -> UserRecord {
    user_with(request_id, text, vec![])
  }

  fn user_with(request_id: &str, text: &str, attachments: Vec<ChatAttachment>) -> UserRecord {
    UserRecord::new(request_id.to_owned(), 10, text.to_owned(), attachments, settings(), None)
  }

  fn attachment(title: &str, text: &str) -> ChatAttachment {
    ChatAttachment {
      id: new_uid(),
      item_id: None,
      attached_by_user: true,
      title: title.to_owned(),
      mime_type: "text/plain".to_owned(),
      size_bytes: text.len(),
      text: text.to_owned(),
    }
  }

  fn message(role: &str, content: &str) -> ChatHistoryMessage {
    ChatHistoryMessage {
      role: role.to_owned(),
      content: Some(content.to_owned()),
      reasoning_content: None,
      tool_call_id: None,
      tool_calls: None,
    }
  }

  fn request(request_id: &str, number: usize, messages: usize) -> RequestRecord {
    RequestRecord {
      request_id: request_id.to_owned(),
      number,
      provider: "p".to_owned(),
      adapter: Some(ChatAdapter::OpenaiCompatible),
      messages,
      tools: false,
      params: serde_json::json!({ "model": "m", "stream": true }),
      started_at: 10,
    }
  }

  #[test]
  fn historical_openai_request_records_use_the_compatible_adapter() {
    let mut record = serde_json::to_value(request("r", 1, 1)).unwrap();
    assert_eq!(record["adapter"], "openai_compatible");
    record["adapter"] = serde_json::json!("openai");
    let restored: RequestRecord = serde_json::from_value(record).unwrap();
    assert_eq!(restored.adapter, Some(ChatAdapter::OpenaiCompatible));
  }

  fn response(request_id: &str, number: usize, message: ChatHistoryMessage, partial: bool) -> ResponseRecord {
    ResponseRecord {
      request_id: request_id.to_owned(),
      number,
      ended_at: 15,
      info: None,
      message: Some(message),
      partial,
      error: None,
    }
  }

  fn end(request_id: &str, outcome: TurnOutcome) -> EndRecord {
    EndRecord {
      request_id: request_id.to_owned(),
      outcome,
      ended_at: 20,
      error: if outcome == TurnOutcome::Error { Some("backend failed".to_owned()) } else { None },
      context_tokens: None,
      tool_calls: vec![],
      privacy_reviews: vec![],
    }
  }

  /// Records a turn's messages as a run would: a request and its reply for each model message, the others as added
  /// messages, then the end.
  async fn finish_turn(
    locked: &mut LockedTranscript,
    request_id: &str,
    outcome: TurnOutcome,
    messages: Vec<ChatHistoryMessage>,
  ) {
    let mut number = 0;
    for message in messages {
      if message.role == "assistant" {
        number += 1;
        locked.append_request(request(request_id, number, 2)).await.unwrap();
        locked.append_response(response(request_id, number, message, false)).await.unwrap();
      } else {
        locked
          .append_message(MessageRecord { request_id: request_id.to_owned(), message, made: vec![] })
          .await
          .unwrap();
      }
    }
    locked.append_end(end(request_id, outcome)).await.unwrap();
  }

  fn history_json(transcript: &Transcript) -> Value {
    serde_json::to_value(transcript.history()).unwrap()
  }

  /// Appends bytes directly, as a failed or foreign write would. Synchronous, so the bytes are in the file when this
  /// returns: a dropped tokio file finishes its last write in the background.
  fn append_raw(path: &Path, bytes: &[u8]) {
    use std::io::Write as _;
    std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(bytes).unwrap();
  }

  async fn file_len(path: &Path) -> u64 {
    fs::metadata(path).await.unwrap().len()
  }

  #[tokio::test]
  async fn round_trip() {
    let f = Fixture::new();
    assert!(f.read().await.is_none());
    let mut locked = f.create().await;
    locked.append_user(user("r1", "first")).await.unwrap();
    finish_turn(&mut locked, "r1", TurnOutcome::Completed, vec![message("assistant", "answer one")]).await;
    locked.append_user(user("r2", "second")).await.unwrap();
    finish_turn(&mut locked, "r2", TurnOutcome::Error, vec![]).await;
    drop(locked);

    let transcript = f.read().await.unwrap();
    assert_eq!(transcript.header.query_item_id, f.query_item_id);
    assert_eq!(transcript.revision(), 2);
    assert_eq!(transcript.turns[1].user.text, "second");
    assert_eq!(transcript.turn_status(0, false), TurnStatus::Completed);
    assert_eq!(transcript.turn_status(1, false), TurnStatus::Error);
    assert_eq!(transcript.turns[0].assistant_text().as_deref(), Some("answer one"));
    assert_eq!(transcript.turns[1].end.as_ref().unwrap().error.as_deref(), Some("backend failed"));
  }

  #[tokio::test]
  async fn reconstruction_uses_the_adapter_recorded_for_each_request() {
    let f = Fixture::new();
    let mut locked = f.lock().await;
    locked
      .create(TranscriptHeader {
        version: TRANSCRIPT_FORMAT_VERSION,
        revision_base: None,
        query_item_id: f.query_item_id.clone(),
        created_at: 1,
        server_version: "test".into(),
        setup: Some(ChatSetup {
          system_prompt: "original prompt".into(),
          tools: vec![],
          tool_targets: BTreeMap::new(),
          scope: ScopeRef::Everything,
          scope_item_ids: vec![],
          capabilities: vec![],
        }),
      })
      .await
      .unwrap();
    locked.append_user(user("r1", "first")).await.unwrap();
    let mut assistant = message("assistant", "answer");
    assistant.reasoning_content = Some("reasoning".into());
    locked.append_request(request("r1", 1, 2)).await.unwrap();
    locked.append_response(response("r1", 1, assistant, false)).await.unwrap();
    locked
      .append_message(MessageRecord { request_id: "r1".into(), message: message("system", "reminder"), made: vec![] })
      .await
      .unwrap();
    let mut second = request("r1", 2, 4);
    second.adapter = Some(ChatAdapter::LlamaCpp);
    second.params =
      serde_json::json!({"model":"local","stream":true,"reasoning_effort":"none","repeat_penalty":1.1,"max_tokens":20});
    locked.append_request(second).await.unwrap();
    locked.append_response(response("r1", 2, message("assistant", "done"), false)).await.unwrap();
    locked.append_end(end("r1", TurnOutcome::Completed)).await.unwrap();
    // Older versions skipped errors. Appending a new turn must not change the recorded follow-up.
    locked.append_user(user("old", "skipped")).await.unwrap();
    locked.append_end(end("old", TurnOutcome::Error)).await.unwrap();
    locked.append(TranscriptRecord::User(user("r2", "follow-up"))).await.unwrap();
    let mut next = request("r2", 1, 6);
    next.adapter = Some(ChatAdapter::Openrouter);
    next.params = serde_json::json!({"model":"hosted","stream":true,"reasoning":{"effort":"low","exclude":false}});
    locked.append_request(next).await.unwrap();
    locked.append_end(end("r2", TurnOutcome::Error)).await.unwrap();
    locked.append_user(user("r3", "continue")).await.unwrap();
    locked.append_request(request("r3", 1, 8)).await.unwrap();
    drop(locked);

    let transcript = f.read().await.unwrap();
    let local = transcript.rebuild_request("r1", 2).unwrap();
    assert_eq!(local.messages.len(), 4);
    assert_eq!(local.messages[2].reasoning_content.as_deref(), Some("reasoning"));
    assert_eq!(local.messages[3].role, "user");
    assert_eq!(local.reasoning_effort.as_deref(), Some("none"));
    assert_eq!(local.generation["repeat_penalty"], 1.1);
    assert_eq!(serde_json::to_value(&local).unwrap()["max_tokens"], 20);
    let info = serde_json::to_value(transcript.turns[0].rounds()).unwrap();
    assert_eq!(info[1]["info"]["generation"], serde_json::json!({"repetitionPenalty":1.1,"maxTokens":20}));
    let hosted = transcript.rebuild_request("r2", 1).unwrap();
    assert_eq!(hosted.messages.len(), 6);
    assert!(hosted.messages[2].reasoning_content.is_none());
    assert_eq!(hosted.messages[3].role, "system");
    assert_eq!(hosted.reasoning.unwrap().effort.as_deref(), Some("low"));
    assert_eq!(hosted.messages[5].content.as_deref(), Some("follow-up"));
    let resumed = transcript.rebuild_request("r3", 1).unwrap();
    assert_eq!(resumed.messages[5].content.as_deref(), Some("follow-up"));
    assert_eq!(resumed.messages[6].role, "assistant");
    assert_eq!(resumed.messages[7].content.as_deref(), Some("continue"));
  }

  #[tokio::test]
  async fn missing_adapter_prevents_exact_replay_but_preserves_history() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    locked.append_user(user("r1", "first")).await.unwrap();
    let mut original = request("r1", 1, 2);
    original.adapter = None;
    locked.append_request(original).await.unwrap();
    locked.append_response(response("r1", 1, message("assistant", "answer"), false)).await.unwrap();
    locked.append_end(end("r1", TurnOutcome::Completed)).await.unwrap();
    drop(locked);

    let transcript = f.read().await.unwrap();
    assert_eq!(transcript.history().len(), 2);
    let error = transcript.rebuild_request("r1", 1).err().unwrap();
    assert!(error.message().contains("no recorded adapter"));
  }

  /// The activity shown for a turn comes from its requests and replies, with the tool calls' display details from
  /// its end. A reply cut short is shown, marked incomplete, but is not history.
  #[tokio::test]
  async fn rounds_come_from_requests_and_replies() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    locked.append_user(user("r1", "first")).await.unwrap();
    let mut calling = message("assistant", "");
    calling.content = None;
    calling.reasoning_content = Some("thinking".to_owned());
    calling.tool_calls = Some(vec![super::super::OpenAiToolCall {
      id: "c1".to_owned(),
      tool_type: "function".to_owned(),
      function: super::super::OpenAiToolCallFunction {
        name: "search".to_owned(),
        arguments: serde_json::json!({ "query": "x" }),
      },
    }]);
    locked.append_request(request("r1", 1, 2)).await.unwrap();
    locked.append_response(response("r1", 1, calling, false)).await.unwrap();
    locked
      .append_message(MessageRecord {
        request_id: "r1".to_owned(),
        message: ChatHistoryMessage { tool_call_id: Some("c1".into()), ..message("tool", "full search results") },
        made: vec![],
      })
      .await
      .unwrap();
    locked.append_request(request("r1", 2, 4)).await.unwrap();
    locked.append_response(response("r1", 2, message("assistant", "half an ans"), true)).await.unwrap();
    let mut ended = end("r1", TurnOutcome::Cancelled);
    ended.privacy_reviews.push(crate::ai::inference::PrivacyReview {
      round: 1,
      request: Some(serde_json::json!({"model":"private-reviewer"})),
      ..Default::default()
    });
    ended.tool_calls = vec![ActivityToolCall {
      call_id: "c1".to_owned(),
      name: "search".to_owned(),
      source: None,
      status: ActivityToolCallStatus::Complete,
      summary: Some("3 results".to_owned()),
      arguments: Some(serde_json::json!({ "query": "x" })),
      query: None,
      url: None,
      duration_ms: Some(12),
      result_preview: Some(serde_json::json!({"count":3})),
      preview: None,
    }];
    locked.append_end(ended).await.unwrap();
    let json = super::super::transcript_view::format(&locked.bytes().await.unwrap()).unwrap();
    let view: Value = serde_json::from_slice(&json).unwrap();
    let displayed = &view["turns"][0]["rounds"];
    assert_eq!(displayed[0]["privacyReview"]["request"]["model"], "private-reviewer");
    assert_eq!(displayed[0]["response"]["reasoningContent"], "thinking");
    let call = &displayed[0]["toolCalls"][0];
    assert_eq!(call["arguments"]["query"], "x");
    assert_eq!(call["durationMs"], 12);
    assert_eq!(call["resultPreview"]["count"], 3);
    assert!(call.get("result").is_none());
    assert!(!view.to_string().contains("full search results"));
    assert_eq!(displayed[1]["response"]["partial"], true);
    assert_eq!(displayed[1]["response"]["content"], "half an ans");
    drop(locked);

    let turn = &f.read().await.unwrap().turns[0];
    let rounds = turn.rounds();
    assert_eq!(rounds.len(), 2);
    assert_eq!(rounds[0].privacy_review.as_ref().unwrap().request.as_ref().unwrap()["model"], "private-reviewer");
    assert!(rounds[1].privacy_review.is_none());
    assert!(!serde_json::to_string(&turn.added_messages()).unwrap().contains("private-reviewer"));
    let historical = rounds[0].info.as_ref().unwrap();
    assert_eq!(historical.model, "m");
    assert_eq!(historical.duration_ms, Some(5));
    assert!(historical.prefill_tps.is_none());
    assert_eq!(rounds[0].reasoning, "thinking");
    assert!(rounds[0].complete);
    assert_eq!(rounds[0].tool_calls[0].duration_ms, Some(12));
    assert_eq!(rounds[1].answer, "half an ans");
    assert!(!rounds[1].complete);
    assert_eq!(turn.added_messages().len(), 2, "the partial reply is not history");
    assert_eq!(turn.added_messages()[1].content.as_deref(), Some("full search results"));
    assert!(turn.assistant_text().is_none());
  }

  #[tokio::test]
  async fn consecutive_errors_keep_whole_tool_rounds_without_dangling_calls_or_partial_answers() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    let call = |id: &str| super::super::OpenAiToolCall {
      id: id.to_owned(),
      tool_type: "function".to_owned(),
      function: super::super::OpenAiToolCallFunction { name: "search".to_owned(), arguments: serde_json::json!({}) },
    };
    let result =
      |id: &str, text: &str| ChatHistoryMessage { tool_call_id: Some(id.to_owned()), ..message("tool", text) };
    locked.append_user(user("r1", "original")).await.unwrap();
    let mut first = message("assistant", "looking");
    first.tool_calls = Some(vec![call("a"), call("b")]);
    let mut unfinished = message("assistant", "unfinished");
    unfinished.tool_calls = Some(vec![call("c"), call("d")]);
    finish_turn(
      &mut locked,
      "r1",
      TurnOutcome::Error,
      vec![
        first,
        result("a", "one"),
        result("b", "two"),
        message("system", "reminder"),
        unfinished,
        result("c", "orphan"),
      ],
    )
    .await;
    locked.append_user(user("r2", "try again")).await.unwrap();
    locked.append_request(request("r2", 1, 8)).await.unwrap();
    locked.append_response(response("r2", 1, message("assistant", "partial"), true)).await.unwrap();
    locked.append_end(end("r2", TurnOutcome::Error)).await.unwrap();
    drop(locked);

    let transcript = f.read().await.unwrap();
    let history = transcript.history();
    let contents = history.iter().map(|m| m.content.as_deref().unwrap()).collect::<Vec<_>>();
    assert_eq!(&contents[..5], &["original", "looking", "one", "two", "reminder"]);
    assert_eq!(history.len(), 8);
    assert_eq!(history[5].role, "assistant");
    assert_eq!(contents[6], "try again");
    assert_eq!(history[7].role, "assistant");
    assert_eq!(contents[5], contents[7]);
    assert!(!history_json(&transcript).to_string().contains("backend failed"));
  }

  #[tokio::test]
  async fn history_skips_cancelled_turns() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    locked.append_user(user("r1", "first")).await.unwrap();
    let r1 = vec![message("assistant", "calling"), message("tool", "result"), message("assistant", "answer one")];
    finish_turn(&mut locked, "r1", TurnOutcome::Completed, r1).await;
    locked.append_user(user("r2", "cancelled question")).await.unwrap();
    finish_turn(&mut locked, "r2", TurnOutcome::Cancelled, vec![]).await;
    locked.append_user(user("r3", "third")).await.unwrap();
    finish_turn(&mut locked, "r3", TurnOutcome::Completed, vec![message("assistant", "answer three")]).await;
    drop(locked);

    let transcript = f.read().await.unwrap();
    assert_eq!(transcript.revision(), 3);
    assert_eq!(transcript.turn_status(1, false), TurnStatus::Cancelled);
    assert_eq!(
      history_json(&transcript),
      serde_json::json!([
        { "role": "user", "content": "first" },
        { "role": "assistant", "content": "calling" },
        { "role": "tool", "content": "result" },
        { "role": "assistant", "content": "answer one" },
        { "role": "user", "content": "third" },
        { "role": "assistant", "content": "answer three" },
      ])
    );
  }

  #[tokio::test]
  async fn attachments_are_kept_and_sent_before_the_text() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    let first = user_with(
      "r1",
      "summarize these",
      vec![attachment("Pasted \"text\"", "line one\nline two\n"), attachment("Notes.md", "# Notes")],
    );
    let first_ids = first.attachments.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
    locked.append_user(first).await.unwrap();
    finish_turn(&mut locked, "r1", TurnOutcome::Completed, vec![message("assistant", "summary")]).await;
    locked.append_user(user_with("r2", "", vec![attachment("Pasted text", "never sent")])).await.unwrap();
    finish_turn(&mut locked, "r2", TurnOutcome::Cancelled, vec![]).await;
    locked.append_user(user_with("r3", "", vec![attachment("Pasted text", "just this")])).await.unwrap();
    finish_turn(&mut locked, "r3", TurnOutcome::Completed, vec![message("assistant", "ok")]).await;
    drop(locked);

    let transcript = f.read().await.unwrap();
    assert_eq!(transcript.revision(), 3);
    let attachments = &transcript.turns[0].user.attachments;
    assert_eq!(attachments.iter().map(|a| a.id.clone()).collect::<Vec<_>>(), first_ids);
    assert_eq!(attachments[0].text, "line one\nline two\n");
    assert_eq!(attachments[1].size_bytes, 7);
    assert!(transcript.has_attachment(&first_ids[1]));
    assert!(!transcript.has_attachment(&new_uid()));
    assert_eq!(
      history_json(&transcript),
      serde_json::json!([
        {
          "role": "user",
          "content": "<attachment name=\"Pasted 'text'\">\nline one\nline two\n</attachment>\n\n\
            <attachment name=\"Notes.md\">\n# Notes\n</attachment>\n\nsummarize these",
        },
        { "role": "assistant", "content": "summary" },
        { "role": "user", "content": "<attachment name=\"Pasted text\">\njust this\n</attachment>" },
        { "role": "assistant", "content": "ok" },
      ])
    );
  }

  /// The message is stored as sent, and each attachment's text is a span of it rather than a second copy.
  #[test]
  fn a_user_record_stores_its_message_once() {
    let mut skill = attachment("/review", "Check the diff.");
    skill.mime_type = INLINE_SKILL_SNAPSHOT_MIME_TYPE.to_owned();
    let user = user_with("r1", "use /review", vec![attachment("notes", "unique attached words"), skill]);
    let line = record_line(&TranscriptRecord::User(user.clone())).unwrap();
    assert_eq!(line.matches("unique attached words").count(), 1);
    let TranscriptRecord::User(read) = serde_json::from_str::<TranscriptRecord>(&line).unwrap() else {
      panic!("expected a user record");
    };
    assert_eq!(read.model_content(), user.model_content());
    assert!(read.model_content().starts_with("The user selected these skill instructions for this message:"));
    assert_eq!(read.attachments[0].text, "unique attached words");
    assert_eq!(read.attachments[1].text, "Check the diff.");

    let line = record_line(&TranscriptRecord::User(self::user("r2", "q"))).unwrap();
    assert!(!line.contains("attachments"));
    assert!(!line.contains("scopeItemIds"));
  }

  /// The page a message was sent from is named just before its text, kept with the record, and absent from records
  /// made before it was sent, which read as they were.
  #[test]
  fn a_user_record_names_the_page_it_was_sent_from() {
    let page = new_uid();
    let sent_from = SentFrom { item_id: page.clone(), title: "Trip [2026]".to_owned() };
    let user = UserRecord::new(
      "r1".to_owned(),
      10,
      "summarize this".to_owned(),
      vec![attachment("notes", "attached words")],
      settings(),
      Some(sent_from.clone()),
    );
    let line = format!("The user sent this message from the page [Trip \\[2026\\]](infumap://{page}).");
    assert!(
      user.model_content().ends_with(&format!("</attachment>\n\n{line}\n\nsummarize this")),
      "{}",
      user.model_content()
    );
    let stored = record_line(&TranscriptRecord::User(user.clone())).unwrap();
    let TranscriptRecord::User(read) = serde_json::from_str::<TranscriptRecord>(&stored).unwrap() else {
      panic!("expected a user record");
    };
    assert_eq!(read.sent_from, Some(sent_from));
    assert_eq!(read.model_content(), user.model_content());
    assert_eq!(read.attachments[0].text, "attached words");

    let earlier = record_line(&TranscriptRecord::User(self::user("r2", "q"))).unwrap();
    assert!(!earlier.contains("sentFrom"));
    let TranscriptRecord::User(read) = serde_json::from_str::<TranscriptRecord>(&earlier).unwrap() else {
      panic!("expected a user record");
    };
    assert_eq!((read.sent_from.as_ref(), read.model_content()), (None, "q".to_owned()));
  }

  /// A chat is given the pages its messages were sent from, the items the user attached and the pages its write calls
  /// made, in every turn; not text, and not items the server attached from a scope of chosen items.
  #[tokio::test]
  async fn the_chat_is_given_what_the_user_gave_and_what_it_made() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    let (sent_from, dropped, from_scope, made) = (new_uid(), new_uid(), new_uid(), new_uid());
    let mut item = attachment("dropped", "text");
    item.item_id = Some(dropped.clone());
    let mut scope_item = attachment("scope item", "text");
    (scope_item.item_id, scope_item.attached_by_user) = (Some(from_scope.clone()), false);
    let first = UserRecord::new(
      "r1".to_owned(),
      10,
      "q1".to_owned(),
      vec![item, scope_item, attachment("pasted", "text")],
      settings(),
      Some(SentFrom { item_id: sent_from.clone(), title: "Trip".to_owned() }),
    );
    locked.append_user(first).await.unwrap();
    let message = message("tool", "Added 1 item");
    locked
      .append_message(MessageRecord { request_id: "r1".to_owned(), message, made: vec![made.clone()] })
      .await
      .unwrap();
    locked.append_end(end("r1", TurnOutcome::Completed)).await.unwrap();
    locked.append_user(user("r2", "q2")).await.unwrap();
    assert_eq!(locked.transcript().unwrap().granted_ids(), HashSet::from([sent_from, dropped, made]));
  }

  #[tokio::test]
  async fn compact_turns_append_to_older_profiles_without_rewriting_history() {
    for version in [5, 6] {
      let f = Fixture::new();
      let locked = f.create().await;
      let mut header = locked.transcript().unwrap().header.clone();
      drop(locked);
      header.version = version;
      let mut old = record_line(&TranscriptRecord::Header(header)).unwrap();
      let mut first = serde_json::to_value(TranscriptRecord::User(user("r1", "keep this"))).unwrap();
      let settings = &mut first["settings"];
      let id = new_uid();
      let mut profile_config = settings["configuration"].clone();
      if version == 5 {
        for (config, mode) in [(&mut settings["configuration"], "automatic"), (&mut profile_config, "always_ask")] {
          config.as_object_mut().unwrap().remove("privacyMode");
          config["toolApproval"] = Value::from(mode);
        }
      } else {
        profile_config["privacyMode"] = Value::from("unrestricted");
      }
      settings["appliedProfile"] = serde_json::json!({"id":id,"name":"Old","configuration":profile_config});
      old.push_str(&format!("{first}\n"));
      old.push_str(&record_line(&TranscriptRecord::End(end("r1", TurnOutcome::Completed))).unwrap());
      fs::write(f.path(), &old).await.unwrap();

      let mut locked = f.lock().await;
      let settings = &locked.transcript().unwrap().turns[0].user.settings;
      assert_eq!(settings.configuration.privacy_mode, crate::query_configuration::PrivacyMode::Guarded);
      let mut next = user("r2", "next");
      next.settings.applied_profile = settings.applied_profile.clone();
      next.settings.configuration.privacy_mode = crate::query_configuration::PrivacyMode::Private;
      locked.append_user(next).await.unwrap();
      let bytes = locked.bytes().await.unwrap();
      let appended: Value = serde_json::from_slice(bytes.strip_prefix(old.as_bytes()).unwrap()).unwrap();
      assert_eq!(appended["settings"]["appliedProfile"], serde_json::json!({"id":id,"name":"Old"}));
      assert_eq!(appended["settings"]["configuration"]["privacyMode"], "private");
      let saved = f.read().await.unwrap();
      assert_eq!(saved.turns.len(), 2);
      assert_eq!(
        saved.turns[1].user.settings.configuration.privacy_mode,
        crate::query_configuration::PrivacyMode::Private
      );
    }
  }

  #[test]
  fn an_earlier_format_is_refused() {
    let header = format!(r#"{{"type":"header","version":4,"queryItemId":"{}","createdAt":1}}"#, new_uid());
    let error = parse_transcript(format!("{header}\n").as_bytes()).err().unwrap();
    assert!(error.message().contains("transcript format 4"), "{}", error.message());
  }

  #[tokio::test]
  async fn incomplete_last_line_is_ignored_then_truncated() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    locked.append_user(user("r1", "first")).await.unwrap();
    drop(locked);
    let complete = file_len(&f.path()).await;
    append_raw(&f.path(), b"{\"type\":\"end\",\"requestId\":\"r1\",\"outc");

    let transcript = f.read().await.unwrap();
    assert_eq!(transcript.revision(), 1);
    assert!(transcript.turns[0].end.is_none());

    let mut locked = f.lock().await;
    assert_eq!(file_len(&f.path()).await, complete);
    finish_turn(&mut locked, "r1", TurnOutcome::Completed, vec![message("assistant", "answer")]).await;
    drop(locked);
    let transcript = f.read().await.unwrap();
    assert_eq!(transcript.turn_status(0, false), TurnStatus::Completed);
  }

  #[tokio::test]
  async fn malformed_record_before_last_line_is_an_error() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    locked.append_user(user("r1", "first")).await.unwrap();
    drop(locked);
    append_raw(&f.path(), b"not json\n");
    assert!(read_transcript(f.data_dir(), &f.user_id, &f.query_item_id).await.is_err());
    assert!(try_lock_transcript(f.data_dir(), &f.user_id, &f.query_item_id).await.is_err());
  }

  #[tokio::test]
  async fn turn_without_end_is_running_or_interrupted() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    locked.append_user(user("r1", "first")).await.unwrap();
    assert!(chat_is_locked(&f.user_id, &f.query_item_id));
    assert_eq!(locked.transcript().unwrap().turn_status(0, true), TurnStatus::Running);
    drop(locked);
    assert!(!chat_is_locked(&f.user_id, &f.query_item_id));

    let mut locked = f.lock().await;
    assert_eq!(locked.transcript().unwrap().turn_status(0, false), TurnStatus::Interrupted);
    locked.append_user(user("r2", "second")).await.unwrap();
    finish_turn(&mut locked, "r2", TurnOutcome::Completed, vec![message("assistant", "answer two")]).await;
    drop(locked);

    let transcript = f.read().await.unwrap();
    assert_eq!(transcript.turn_status(0, true), TurnStatus::Interrupted);
    assert_eq!(transcript.revision(), 2);
    assert_eq!(
      history_json(&transcript),
      serde_json::json!([{ "role": "user", "content": "second" }, { "role": "assistant", "content": "answer two" }])
    );
  }

  #[tokio::test]
  async fn second_lock_is_rejected() {
    let f = Fixture::new();
    let locked = f.lock().await;
    assert!(try_lock_transcript(f.data_dir(), &f.user_id, &f.query_item_id).await.unwrap().is_none());
    let other = new_uid();
    assert!(try_lock_transcript(f.data_dir(), &f.user_id, &other).await.unwrap().is_some());
    drop(locked);
    assert!(try_lock_transcript(f.data_dir(), &f.user_id, &f.query_item_id).await.unwrap().is_some());
  }

  #[tokio::test]
  async fn turn_must_end_the_last_turn() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    assert!(locked.append_end(end("r1", TurnOutcome::Completed)).await.is_err());
    locked.append_user(user("r1", "first")).await.unwrap();
    let len = file_len(&f.path()).await;
    assert!(locked.append_end(end("other", TurnOutcome::Completed)).await.is_err());
    assert!(locked.append_request(request("other", 1, 2)).await.is_err());
    assert_eq!(file_len(&f.path()).await, len);
    locked.append_end(end("r1", TurnOutcome::Completed)).await.unwrap();
    assert!(locked.append_end(end("r1", TurnOutcome::Completed)).await.is_err());
    assert!(locked.append_request(request("r1", 1, 2)).await.is_err(), "nothing is added to an ended turn");
    drop(locked);
    assert_eq!(f.read().await.unwrap().revision(), 1);
  }

  #[tokio::test]
  async fn create_and_remove() {
    let f = Fixture::new();
    let mut locked = f.lock().await;
    assert!(locked.append_user(user("r1", "first")).await.is_err());
    drop(locked);
    let mut locked = f.create().await;
    let header = TranscriptHeader {
      version: TRANSCRIPT_FORMAT_VERSION,
      revision_base: None,
      query_item_id: f.query_item_id.clone(),
      created_at: 2,
      server_version: "test".to_owned(),
      setup: None,
    };
    assert!(locked.create(header).await.is_err());
    // A running turn holds the lock, so its transcript is kept.
    assert!(!remove_transcript_unless_locked(f.data_dir(), &f.user_id, &f.query_item_id).await.unwrap());
    assert!(f.read().await.is_some());
    drop(locked);
    assert!(remove_transcript_unless_locked(f.data_dir(), &f.user_id, &f.query_item_id).await.unwrap());
    assert!(f.read().await.is_none());
    assert!(remove_transcript_unless_locked(f.data_dir(), &f.user_id, &f.query_item_id).await.unwrap());
  }

  #[tokio::test]
  async fn orphan_transcripts_are_removed() {
    let f = Fixture::new();
    drop(f.create().await);
    let orphan_id = new_uid();
    let mut locked = try_lock_transcript(f.data_dir(), &f.user_id, &orphan_id).await.unwrap().unwrap();
    let header = TranscriptHeader {
      version: TRANSCRIPT_FORMAT_VERSION,
      revision_base: None,
      query_item_id: orphan_id.clone(),
      created_at: 1,
      server_version: "test".to_owned(),
      setup: None,
    };
    locked.create(header).await.unwrap();
    drop(locked);
    let chats_dir = f.path().parent().unwrap().to_path_buf();
    fs::write(chats_dir.join(".artifact-x.tmp"), b"partial").await.unwrap();
    fs::write(chats_dir.join("notes.txt"), b"unrelated").await.unwrap();

    let live = f.query_item_id.clone();
    let removed = remove_orphan_transcripts(f.data_dir(), &f.user_id, |id| *id == live).await.unwrap();
    assert_eq!(removed, 1);
    assert!(f.read().await.is_some());
    assert!(read_transcript(f.data_dir(), &f.user_id, &orphan_id).await.unwrap().is_none());
    assert!(!chats_dir.join(".artifact-x.tmp").exists());
    assert!(chats_dir.join("notes.txt").exists());
    assert_eq!(remove_orphan_transcripts(f.data_dir(), &new_uid(), |_| false).await.unwrap(), 0);
  }

  #[tokio::test]
  async fn copy_has_the_turns_under_a_new_header() {
    let f = Fixture::new();
    let mut locked = f.create().await;
    locked.append_user(user("r1", "first")).await.unwrap();
    finish_turn(&mut locked, "r1", TurnOutcome::Completed, vec![message("assistant", "answer one")]).await;
    locked.append_user(user("r2", "second")).await.unwrap();
    finish_turn(&mut locked, "r2", TurnOutcome::Cancelled, vec![]).await;
    drop(locked);
    let source = f.read().await.unwrap();

    let copy_id = new_uid();
    let mut copy = try_lock_transcript(f.data_dir(), &f.user_id, &copy_id).await.unwrap().unwrap();
    let header = TranscriptHeader {
      version: TRANSCRIPT_FORMAT_VERSION,
      revision_base: None,
      query_item_id: copy_id.clone(),
      created_at: 5,
      server_version: "test".to_owned(),
      setup: None,
    };
    copy.create_copy(header.clone(), &source).await.unwrap();
    assert!(copy.create_copy(header, &source).await.is_err());
    copy.append_user(user("r3", "third")).await.unwrap();
    drop(copy);

    let copied = read_transcript(f.data_dir(), &f.user_id, &copy_id).await.unwrap().unwrap();
    assert_eq!(copied.header.query_item_id, copy_id);
    assert_eq!(copied.revision(), 3);
    assert_eq!(copied.turn_status(1, false), TurnStatus::Cancelled);
    assert_eq!(history_json(&copied), history_json(&source));
  }

  #[test]
  fn path_requires_uids() {
    let user_id = new_uid();
    assert!(transcript_path("/data", &user_id, &"../escape".to_owned()).is_err());
    assert!(transcript_path("/data", &"x".to_owned(), &new_uid()).is_err());
    let path = transcript_path("/data", &user_id, &user_id).unwrap();
    assert_eq!(path, PathBuf::from(format!("/data/user_{}/chats/{}.chat", user_id, user_id)));
  }
}

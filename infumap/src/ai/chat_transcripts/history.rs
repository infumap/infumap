// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Model messages reconstructed from the exact content recorded for each turn.
use super::{ResponseRecord, Transcript, TranscriptTurn, TurnEntry};
use crate::ai::inference::{OpenAiChatCompletionRequest, OpenAiChatMessage, OpenAiToolCall, messages_for_adapter};
use infusdk::util::infu::InfuResult;
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ChatHistoryMessage {
  pub(crate) role: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) content: Option<String>,
  #[serde(rename = "reasoningContent", default, skip_serializing_if = "Option::is_none")]
  pub(crate) reasoning_content: Option<String>,
  #[serde(rename = "toolCallId", default, skip_serializing_if = "Option::is_none")]
  pub(crate) tool_call_id: Option<String>,
  #[serde(rename = "toolCalls", default, skip_serializing_if = "Option::is_none")]
  pub(crate) tool_calls: Option<Vec<OpenAiToolCall>>,
}

impl ChatHistoryMessage {
  pub(crate) fn from_wire(message: &OpenAiChatMessage) -> Self {
    Self {
      role: message.role.clone(),
      content: message.content.clone(),
      reasoning_content: message.reasoning_content.clone().filter(|text| !text.is_empty()),
      tool_call_id: message.tool_call_id.clone().filter(|text| !text.is_empty()),
      tool_calls: message.tool_calls.clone().filter(|tool_calls| !tool_calls.is_empty()),
    }
  }

  pub(crate) fn into_wire(&self, role: &str) -> OpenAiChatMessage {
    OpenAiChatMessage {
      role: role.to_owned(),
      content: self.content.clone(),
      reasoning_content: if role == "assistant" {
        self.reasoning_content.clone().filter(|text| !text.is_empty())
      } else {
        None
      },
      tool_call_id: if role == "tool" { self.tool_call_id.clone().filter(|text| !text.is_empty()) } else { None },
      tool_calls: if role == "assistant" {
        self.tool_calls.clone().filter(|tool_calls| !tool_calls.is_empty())
      } else {
        None
      },
    }
  }
}

impl ResponseRecord {
  /// A correction can refer to something already on screen. Include just that text
  /// and mark the cutoff, even when the provider hadn't produced any visible words.
  pub(crate) fn interrupted_reply(&self) -> OpenAiChatMessage {
    let mut text = self.message.as_ref().and_then(|m| m.content.clone()).unwrap_or_default();
    if !text.is_empty() {
      text.push_str("\n\n");
    }
    text.push_str("[Response interrupted by the user.]");
    OpenAiChatMessage::text("assistant", text)
  }
}

impl TranscriptTurn {
  /// During title generation there is no model round to interrupt. Keep these
  /// corrections with the first prompt for templates requiring alternating roles.
  pub(crate) fn user_message(&self) -> ChatHistoryMessage {
    let mut text = self.user.model_content();
    for entry in &self.entries {
      let Some(steer) = entry.steer() else { break };
      text.push_str("\n\n");
      text.push_str(steer);
    }
    ChatHistoryMessage {
      role: "user".to_owned(),
      content: Some(text),
      reasoning_content: None,
      tool_call_id: None,
      tool_calls: None,
    }
  }

  pub(crate) fn steers(&self) -> Vec<String> {
    self.entries.iter().filter_map(TurnEntry::steer).map(str::to_owned).collect()
  }

  /// The messages the turn added after its user message, as later requests in it send them.
  pub(crate) fn added_messages(&self) -> Vec<ChatHistoryMessage> {
    self
      .entries
      .iter()
      .enumerate()
      .skip_while(|(_, entry)| entry.steer().is_some())
      .filter_map(|(index, entry)| match entry {
        TurnEntry::Response(response) if !response.partial => response.message.clone(),
        TurnEntry::Response(response) if self.entries.get(index + 1).and_then(TurnEntry::steer).is_some() => {
          Some(ChatHistoryMessage::from_wire(&response.interrupted_reply()))
        }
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
      if reply.role == "user" {
        keep += 1;
        continue;
      }
      if reply.role == "assistant"
        && reply.tool_calls.is_none()
        && messages.get(keep + 1).is_some_and(|m| m.role == "user")
      {
        keep += 2;
        continue;
      }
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
}

impl TurnEntry {
  fn steer(&self) -> Option<&str> {
    match self {
      Self::Message(record, _) if record.message.role == "user" => record.message.content.as_deref(),
      _ => None,
    }
  }
}

impl Transcript {
  /// A trailing error is recovered on the next send. Once a follow-up exists, use what it recorded.
  pub(crate) fn in_history(&self, index: usize) -> bool {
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
        messages.push(turn.user_message());
        messages.extend(if turn.failed() { turn.recovered_messages() } else { turn.added_messages() });
      }
    }
    messages
  }

  pub(crate) fn history(&self) -> Vec<ChatHistoryMessage> {
    self.history_before(self.turns.len())
  }

  /// After appending the new user record, include its original content exactly
  /// once. The open turn itself is not yet part of the completed history.
  pub(crate) fn history_for_open_turn(&self) -> Vec<ChatHistoryMessage> {
    let mut messages = self.history();
    if let Some(turn) = self.turns.last().filter(|turn| turn.end.is_none()) {
      messages.push(turn.user_message());
    }
    messages
  }

  /// Rebuild the original request without consulting current provider settings.
  #[cfg_attr(not(test), allow(dead_code))]
  pub(crate) fn rebuild_request(&self, request_id: &str, number: usize) -> InfuResult<OpenAiChatCompletionRequest> {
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
    let setup = self.setup_after(index + 1).ok_or("Missing chat setup.")?;
    let mut messages = vec![OpenAiChatMessage::text("system", setup.system_prompt.clone())];
    let mut history = self.history_before(index);
    history.push(turn.user_message());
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
  pub(crate) fn has_item_in_history(&self, item_id: &str) -> bool {
    self
      .turns
      .iter()
      .enumerate()
      .filter(|(index, _)| self.in_history(*index))
      .any(|(_, turn)| turn.user.attachments.iter().any(|attachment| attachment.item_id.as_deref() == Some(item_id)))
  }
}

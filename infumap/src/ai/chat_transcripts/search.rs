// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Search indexes visible questions and completed answers, even when a historical
//! record cannot be replayed. Keep tool output, attachments and reasoning out of the index.
use super::{ChatFile, ChatSource, TurnOutcome, active_query};
use crate::ai::artifact_io::sha256;
use crate::storage::db::Db;
use crate::storage::object::ObjectStore;
use infusdk::item::Item;
use infusdk::util::infu::InfuResult;
use serde::Deserialize;
use tokio::sync::Mutex;

pub(crate) struct SearchConversation {
  pub text: String,
  pub fingerprint: String,
}

pub(crate) async fn read_for_search(
  db: &Mutex<Db>,
  store: &ObjectStore,
  item: &Item,
) -> InfuResult<SearchConversation> {
  let bytes = search_bytes(db, store, item).await?;
  Ok(SearchConversation { text: visible_text(&bytes, &item.id)?, fingerprint: sha256(&bytes) })
}

/// Other query items (for example a search box on a page) have no chat content.
/// Always authorize the current item again before reading a background worker's snapshot.
async fn search_bytes(db: &Mutex<Db>, store: &ObjectStore, item: &Item) -> InfuResult<Vec<u8>> {
  if !active_query(&*db.lock().await, item) {
    return Ok(vec![]);
  }
  let Some(source) = ChatSource::find(db, &item.owner_id, &item.id).await? else { return Ok(vec![]) };
  let file = ChatFile::from_source(db, store, &item.owner_id, &item.id, source)?;
  if file.version() != item.object_version_id {
    return Err("Chat changed during search processing.".into());
  }
  Ok(file.read_bytes().await?.unwrap_or_default())
}

// Deserialize only the fields search needs. In particular, old settings and large
// attachment bodies need neither validation nor allocation to index a question.
#[derive(Deserialize)]
struct SearchRecord {
  #[serde(rename = "type")]
  kind: String,
  text: Option<String>,
  message: Option<Reply>,
  #[serde(default)]
  partial: bool,
  outcome: Option<TurnOutcome>,
}

#[derive(Deserialize)]
struct Reply {
  role: String,
  content: Option<String>,
}

fn visible_text(bytes: &[u8], item_id: &str) -> InfuResult<String> {
  let text = std::str::from_utf8(bytes).map_err(|e| format!("Chat '{}' is not valid UTF-8: {}", item_id, e))?;
  let mut conversation = String::new();
  let mut answer = None;
  for line in text.lines() {
    let Ok(record) = serde_json::from_str::<SearchRecord>(line) else { continue };
    let part = match record.kind.as_str() {
      "user" => {
        answer = None;
        record.text
      }
      "message" => record.message.filter(|message| message.role == "user").and_then(|message| message.content),
      "response" if !record.partial => {
        answer = record.message.filter(|reply| reply.role == "assistant").and_then(|reply| reply.content);
        None
      }
      "end" if record.outcome == Some(TurnOutcome::Completed) => answer.take(),
      _ => None,
    };
    if let Some(part) = part.as_deref().map(str::trim).filter(|part| !part.is_empty()) {
      if !conversation.is_empty() {
        conversation.push_str("\n\n");
      }
      conversation.push_str(part);
    }
  }
  Ok(conversation)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  /// Attachment text is not indexed: the answer usually says what an attachment was about, and copying an attachment
  /// out of the chat makes it a searchable text item.
  fn visible_text_is_the_questions_and_completed_answers() {
    let transcript = [
      r#"{"type":"header","version":5,"queryItemId":"q","createdAt":1}"#,
      r#"{"type":"user","requestId":"r1","startedAt":1,"text":"How do lifetimes work?","content":"<attachment name=\"Notes\">\nattached text\n</attachment>\n\nHow do lifetimes work?","attachments":[{"id":"a","title":"Notes","mimeType":"text/plain","start":27,"end":40}],"settings":{"mode":"chat"}}"#,
      r#"{"type":"request","requestId":"r1","number":1,"provider":"p","messages":2,"tools":true,"params":{},"startedAt":1}"#,
      r#"{"type":"response","requestId":"r1","number":1,"endedAt":1,"message":{"role":"assistant","content":"calling","toolCalls":[]}}"#,
      r#"{"type":"message","requestId":"r1","message":{"role":"tool","content":"fetched page text"}}"#,
      r#"{"type":"message","requestId":"r1","message":{"role":"user","content":"Keep it short."}}"#,
      r#"{"type":"request","requestId":"r1","number":2,"provider":"p","messages":4,"tools":true,"params":{},"startedAt":1}"#,
      r#"{"type":"response","requestId":"r1","number":2,"endedAt":2,"message":{"role":"assistant","content":"They bound borrows.","reasoningContent":"hidden"}}"#,
      r#"{"type":"end","requestId":"r1","endedAt":2,"outcome":"completed"}"#,
      r#"{"type":"user","requestId":"r2","startedAt":3,"text":"And traits?","content":"And traits?","settings":{"mode":"chat"}}"#,
      r#"{"type":"response","requestId":"r2","number":1,"endedAt":4,"message":{"role":"assistant","content":"partial"},"partial":true}"#,
      r#"{"type":"end","requestId":"r2","endedAt":4,"outcome":"cancelled"}"#,
      "not json",
      r#"{"type":"user","requestId":"r3","startedAt":5,"text":"Interrupted question""#,
    ]
    .join("\n");
    let text = visible_text(transcript.as_bytes(), "item").unwrap();
    assert_eq!(text, "How do lifetimes work?\n\nKeep it short.\n\nThey bound borrows.\n\nAnd traits?");
    assert!(visible_text(b"", "item").unwrap().is_empty());
    assert!(visible_text(&[0xff, 0xfe, 0x00], "item").is_err());
  }
}

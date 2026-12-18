// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Keep grants outside the transcript. A shared, imported or continued chat must
//! never supply a permission, even if it contains identical user messages.

use super::*;
use crate::ai::artifact_io::atomic_write;
use crate::query_configuration::validate_text;
use infusdk::item::work::WorkTopics;

#[derive(Serialize, Deserialize)]
struct Topic {
  id: Uid,
  topic: String,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
enum Operation {
  List,
  Grant { topic: String },
  Revoke { id: Uid },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
  query_item_id: Uid,
  #[serde(flatten)]
  operation: Operation,
}

async fn read_topics(dir: &str, user: &Uid, chat: &Uid) -> InfuResult<Vec<Topic>> {
  let path = transcript::transcript_path(dir, user, chat)?.with_extension("topics.json");
  match tokio::fs::read(path).await {
    Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
    Err(error) => Err(error.into()),
  }
}

pub(in super::super) async fn handle_chat_topics(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session.as_ref().ok_or("Session is required to manage chat permissions.")?;
  let Request { query_item_id: chat, operation } = serde_json::from_str(json_data)?;
  let user = &session.user_id;
  // Serialize edits across tabs independently of the transcript lock. The latter
  // stays held while a turn waits for the user to respond to an approval prompt.
  let _guard = query_entry_lock(user).await.lock_owned().await;
  let dir = live_chat_data_dir(db, session, &chat).await?;
  let mut topics = read_topics(&dir, user, &chat).await?;
  match operation {
    Operation::List => return Ok(Some(serde_json::to_string(&topics)?)),
    Operation::Grant { topic } => {
      let topic = topic.trim();
      validate_text(topic, "topic (up to 128 bytes on one line)", 128)?;
      if !topics.iter().any(|t| t.topic.eq_ignore_ascii_case(topic)) {
        if topics.len() >= 8 {
          return Err("Revoke a topic before adding another. Each chat can have up to eight.".into());
        }
        topics.push(Topic { id: new_uid(), topic: topic.to_owned() });
      }
    }
    Operation::Revoke { id } => topics.retain(|t| t.id != id),
  }
  let path = transcript::transcript_path(&dir, user, &chat)?.with_extension("topics.json");
  let result = serde_json::to_string(&topics)?;
  atomic_write(&path, result.as_bytes()).await?;
  Ok(Some(result))
}

/// A job can use only grants that still exist and were active when it was queued.
/// Revoking and later adding the same topic creates a different permission.
pub(super) async fn queued_topics(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user: &Uid,
  chat: Option<&Uid>,
) -> InfuResult<Option<WorkTopics>> {
  let Some(chat) = chat else { return Ok(None) };
  let dir = db.lock().await.item.data_dir().to_owned();
  let topics = read_topics(&dir, user, chat).await?;
  Ok((!topics.is_empty()).then(|| WorkTopics { chat: chat.clone(), ids: topics.into_iter().map(|t| t.id).collect() }))
}

pub(in super::super) async fn review_choices(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user: &Uid,
  chat: Option<&Uid>,
  queued: Option<&[Uid]>,
) -> InfuResult<inference::ReviewChoices> {
  let (privacy_preferences, dir) = {
    let db = db.lock().await;
    let owner = db.user.get(user).ok_or("Account not found.")?;
    let prefs = owner.query_profiles.as_ref().map(|p| p.preferences.privacy_preferences.clone()).unwrap_or_default();
    (prefs, db.item.data_dir().to_owned())
  };
  let authorized_topics = match chat {
    None => vec![],
    Some(id) => read_topics(&dir, user, id)
      .await?
      .into_iter()
      .filter(|topic| queued.is_none_or(|ids| ids.contains(&topic.id)))
      .map(|t| t.topic)
      .collect(),
  };
  Ok(inference::ReviewChoices { privacy_preferences, authorized_topics })
}

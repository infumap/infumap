// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Resolve the topic permissions a caller may use for external requests.
use super::*;
use crate::ai::chat_transcripts as transcript;
use infusdk::item::work::WorkTopics;
use serde::Serialize;

#[derive(Serialize, Deserialize)]
pub(in super::super) struct Topic {
  pub id: Uid,
  pub topic: String,
}

pub(in super::super) async fn read_topics(dir: &str, user: &Uid, chat: &Uid) -> InfuResult<Vec<Topic>> {
  let path = transcript::transcript_path(dir, user, chat)?.with_extension("topics.json");
  match tokio::fs::read(path).await {
    Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
    Err(error) => Err(error.into()),
  }
}

/// A job can use only grants that still exist and were active when it was queued.
/// Revoking and later adding the same topic creates a different permission.
pub(in super::super) async fn queued_topics(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user: &Uid,
  chat: Option<&Uid>,
) -> InfuResult<Option<WorkTopics>> {
  let Some(chat) = chat else { return Ok(None) };
  let dir = db.lock().await.item.data_dir().to_owned();
  let topics = read_topics(&dir, user, chat).await?;
  Ok((!topics.is_empty()).then(|| WorkTopics { chat: chat.clone(), ids: topics.into_iter().map(|t| t.id).collect() }))
}

pub(in super::super) async fn authorized_topics(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user: &Uid,
  chat: Option<&Uid>,
  queued: Option<&[Uid]>,
) -> InfuResult<Vec<String>> {
  let dir = {
    let db = db.lock().await;
    db.user.get(user).ok_or("Account not found.")?;
    db.item.data_dir().to_owned()
  };
  let Some(chat) = chat else { return Ok(Vec::new()) };
  Ok(
    read_topics(&dir, user, chat)
      .await?
      .into_iter()
      .filter(|topic| queued.is_none_or(|ids| ids.contains(&topic.id)))
      .map(|t| t.topic)
      .collect(),
  )
}

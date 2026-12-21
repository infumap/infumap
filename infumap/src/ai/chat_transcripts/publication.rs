// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Starting a conversation publishes the previous one. Further messages in older chats
//! share a daily upload. Empty query items have no effect on the selection.

use super::{CopyState, authorized_query, publish_chat, transcript_path};
use crate::ai::artifact_io::atomic_write;
use crate::storage::db::Db;
use crate::storage::object::ObjectStore;
use crate::util::fs::expand_tilde;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::fs;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Mutex;

const SWEEP_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum StorageStatus {
  Local,
  Deferred,
  Pending,
  Failed,
  Published,
}

#[derive(Serialize)]
pub(crate) struct StorageInfo {
  status: StorageStatus,
  daily: bool,
}

pub(crate) struct ChatPublications {
  store: Arc<ObjectStore>,
  newest: HashMap<Uid, Uid>,
  // Only deferred, pending and failed chats need an entry. Successful uploads are in the item log.
  status: HashMap<Uid, StorageStatus>,
}

fn newest_path(data_dir: &str, owner: &Uid) -> InfuResult<PathBuf> {
  Ok(expand_tilde(data_dir).ok_or("Could not interpret path.")?.join(format!("user_{owner}/chats/newest")))
}

// Before the first post-upgrade chat, only the transcript knows its creation time. Ignore a
// header left before the first user record, but count a conversation whose turns were deleted.
async fn existing_created_at(data_dir: &str, owner: &Uid, id: &Uid) -> InfuResult<Option<i64>> {
  #[derive(Deserialize)]
  #[serde(rename_all = "camelCase")]
  struct Header {
    query_item_id: Uid,
    created_at: i64,
    revision_base: Option<usize>,
  }
  let file = match fs::File::open(transcript_path(data_dir, owner, id)?).await {
    Ok(file) => file,
    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
    Err(e) => return Err(e.into()),
  };
  let mut reader = BufReader::new(file);
  let mut line = String::new();
  reader.read_line(&mut line).await?;
  let header: Header = serde_json::from_str(&line)?;
  if header.query_item_id != *id || (header.revision_base.unwrap_or(0) == 0 && reader.fill_buf().await?.is_empty()) {
    return Ok(None);
  }
  Ok(Some(header.created_at))
}

async fn newest_at_startup(db: &Db, owner: &Uid) -> InfuResult<Option<Uid>> {
  let dir = db.item.data_dir();
  match fs::read_to_string(newest_path(dir, owner)?).await {
    Ok(id) if id.is_empty() => return Ok(None),
    Ok(id) if is_uid(&id) => return Ok(Some(id)),
    Ok(_) => log::warn!("Invalid newest chat id for '{owner}'. Checking the local transcripts."),
    Err(e) if e.kind() == ErrorKind::NotFound => {}
    Err(e) => return Err(e.into()),
  }
  let mut latest = None;
  for item in db.item.user_items(owner) {
    if !super::active_query(db, item) {
      continue;
    }
    match existing_created_at(dir, owner, &item.id).await {
      Ok(Some(created_at)) => latest = latest.max(Some((created_at, item.id.clone()))),
      Ok(None) => {}
      Err(e) => log::warn!("Could not read creation time of chat '{}': {e}", item.id),
    }
  }
  let Some((_, id)) = latest else { return Ok(None) };
  // Only infer the selection for legacy, unmarked transcripts. A pending first upload
  // predating the newest file must still be retried.
  if fs::try_exists(transcript_path(dir, owner, &id)?.with_extension("storage.json")).await? {
    return Ok(None);
  }
  Ok(Some(id))
}

pub(crate) async fn start(db: &Arc<Mutex<Db>>, store: Arc<ObjectStore>, markers: Vec<(Uid, Uid)>) -> InfuResult<()> {
  let mut guard = db.lock().await;
  let mut state = ChatPublications { store: store.clone(), newest: HashMap::new(), status: HashMap::new() };
  for owner in guard.user.all_user_ids() {
    if let Some(id) = newest_at_startup(&guard, &owner).await? {
      state.newest.insert(owner, id);
    }
  }
  let mut retries = vec![];
  for (owner, id) in markers {
    let path = transcript_path(guard.item.data_dir(), &owner, &id)?;
    match CopyState::read(&path).await {
      Ok(Some(marker)) if marker.dirty => {
        if state.newest.get(&owner) == Some(&id) || authorized_query(&guard, &owner, &id).is_err() {
          state.status.insert(id, StorageStatus::Deferred);
        } else {
          state.status.insert(id.clone(), StorageStatus::Pending);
          retries.push((owner, id));
        }
      }
      Err(e) => {
        log::warn!("Could not inspect chat storage for '{id}': {e}");
        state.status.insert(id, StorageStatus::Failed);
      }
      _ => {}
    }
  }
  guard.chat_publications = Some(state);
  let server = Arc::downgrade(db);
  let db = db.clone();
  tokio::spawn(async move {
    for (owner, id) in retries {
      upload(&db, &store, &owner, &id).await;
    }
  });
  tokio::spawn(async move {
    loop {
      tokio::time::sleep(SWEEP_INTERVAL).await;
      let Some(db) = server.upgrade() else { return };
      sweep(&db).await;
    }
  });
  Ok(())
}

/// Only inspect chats with outstanding work. Recheck placement because they can move
/// to the trash and back without any change to the transcript.
pub(crate) async fn sweep(db: &Arc<Mutex<Db>>) {
  let mut guard = db.lock().await;
  let Some(state) = &guard.chat_publications else { return };
  let mut due = Vec::new();
  for (id, status) in &state.status {
    if !matches!(status, StorageStatus::Deferred | StorageStatus::Failed) {
      continue;
    }
    let Ok(item) = guard.item.get(id) else { continue };
    if state.newest.get(&item.owner_id) != Some(id) && super::active_query(&guard, item) {
      due.push((item.owner_id.clone(), id.clone()));
    }
  }
  let Some(state) = &mut guard.chat_publications else { return };
  for (owner, id) in due {
    state.queue(db, &owner, &id);
  }
}

pub(crate) fn status(db: &Db, owner: &Uid, id: &Uid) -> InfuResult<StorageInfo> {
  let item = authorized_query(db, owner, id)?;
  let fallback = if item.object_version_id.is_some() { StorageStatus::Published } else { StorageStatus::Local };
  let state = db.chat_publications.as_ref();
  let status = state.and_then(|s| s.status.get(id)).copied().unwrap_or(fallback);
  let daily = status == StorageStatus::Deferred && state.and_then(|s| s.newest.get(owner)) != Some(id);
  Ok(StorageInfo { status, daily })
}

async fn upload(db: &Mutex<Db>, store: &ObjectStore, owner: &Uid, id: &Uid) {
  if let Err(e) = publish_chat(db, store, owner, id, true).await {
    log::warn!("Could not publish chat '{id}': {e}");
  }
}

impl ChatPublications {
  pub(super) fn finished(&mut self, id: &Uid, success: bool) {
    if self.status.remove(id) == Some(StorageStatus::Pending) && !success {
      self.status.insert(id.clone(), StorageStatus::Failed);
    }
  }

  fn queue(&mut self, db: &Arc<Mutex<Db>>, owner: &Uid, id: &Uid) {
    if self.status.insert(id.clone(), StorageStatus::Pending) == Some(StorageStatus::Pending) {
      return;
    }
    // A turn owns the chat lock until after its final record, including cancellation and errors.
    // Queueing here covers all those exits without publishing any streaming records separately.
    let (db, store, owner, id) = (db.clone(), self.store.clone(), owner.clone(), id.clone());
    tokio::spawn(async move { upload(&db, &store, &owner, &id).await });
  }
}

pub(crate) enum Edit {
  Message { first: bool },
  DeleteTurns,
}

/// The user record or deletion is already durable. A storage failure must not turn an
/// accepted message into a failed submission, which could cause a duplicate on retry.
pub(crate) async fn edited(db: &Arc<Mutex<Db>>, owner: &Uid, id: &Uid, edit: Edit, marked: bool) {
  if !marked && matches!(edit, Edit::DeleteTurns) {
    return;
  }
  let mut guard = db.lock().await;
  let Ok(query) = authorized_query(&guard, owner, id) else { return };
  let local = query.object_version_id.is_none();
  let dir = guard.item.data_dir().to_owned();
  let first = matches!(edit, Edit::Message { first: true });
  let previous = guard.chat_publications.as_ref().and_then(|s| s.newest.get(owner)).cloned();
  let can_publish_previous = first && previous.as_ref().is_some_and(|id| authorized_query(&guard, owner, id).is_ok());
  let Some(state) = &mut guard.chat_publications else { return };
  let record: InfuResult<()> = async {
    if first || (!marked && previous.as_ref() == Some(id)) {
      // Preserve acceptance order even when concurrent messages share a timestamp.
      atomic_write(&newest_path(&dir, owner)?, id.as_bytes()).await?;
    }
    if !marked {
      CopyState { base_version: None, dirty: true }.save(&transcript_path(&dir, owner, id)?).await?;
    }
    Ok(())
  }
  .await;
  if let Err(e) = record {
    log::warn!("Could not record publication state for chat '{id}': {e}");
    state.status.insert(id.clone(), StorageStatus::Failed);
    return;
  }
  if first {
    state.newest.insert(owner.clone(), id.clone());
    if let Some(previous) = previous
      && previous != *id
      && can_publish_previous
      && state.status.get(&previous) == Some(&StorageStatus::Deferred)
    {
      state.queue(db, owner, &previous);
    }
  }
  if matches!(edit, Edit::DeleteTurns) && !local {
    // Replace the recovery copy promptly so a restore won't bring back deleted turns.
    state.queue(db, owner, id);
  } else {
    // A queued upload already waits for this turn. Keep failures visible until retry.
    state.status.entry(id.clone()).or_insert(StorageStatus::Deferred);
  }
}

pub(crate) async fn forget(db: &mut Db, owner: &Uid, id: &Uid) -> InfuResult<()> {
  let Some(state) = &mut db.chat_publications else { return Ok(()) };
  if state.newest.get(owner) == Some(id) {
    // An empty pointer prevents a restart from promoting an older chat after deletion.
    atomic_write(&newest_path(db.item.data_dir(), owner)?, b"").await?;
    state.newest.remove(owner);
  }
  state.status.remove(id);
  Ok(())
}

// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

use super::{chat_lock, publication, transcript_path};
use crate::storage::db::Db;
use crate::util::fs::expand_tilde;
use infusdk::item::{Item, ItemType};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use std::sync::Arc;
use tokio::fs;

/// Both deletion paths hold the database lock. Waiting here would deadlock with an
/// uploader committing its version. Fail before listing objects and let the caller retry.
pub(crate) fn lock_for_deletion(item: &Item) -> InfuResult<Option<tokio::sync::OwnedMutexGuard<()>>> {
  if item.item_type != ItemType::Search {
    return Ok(None);
  }
  let guard = chat_lock(&item.owner_id, &item.id)
    .try_lock_owned()
    .map_err(|_| format!("Chat '{}' is busy. Retry deletion when it finishes.", item.id))?;
  Ok(Some(guard))
}

pub(crate) async fn delete_query_item_transcript(db: &mut Db, item: &Item) -> InfuResult<()> {
  if item.item_type == ItemType::Search {
    publication::forget(db, &item.owner_id, &item.id).await?;
    remove_transcript(db.item.data_dir(), &item.owner_id, &item.id).await?;
  }
  Ok(())
}

/// Removes transcripts whose query item no longer exists, for example after a crash between deleting a chat's query
/// item and its transcript. Runs at startup, after items are loaded and before any chat can run.
pub(crate) async fn remove_orphan_chat_transcripts(db: &Arc<tokio::sync::Mutex<Db>>) -> InfuResult<Vec<(Uid, Uid)>> {
  let db = db.lock().await;
  let data_dir = db.item.data_dir().to_owned();
  let mut markers = Vec::new();
  let user_ids = db.user.all_user_ids().iter().map(|id| (*id).clone()).collect::<Vec<Uid>>();
  for user_id in user_ids {
    let is_live =
      |id: &Uid| db.item.get(id).is_ok_and(|item| item.owner_id == user_id && item.item_type == ItemType::Search);
    let (removed, ids) = remove_orphan_transcripts(&data_dir, &user_id, is_live).await?;
    markers.extend(ids.into_iter().map(|id| (user_id.clone(), id)));
    if removed > 0 {
      log::info!("Removed {} chat transcript(s) without a query item for user '{}'.", removed, user_id);
    }
  }
  Ok(markers)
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
pub(crate) async fn remove_transcript_unless_locked(
  data_dir: &str,
  user_id: &Uid,
  query_item_id: &Uid,
) -> InfuResult<bool> {
  let Ok(_guard) = chat_lock(user_id, query_item_id).try_lock_owned() else {
    return Ok(false);
  };
  remove_transcript(data_dir, user_id, query_item_id).await?;
  Ok(true)
}

/// The caller holds the chat lock through permanent deletion.
async fn remove_transcript(data_dir: &str, user_id: &Uid, query_item_id: &Uid) -> InfuResult<()> {
  let path = transcript_path(data_dir, user_id, query_item_id)?;
  remove_file_if_present(&path.with_extension("topics.json")).await?;
  remove_file_if_present(&path.with_extension("storage.json")).await?;
  remove_file_if_present(&path).await
}

/// Collect live storage markers during the existing startup sweep. The background worker
/// will inspect them for pending uploads without blocking startup on object storage.
pub(super) async fn remove_orphan_transcripts(
  data_dir: &str,
  user_id: &Uid,
  is_live: impl Fn(&Uid) -> bool,
) -> InfuResult<(usize, Vec<Uid>)> {
  let mut dir = expand_tilde(data_dir).ok_or("Could not interpret path.")?;
  dir.push(format!("user_{}", user_id));
  dir.push("chats");
  let mut entries = match fs::read_dir(&dir).await {
    Ok(entries) => entries,
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, vec![])),
    Err(e) => return Err(e.into()),
  };
  let mut removed = 0;
  let mut markers = Vec::new();
  while let Some(entry) = entries.next_entry().await? {
    let name = entry.file_name().to_string_lossy().into_owned();
    if name.starts_with(".artifact-") && name.ends_with(".tmp") {
      remove_file_if_present(&entry.path()).await?;
      continue;
    }
    if let Some(id) =
      name.strip_suffix(".topics.json").or_else(|| name.strip_suffix(".storage.json")).filter(|id| is_uid(id))
    {
      if !is_live(&id.to_owned()) {
        remove_file_if_present(&entry.path()).await?;
      } else if name.ends_with(".storage.json") {
        markers.push(id.to_owned());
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
  Ok((removed, markers))
}

// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Markdown answers use ordinary immutable Text originals. Detach keeps the work item's ID,
//! so it must store a copy under that ID before it can publish the replacement.

use std::collections::BTreeMap;
use std::sync::Arc;

use infusdk::item::ItemType;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use log::warn;
use tokio::sync::{Mutex, MutexGuard};

use super::super::item_ops::item_added;
use super::{detach_refusal, work_answer};
use crate::ai::document_pipeline::dequeue_document_fragment_item_if_active;
use crate::ai::fragment::delete_item_fragment_artifacts;
use crate::ai::fragment::sources::read_local_text_copy;
use crate::ai::search_eligibility::is_in_trash;
use crate::ai::text_extraction::delete_item_text_dir;
use crate::storage::db::Db;
use crate::storage::object::{self, ObjectStore};

pub(super) async fn store(
  db: &Mutex<Db>,
  store: &Arc<ObjectStore>,
  owner: &Uid,
  id: &Uid,
  bytes: &[u8],
) -> InfuResult<()> {
  let key = db.lock().await.user.get(owner).ok_or("Missing work item owner.")?.object_encryption_key.clone();
  object::put(store.clone(), owner, id, bytes, &key).await
}

pub(super) async fn discard(store: &Arc<ObjectStore>, owner: &Uid, id: &Uid) {
  if let Err(e) = object::delete(store.clone(), owner, id).await {
    warn!("Could not remove obsolete Markdown object '{id}': {e}");
  }
}

pub(super) async fn remove(store: &Arc<ObjectStore>, data_dir: &str, owner: &Uid, id: &Uid) {
  dequeue_document_fragment_item_if_active(id);
  if let Err(e) = delete_item_text_dir(data_dir, owner, id).await {
    warn!("Could not remove the local copy of Markdown answer '{id}': {e}");
  }
  if let Err(e) = delete_item_fragment_artifacts(data_dir, owner, id).await {
    warn!("Could not remove fragments of Markdown answer '{id}': {e}");
  }
  discard(store, owner, id).await;
}

fn documents(db: &Db, owner: &Uid, ids: &[Uid]) -> BTreeMap<Uid, Uid> {
  ids
    .iter()
    .filter_map(|id| {
      let work = db.item.get(id).ok()?;
      let answer = work_answer(db, work)?;
      (answer.item_type == ItemType::Text
        && &work.owner_id == owner
        && &answer.owner_id == owner
        && detach_refusal(db, work).is_none())
      .then(|| (id.clone(), answer.id.clone()))
    })
    .collect()
}

/// Keep remote object I/O outside the database lock. Repeating selection rechecks chat
/// permissions and recipe membership, and comparing answer IDs catches concurrent reruns.
pub(in crate::web::routes::command) async fn with_detach<T>(
  db: &Mutex<Db>,
  store: Option<&Arc<ObjectStore>>,
  owner: &Uid,
  select: impl Fn(&Db) -> InfuResult<Vec<Uid>>,
  write: impl AsyncFnOnce(&mut MutexGuard<'_, Db>, Vec<Uid>) -> InfuResult<T>,
) -> InfuResult<T> {
  let mut guard = db.lock().await;
  let ids = select(&guard)?;
  let originals = documents(&guard, owner, &ids);
  if originals.is_empty() {
    return write(&mut guard, ids).await;
  }
  let store = store.ok_or("Markdown answers need an object store to detach.")?;
  let key = guard.user.get(owner).ok_or("Missing work item owner.")?.object_encryption_key.clone();
  let data_dir = guard.item.data_dir().to_owned();
  drop(guard);

  let mut staged = Vec::new();
  let result = async {
    for (id, answer) in &originals {
      let bytes = object::get(store.clone(), owner.clone(), answer.clone(), &key).await?;
      object::put(store.clone(), owner, id, &bytes, &key).await?;
      staged.push((id, answer));
    }
    let mut guard = db.lock().await;
    let current = select(&guard)?;
    if current != ids || documents(&guard, owner, &current) != originals {
      return Err("The selected work items or their Markdown answers changed. Try replacing them again.".into());
    }
    write(&mut guard, current).await
  }
  .await;

  // A bulk operation may have written only some replacements before an error.
  for (id, answer) in staged {
    let replacement = {
      let guard = db.lock().await;
      guard
        .item
        .get(id)
        .ok()
        .filter(|item| item.item_type == ItemType::Text && &item.owner_id == owner)
        .map(|item| (item.clone(), is_in_trash(&guard, item)))
    };
    if let Some((item, trashed)) = replacement {
      let old = infusdk::item::Item { id: answer.clone(), ..item.clone() };
      let bytes = read_local_text_copy(&data_dir, &old).await.unwrap_or_default();
      item_added(&data_dir, &item, bytes.as_deref(), trashed).await;
      remove(store, &data_dir, owner, answer).await;
    } else {
      discard(store, owner, id).await;
    }
  }
  result
}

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

//! Detach result: a work item replaced by its answer as plain items, in the same place. This is paste-as-value: the
//! recipe is gone, the answer stays and can be edited like anything else.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infusdk::item::work::{WorkResult, WorkStatus};
use infusdk::item::{Item, ItemType, NoteFlags, RelationshipToParent, is_composite_item};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::infu::InfuResult;
use infusdk::util::time::unix_now_secs_i64;
use infusdk::util::uid::{Uid, is_uid};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::MutexGuard;

use super::super::{
  add_attachment_snapshot_delta_for_parent, build_child_upsert_delta, flush_container_sync_changes, insert_sync_ack,
  item_to_api_json_map_with_capabilities, maybe_container_id_for_attachment_parent, merge_container_delta,
};
use super::{delete_last_run_log, inheritors};
use crate::ai::title_indexing::enqueue_item_title_index_update;
use crate::storage::db::Db;
use crate::storage::db::container_sync::ContainerSyncDelta;
use crate::storage::db::session::Session;
use crate::util::ordering::new_ordering_within;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DetachRequest {
  id: Uid,
}

/// A note in the work item's place, keeping its id, position and width, so links to it and inputs that read it
/// still find the answer.
fn note_in_place(work_item: &Item, text: &str, now: i64) -> Item {
  let mut note = Item::new_note(
    work_item.parent_id.as_ref().unwrap(),
    work_item.ordering.clone(),
    work_item.spatial_position_gr.clone().unwrap_or(Vector { x: 0, y: 0 }),
    work_item.spatial_width_gr.unwrap_or(8 * GRID_SIZE),
    work_item.relationship_to_parent.clone(),
    text,
    NoteFlags::None,
    None,
  );
  keep_place(&mut note, work_item, now);
  note
}

fn keep_place(item: &mut Item, work_item: &Item, now: i64) {
  item.id = work_item.id.clone();
  item.owner_id = work_item.owner_id.clone();
  item.group_id = work_item.group_id.clone();
  item.pinned_to = work_item.pinned_to.clone();
  item.creation_date = work_item.creation_date;
  item.last_modified_date = now.max(work_item.last_modified_date.saturating_add(1));
}

fn new_note(parent_id: &Uid, owner_id: &Uid, ordering: Vec<u8>, width_gr: i64, text: &str) -> Item {
  let mut note = Item::new_note(
    parent_id,
    ordering,
    Vector { x: 0, y: 0 },
    width_gr,
    RelationshipToParent::Child,
    text,
    NoteFlags::None,
    None,
  );
  note.owner_id = owner_id.clone();
  note
}

/// What the work item becomes: the item in its place, and the new items around it.
struct Detached {
  replacement: Item,
  /// Notes inside the replacement, when it is a composite.
  children: Vec<Item>,
  /// Notes after it, when it was in a composite, which can't hold another composite.
  siblings: Vec<Item>,
}

fn detached(db: &Db, work_item: &Item, result: &WorkResult, now: i64) -> InfuResult<Detached> {
  let entries = match result {
    WorkResult::Text(text) => {
      return Ok(Detached { replacement: note_in_place(work_item, text, now), children: vec![], siblings: vec![] });
    }
    WorkResult::List(entries) => entries,
  };
  let parent_id = work_item.parent_id.as_ref().ok_or("The work item has no parent.")?;
  let width_gr = work_item.spatial_width_gr.unwrap_or(8 * GRID_SIZE);
  let in_composite = work_item.relationship_to_parent == RelationshipToParent::Child
    && db.item.get(parent_id).is_ok_and(|parent| is_composite_item(parent));
  if in_composite {
    // The first entry takes the work item's place, the rest follow it, before whatever came next.
    let next = db
      .item
      .get_children(parent_id)?
      .into_iter()
      .map(|child| child.ordering.clone())
      .filter(|ordering| ordering > &work_item.ordering)
      .min();
    let mut after = work_item.ordering.clone();
    let siblings = entries[1..]
      .iter()
      .map(|entry| {
        after = new_ordering_within(Some(&after), next.as_ref());
        new_note(parent_id, &work_item.owner_id, after.clone(), width_gr, entry)
      })
      .collect();
    return Ok(Detached { replacement: note_in_place(work_item, &entries[0], now), children: vec![], siblings });
  }
  let mut composite = Item::new_composite(
    parent_id,
    work_item.ordering.clone(),
    work_item.spatial_position_gr.clone().unwrap_or(Vector { x: 0, y: 0 }),
    width_gr,
    work_item.relationship_to_parent.clone(),
  );
  keep_place(&mut composite, work_item, now);
  let mut after: Option<Vec<u8>> = None;
  let children = entries
    .iter()
    .map(|entry| {
      let ordering = new_ordering_within(after.as_ref(), None);
      after = Some(ordering.clone());
      new_note(&composite.id, &work_item.owner_id, ordering, width_gr, entry)
    })
    .collect();
  Ok(Detached { replacement: composite, children, siblings: vec![] })
}

/// A refusal the user can act on, sent as data rather than as a failed command, whose message the client never sees.
fn refused(message: &str) -> serde_json::Map<String, Value> {
  let mut response = serde_json::Map::new();
  response.insert("refused".to_owned(), Value::String(message.to_owned()));
  response
}

/// Replaces a work item with its answer: a text answer with a note, a list with a composite of notes, or, inside a
/// composite (which can't hold another), with notes in its place. Returns the item in its place (same id) and the new
/// notes, as `item`, `children` and `siblings`; or, when it can't, why, as `refused`.
pub(in crate::web::routes::command) async fn handle_detach_work_item_result(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to detach a result.")?;
  let request: DetachRequest = serde_json::from_str(json_data)?;
  let mut db = db.lock().await;
  let result = detach(&mut db, &session.user_id, &request.id).await?;
  Ok(Some(serde_json::to_string(&result)?))
}

pub(super) async fn detach(
  db: &mut MutexGuard<'_, Db>,
  user_id: &Uid,
  id: &Uid,
) -> InfuResult<serde_json::Map<String, Value>> {
  let work_item = db
    .item
    .get(id)
    .ok()
    .filter(|item| is_uid(id) && &item.owner_id == user_id && item.item_type == ItemType::Work)
    .ok_or(format!("Work item '{}' was not found.", id))?
    .clone();
  let run = work_item.work.as_ref().and_then(|work| work.run.as_ref());
  // A run in progress would write its answer to an item that is no longer a work item.
  if run.is_some_and(|run| matches!(run.status, WorkStatus::Queued | WorkStatus::Running)) {
    return Ok(refused("It's running. Stop it, or let it finish, first."));
  }
  let Some(result) = run.and_then(|run| run.result.as_ref()) else {
    return Ok(refused("There is no answer to keep."));
  };
  if matches!(result, WorkResult::List(entries) if entries.is_empty()) {
    return Ok(refused("The answer is an empty list."));
  }
  // The recipe is what the work items inheriting from it run. Taking it away would break every one of them.
  let used_by = inheritors(db, user_id, id).len();
  if used_by > 0 {
    return Ok(refused(&format!(
      "{} work item{} inherit{} from this one. Detach their recipes first.",
      used_by,
      if used_by == 1 { "" } else { "s" },
      if used_by == 1 { "s" } else { "" }
    )));
  }
  let now = unix_now_secs_i64()?;
  let detached = detached(db, &work_item, result, now)?;

  db.item.replace_type(&detached.replacement).await?;
  for item in detached.children.iter().chain(detached.siblings.iter()) {
    db.item.add(item.clone()).await?;
  }

  let mut deltas = HashMap::new();
  let parent_id = work_item.parent_id.clone().unwrap();
  match work_item.relationship_to_parent {
    RelationshipToParent::Attachment => {
      if let Some(container_id) = maybe_container_id_for_attachment_parent(db, &parent_id)? {
        let mut delta = Default::default();
        add_attachment_snapshot_delta_for_parent(db, &mut delta, &parent_id)?;
        merge_container_delta(&mut deltas, &container_id, delta);
      }
    }
    _ => {
      for item in std::iter::once(&detached.replacement).chain(detached.siblings.iter()) {
        merge_container_delta(&mut deltas, &parent_id, build_child_upsert_delta(db, item)?);
      }
    }
  }
  // A view that already has the new composite open (none yet, but the client shows its children at once) is told
  // of them like any other children.
  let mut children_delta = ContainerSyncDelta::default();
  for child in &detached.children {
    children_delta.add_child_upsert(item_to_api_json_map_with_capabilities(db, child)?);
  }
  merge_container_delta(&mut deltas, &detached.replacement.id, children_delta);
  let sync_ack = flush_container_sync_changes(db, user_id, deltas, HashSet::new());

  let to_json = |items: &[Item]| -> InfuResult<Value> {
    Ok(Value::Array(
      items
        .iter()
        .map(|item| item_to_api_json_map_with_capabilities(db, item).map(Value::Object))
        .collect::<InfuResult<_>>()?,
    ))
  };
  let mut response = serde_json::Map::new();
  response.insert("item".to_owned(), Value::Object(item_to_api_json_map_with_capabilities(db, &detached.replacement)?));
  response.insert("children".to_owned(), to_json(&detached.children)?);
  response.insert("siblings".to_owned(), to_json(&detached.siblings)?);
  insert_sync_ack(&mut response, sync_ack)?;

  let data_dir = db.item.data_dir().to_owned();
  delete_last_run_log(&data_dir, user_id, &work_item).await;
  for item in std::iter::once(&detached.replacement).chain(detached.children.iter()).chain(detached.siblings.iter()) {
    enqueue_item_title_index_update(user_id, &item.id);
  }
  Ok(response)
}

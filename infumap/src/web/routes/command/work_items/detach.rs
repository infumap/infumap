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

//! Detach: a work item replaced by its answer, in the same place. This is paste-as-value: the recipe is gone, the
//! answer stays and can be edited like anything else.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infusdk::db::kv_store::JsonLogSerializable;
use infusdk::item::work::WorkStatus;
use infusdk::item::{Item, ItemType, RelationshipToParent, is_composite_item, is_x_sizeable_item_type};
use infusdk::util::infu::InfuResult;
use infusdk::util::time::unix_now_secs_i64;
use infusdk::util::uid::{Uid, is_uid};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::MutexGuard;

use super::super::item_ops::write_item_update;
use super::super::{
  add_attachment_snapshot_delta_for_parent, build_child_upsert_delta, build_item_attachment_snapshot,
  flush_container_sync_changes, insert_sync_ack, item_to_api_json_map_with_capabilities,
  maybe_container_id_for_attachment_parent, merge_container_delta,
};
use super::{delete_last_run_log, inheritors, work_answer};
use crate::ai::fragment_indexing::enqueue_item_search_index_removal;
use crate::ai::title_indexing::enqueue_item_title_index_update;
use crate::storage::db::Db;
use crate::storage::db::item_db::item_id_from_infumap_url;
use crate::storage::db::session::Session;
use crate::util::ordering::new_ordering_within;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DetachRequest {
  id: Uid,
}

/// `item`, a copy of the answer or of a note in it, made into what takes the work item's place: its id, parent,
/// position and, for resizable answers, width. Links and inputs still find the answer at the work item's id.
fn in_place(item: &Item, work_item: &Item, now: i64) -> Item {
  let mut item = item.clone();
  item.id = work_item.id.clone();
  item.parent_id = work_item.parent_id.clone();
  item.relationship_to_parent = work_item.relationship_to_parent.clone();
  item.ordering = work_item.ordering.clone();
  item.field = work_item.field.clone();
  item.group_id = work_item.group_id.clone();
  item.pinned_to = work_item.pinned_to.clone();
  item.spatial_position_gr = work_item.spatial_position_gr.clone();
  if is_x_sizeable_item_type(item.item_type) {
    item.spatial_width_gr = work_item.spatial_width_gr.or(item.spatial_width_gr);
  }
  item.creation_date = work_item.creation_date;
  item.last_modified_date = now.max(work_item.last_modified_date.saturating_add(1));
  item
}

/// What the work item becomes: the item in its place, what moves into it, and what goes after it.
struct Detached {
  replacement: Item,
  /// What was in the answer, now in the replacement.
  children: Vec<Item>,
  /// Notes after it, when a composite answer was in a composite, which can't hold another composite.
  siblings: Vec<Item>,
  /// The answer's own item, and in a composite its first note, whose places the replacement takes.
  removed: Vec<Uid>,
}

/// A note appears only once in the backlink index, even when several text ranges link
/// to the same item. Keep the ranges, inline formatting and unrelated URLs intact.
fn retarget(item: &mut Item, removed: &[Uid], replacement_id: &Uid) {
  match item.item_type {
    ItemType::Link if item.link_to.as_ref().is_some_and(|target| removed.contains(target)) => {
      item.link_to = Some(replacement_id.clone());
    }
    ItemType::Note => {
      for url in item.urls.iter_mut().flatten() {
        if item_id_from_infumap_url(&url.url).is_some_and(|target| removed.contains(&target)) {
          url.url = format!("infumap://{replacement_id}");
        }
      }
    }
    _ => {}
  }
}

/// Check every update before removing the answer. When a composite is flattened, both
/// the answer and its first note give up their ids to the same replacement.
fn plan_backlinks(db: &Db, user_id: &Uid, detached: &mut Detached) -> InfuResult<Vec<(Item, Item)>> {
  let mut sources: HashSet<_> = detached.removed.iter().flat_map(|id| db.item.get_linked_from_ids(id)).collect();
  let replacement_id = detached.replacement.id.clone();
  retarget(&mut detached.replacement, &detached.removed, &replacement_id);
  // Fold these edits into the moves. Writing a second copy from the index would put
  // a moved note back under its deleted parent.
  for moved in detached.children.iter_mut().chain(&mut detached.siblings) {
    if sources.remove(&moved.id) {
      retarget(moved, &detached.removed, &replacement_id);
    }
    Item::create_json_update(db.item.get(&moved.id)?, moved)?;
  }
  let mut changes = Vec::new();
  for id in sources {
    if detached.removed.contains(&id) {
      continue;
    }
    let old = db.item.get(&id)?;
    // The backlink index spans all loaded accounts.
    if &old.owner_id != user_id {
      continue;
    }
    let mut new = old.clone();
    retarget(&mut new, &detached.removed, &replacement_id);
    Item::create_json_update(old, &new)?;
    changes.push((old.clone(), new));
  }
  Ok(changes)
}

fn detached(db: &Db, work_item: &Item, answer: &Item, now: i64) -> InfuResult<Option<Detached>> {
  let parent_id = work_item.parent_id.as_ref().ok_or("The work item has no parent.")?;
  let mut contents = db.item.get_children(&answer.id)?.into_iter().cloned().collect::<Vec<_>>();
  if answer.owner_id != work_item.owner_id || contents.iter().any(|item| item.owner_id != work_item.owner_id) {
    return Err("Cannot detach an answer containing items from another account.".into());
  }
  contents.sort_by(|a, b| a.ordering.cmp(&b.ordering));
  let in_composite = work_item.relationship_to_parent == RelationshipToParent::Child
    && db.item.get(parent_id).is_ok_and(is_composite_item);
  if in_composite && answer.item_type == ItemType::Composite {
    // The first note takes the work item's place, the rest follow it, before whatever came next.
    let Some(first) = contents.first() else { return Ok(None) };
    let next = db
      .item
      .get_children(parent_id)?
      .into_iter()
      .map(|child| child.ordering.clone())
      .filter(|ordering| ordering > &work_item.ordering)
      .min();
    let mut after = work_item.ordering.clone();
    let siblings = contents[1..]
      .iter()
      .map(|note| {
        after = new_ordering_within(Some(&after), next.as_ref());
        Item { parent_id: Some(parent_id.clone()), ordering: after.clone(), ..note.clone() }
      })
      .collect();
    return Ok(Some(Detached {
      replacement: in_place(first, work_item, now),
      children: Vec::new(),
      siblings,
      removed: vec![first.id.clone(), answer.id.clone()],
    }));
  }
  let children = contents.into_iter().map(|item| Item { parent_id: Some(work_item.id.clone()), ..item }).collect();
  Ok(Some(Detached {
    replacement: in_place(answer, work_item, now),
    children,
    siblings: Vec::new(),
    removed: vec![answer.id.clone()],
  }))
}

pub(super) const NO_ANSWER: &str = "There is no answer to keep.";

/// Why `work_item` can't be replaced with its answer, if it can't, as `detach` would refuse it, without writing: so a
/// preview of a bulk detach counts what a run of it would skip.
pub(super) fn refusal(db: &Db, work_item: &Item) -> Option<String> {
  let run = work_item.work.as_ref().and_then(|work| work.run.as_ref());
  // A run in progress would write its answer into an item that is no longer a work item.
  if run.is_some_and(|run| matches!(run.status, WorkStatus::Queued | WorkStatus::Running)) {
    return Some("It's running. Stop it, or let it finish, first.".to_owned());
  }
  let Some(answer) = work_answer(db, work_item) else { return Some(NO_ANSWER.to_owned()) };
  // The recipe is what the work items inheriting from it run. Taking it away would break every one of them. Only a
  // recipe can be inherited from, and a recipe has no answer, so this is a guard.
  let used_by = inheritors(db, &work_item.owner_id, &work_item.id).len();
  if used_by > 0 {
    return Some(format!(
      "{} work item{} inherit{} from this one. Detach their recipes first.",
      used_by,
      if used_by == 1 { "" } else { "s" },
      if used_by == 1 { "s" } else { "" }
    ));
  }
  // A composite answer inside a composite is replaced by its notes, so it needs one.
  let in_composite = work_item.relationship_to_parent == RelationshipToParent::Child
    && work_item.parent_id.as_ref().and_then(|id| db.item.get(id).ok()).is_some_and(is_composite_item);
  if in_composite
    && answer.item_type == ItemType::Composite
    && db.item.get_children(&answer.id).map_or(true, |children| children.is_empty())
  {
    return Some(EMPTY_ANSWER.to_owned());
  }
  None
}

const EMPTY_ANSWER: &str = "The answer is empty.";

/// A refusal the user can act on, sent as data rather than as a failed command, whose message the client never sees.
fn refused(message: &str) -> serde_json::Map<String, Value> {
  let mut response = serde_json::Map::new();
  response.insert("refused".to_owned(), Value::String(message.to_owned()));
  response
}

/// Replaces a work item with its answer, or, for a composite answer inside a composite (which can't hold another),
/// with its notes. Returns the item in its place (same id), what is in it and what follows it, as `item`, `children`
/// and `siblings`, with the attachments of each child by its id as `attachments`; or, when it can't, why, as
/// `refused`.
pub(in crate::web::routes::command) async fn handle_detach_work_item_result(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to detach a result.")?;
  let request: DetachRequest = serde_json::from_str(json_data)?;
  let mut db = db.lock().await;
  let staleness = super::StalenessWatch::before_fields(&db, &session.user_id, db.item.get(&request.id).ok());
  let result = detach(&mut db, &session.user_id, &request.id).await?;
  staleness.send_changes(&mut db);
  Ok(Some(serde_json::to_string(&result)?))
}

/// The answer takes the work item's id, not the other way round. Either way one set of references has to be moved: the
/// work item's id is the one links, other work items' inputs and the user's selection hold, while links to the answer
/// are the only references to it (read-only answers can't be linked into), and are moved here.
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
  if let Some(why) = refusal(db, &work_item) {
    return Ok(refused(&why));
  }
  let Some(answer) = work_answer(db, &work_item).cloned() else {
    return Ok(refused(NO_ANSWER));
  };
  let now = unix_now_secs_i64()?;
  let Some(mut detached) = detached(db, &work_item, &answer, now)? else {
    return Ok(refused(EMPTY_ANSWER));
  };

  let backlinks = plan_backlinks(db, user_id, &mut detached)?;
  db.item.validate_field_writes(detached.children.iter().chain(&detached.siblings).chain([&detached.replacement]))?;
  // The API and item log share the same field checks. Catch invalid fields (such as a width on a rating)
  // before moving or removing any part of the answer.
  let replacement_json = item_to_api_json_map_with_capabilities(db, &detached.replacement)?;

  // What was in the answer moves out first, so the answer's own item can be removed, then the work item becomes it.
  for item in detached.children.iter().chain(detached.siblings.iter()) {
    db.item.update(item).await?;
  }
  for removed in &detached.removed {
    db.item.remove(removed).await?;
  }
  db.item.replace_type(&detached.replacement).await?;

  let mut backlink_deltas = HashMap::new();
  let mut follow_ups = Vec::new();
  for (old, new) in backlinks {
    follow_ups.push(write_item_update(db, &old, &new, &mut backlink_deltas).await?);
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
  // The work item's id now names a composite or table, with what was in the answer: a view that had the work item
  // loaded as a container gets it whole.
  let snapshots = HashSet::from([work_item.id.clone()]);
  let sync_ack = flush_container_sync_changes(db, user_id, deltas, snapshots);
  // The detach response contains the replacement and moved items only. Publish backlink
  // edits after its acknowledgement so the initiating client also fetches them.
  flush_container_sync_changes(db, user_id, backlink_deltas, HashSet::new());

  let to_json = |items: &[Item]| -> InfuResult<Value> {
    Ok(Value::Array(
      items
        .iter()
        .map(|item| item_to_api_json_map_with_capabilities(db, item).map(Value::Object))
        .collect::<InfuResult<_>>()?,
    ))
  };
  let mut response = serde_json::Map::new();
  response.insert("item".to_owned(), Value::Object(replacement_json));
  response.insert("children".to_owned(), to_json(&detached.children)?);
  response.insert("siblings".to_owned(), to_json(&detached.siblings)?);
  // A table's rows come with their cells, so the client can show the table without asking for them.
  let mut attachments = serde_json::Map::new();
  for child in &detached.children {
    let cells = build_item_attachment_snapshot(db, &child.id)?;
    if !cells.is_empty() {
      attachments.insert(child.id.clone(), Value::Array(cells.into_iter().map(Value::Object).collect()));
    }
  }
  response.insert("attachments".to_owned(), Value::Object(attachments));
  insert_sync_ack(&mut response, sync_ack)?;

  let data_dir = db.item.data_dir().to_owned();
  delete_last_run_log(&data_dir, user_id, &work_item).await;
  for follow_up in follow_ups {
    follow_up.queue();
  }
  for removed in &detached.removed {
    enqueue_item_search_index_removal(user_id, removed);
  }
  for item in std::iter::once(&detached.replacement).chain(detached.children.iter()).chain(detached.siblings.iter()) {
    enqueue_item_title_index_update(user_id, &item.id);
  }
  Ok(response)
}

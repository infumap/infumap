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

//! Whether a work item's answer is out of date: its recipe or an input reads differently from when it ran.
//!
//! Worked out from stamps, hashes of what went into the run, rather than lastModifiedDate. A client edit doesn't move
//! that date, so an edited note would look unchanged.
//!
//! Computed whenever an item is sent to a client, never stored, so it can't go out of step with the items it depends
//! on. A client doesn't fetch the changes its own edits caused, because the edit's response acknowledges them, so a
//! work item that an edit makes stale is sent again separately: see StalenessWatch. Field aggregates watch
//! source containers across pages. A distant reader by id updates when its view is next loaded.

use std::collections::{HashMap, HashSet};

use infusdk::item::work::{WorkFields, WorkRead, WorkStatus};
use infusdk::item::{Item, ItemType, RelationshipToParent, is_container_item_type};
use infusdk::util::hash::hash_string_to_uid;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use infusdk::web::WebApiJsonSerializable;
use log::warn;
use serde_json::{Map, Value, json};
use tokio::sync::MutexGuard;

use super::super::workspace_tools::{Access, readable_children_in_display_order};
use super::super::{
  add_attachment_snapshot_delta_for_parent, build_child_upsert_delta, flush_container_sync_changes,
  maybe_container_id_for_attachment_parent, merge_container_delta,
};
use super::inputs::{InputItem, ResolvedReference, run_inputs};
use super::recipe::{instances, instances_of};
use super::work_answer;
use crate::storage::db::Db;
use crate::storage::db::container_sync::ContainerSyncDelta;

/// How far into containers a stamp looks: their children and those children's attachments, then once more for the
/// containers among them, as a document page's text writes out the tables in it.
const CONTAINER_DEPTH: usize = 2;

fn hash(text: &str) -> String {
  hash_string_to_uid(text)[..16].to_owned()
}

/// A stamp of what a run is told to do: the definition as the run uses it.
pub fn recipe_stamp(recipe: &WorkFields) -> String {
  let instruction = recipe.instruction.as_ref().map(|instruction| instruction.trim().to_owned());
  let answer = recipe.answer.clone().unwrap_or_default();
  let inputs = recipe
    .inputs
    .as_ref()
    .map(|inputs| inputs.iter().map(|input| input.to_json()).collect::<Vec<_>>())
    .unwrap_or_default();
  let model = recipe.model.as_ref().map(|model| serde_json::to_value(model).unwrap_or(Value::Null));
  let answer = serde_json::to_value(&answer).unwrap_or(Value::Null);
  hash(&json!([instruction, answer, inputs, model, recipe.tools]).to_string())
}

/// The fields of an item its text is made of. Position, size and dates are left out, so moving an input or resizing it
/// leaves work items that read it as they were. A work item's answer is part of its text, unless `with_answer` is
/// false: see container_fields.
fn own_fields(db: &Db, placement: &Item, item: &Item, with_answer: bool) -> Value {
  let mut fields = item_fields(item);
  // The link's name belongs to this view. The target's name belongs to its own parent.
  if placement.id != item.id
    && let Value::Object(map) = &mut fields
  {
    map.remove("field");
    if let Some(name) = &placement.field {
      map.insert("field".to_owned(), json!(name));
    }
  }
  if with_answer && item.item_type == ItemType::Work {
    let answer = work_answer(db, item).map(|answer| {
      let mut answer_fields = Vec::new();
      subtree_fields(db, answer, &mut answer_fields);
      Value::Array(answer_fields)
    });
    if let Value::Object(fields) = &mut fields {
      fields.insert("answer".to_owned(), answer.unwrap_or(Value::Null));
    }
  }
  fields
}

fn item_fields(item: &Item) -> Value {
  const FIELDS: [&str; 11] = [
    "itemType",
    "id",
    "field",
    "title",
    "url",
    "urls",
    "mimeType",
    "fileSizeBytes",
    "text",
    "flags",
    "arrangeAlgorithm",
  ];
  let Ok(map) = item.to_api_json() else { return Value::Null };
  let mut fields =
    FIELDS.iter().filter_map(|key| Some((key.to_string(), map.get(*key)?.clone()))).collect::<Map<_, _>>();
  if let Some(columns) = &item.table_columns {
    fields.insert("columns".to_owned(), json!(columns.iter().map(|column| column.name.clone()).collect::<Vec<_>>()));
  }
  if item.item_type == ItemType::Rating {
    fields.insert("rating".to_owned(), json!(item.rating));
  }
  Value::Object(fields)
}

/// The fields of an answer and everything in it, in order, without ids: a re-run gives what is in an answer new ids,
/// and one that gives the same answer shouldn't make the work items that read it stale.
fn subtree_fields(db: &Db, item: &Item, out: &mut Vec<Value>) {
  let mut fields = item_fields(item);
  if let Value::Object(map) = &mut fields {
    map.remove("id");
  }
  out.push(fields);
  for items in [db.item.get_attachments(&item.id), db.item.get_children(&item.id)] {
    let mut items = items.unwrap_or_default();
    items.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
    for item in items {
      subtree_fields(db, item, out);
    }
  }
}

/// The fields of the items in a container as its text lists them. Work items in it count without their answers: work
/// items that each read the page they are in would otherwise make each other stale every time one of them ran.
fn container_fields(db: &Db, access: &Access, reader_id: &Uid, container: &Item, depth: usize, out: &mut Vec<Value>) {
  if depth == 0 {
    return;
  }
  let Ok(children) = readable_children_in_display_order(db, access, container) else {
    out.push(Value::Null);
    return;
  };
  for child in children {
    if &child.id == reader_id {
      continue;
    }
    let Some(content) = access.content(db, child) else { continue };
    out.push(own_fields(db, child, content, false));
    let mut attachments = db.item.get_attachments(&content.id).unwrap_or_default();
    attachments.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
    for attachment in attachments {
      if &attachment.id == reader_id || !access.can_read(db, attachment) {
        continue;
      }
      if let Some(content) = access.content(db, attachment) {
        out.push(own_fields(db, attachment, content, false));
      }
    }
    if is_container_item_type(content.item_type) && access.can_read_contents(db, content) {
      container_fields(db, access, reader_id, content, depth - 1, out);
    }
  }
}

/// A stamp of input `id` as work item `reader_id` reads it, or None if it can't be read. A link is stamped as its
/// target, and a container with what is in it, leaving out the work item reading it.
pub fn read_stamp(db: &Db, access: &Access, reader_id: &Uid, id: &Uid) -> Option<String> {
  let item = db.item.get(id).ok()?;
  let content = access.content(db, item)?;
  let mut fields = vec![own_fields(db, item, content, true)];
  if is_container_item_type(content.item_type) {
    container_fields(db, access, reader_id, content, CONTAINER_DEPTH, &mut fields);
  }
  Some(hash(&Value::Array(fields).to_string()))
}

// Named inputs report which holder supplied each value, including gaps and retained
// answers. Do not stamp the table or read a missing field's holder as a document:
// neither captions nor unrelated attachments are part of this input.
fn input_stamp(db: &Db, access: &Access, reader_id: &Uid, input: &InputItem) -> Option<String> {
  let Some(field) = &input.field else {
    return read_stamp(db, access, reader_id, &input.id);
  };
  let content = if field.omitted.is_none() { Some(read_stamp(db, access, reader_id, &input.id)?) } else { None };
  Some(hash(&json!([input.attached_to, field.source, field.name, field.omitted, field.previous, content]).to_string()))
}

/// What a run records it read: each input it resolved to, with its stamp, in order.
pub fn ran_with(db: &Db, access: &Access, reader_id: &Uid, resolved: &[ResolvedReference]) -> Vec<WorkRead> {
  resolved
    .iter()
    .flat_map(|reference| reference.items.iter())
    .map(|input| WorkRead { id: input.id.clone(), stamp: input_stamp(db, access, reader_id, input) })
    .collect()
}

// Declared inputs are positional, including missing fields. Tool reads follow them and
// have no input reference to resolve. Tag their stamps so removing an input always
// invalidates the run, even when a tool also read that same item.
pub(super) fn tool_read(db: &Db, access: &Access, reader_id: &Uid, id: &Uid) -> Option<WorkRead> {
  if !access.can_read(db, db.item.get(id).ok()?) {
    return None;
  }
  let stamp = read_stamp(db, access, reader_id, id)?;
  Some(WorkRead { id: id.clone(), stamp: Some(format!("tool:{stamp}")) })
}

pub(super) fn split_reads(reads: &[WorkRead]) -> (&[WorkRead], &[WorkRead]) {
  reads.split_at(reads.partition_point(|read| !read.stamp.as_ref().is_some_and(|stamp| stamp.starts_with("tool:"))))
}

pub(super) fn tools_unchanged(db: &Db, access: &Access, reader_id: &Uid, reads: &[WorkRead]) -> bool {
  reads.iter().all(|read| tool_read(db, access, reader_id, &read.id).as_ref() == Some(read))
}

/// Whether the answer shown is out of date. Only an answered work item can be: one never run, or queued or running,
/// isn't. Migration also invalidates older answers recorded before read stamps.
pub fn is_stale(db: &Db, work_item: &Item) -> bool {
  is_stale_for(db, &Access { user_id: &work_item.owner_id, scope: None, granted: None }, work_item)
}

pub(in crate::web::routes::command) fn is_stale_for(db: &Db, access: &Access, work_item: &Item) -> bool {
  let Some(run) = work_item.work.as_ref().and_then(|work| work.run.as_ref()) else { return false };
  let status = run.status;
  if matches!(status, WorkStatus::Queued | WorkStatus::Running) {
    return false;
  }
  if !access.restricted()
    && (work_item.work.as_ref().is_some_and(|w| w.sources_changed)
      || (run.recipe.is_none() || run.ran_with.is_none()) && super::repair_hint(db, work_item).is_some())
  {
    return true;
  }
  let Some(ran_with) = &run.ran_with else { return false };
  // A stale flag must not report changes to sources outside the reader's scope, including
  // sources a previous owner run read that are no longer part of the current recipe.
  if access.restricted()
    && ran_with.iter().any(|read| !db.item.get(&read.id).is_ok_and(|item| access.can_read(db, item)))
  {
    return false;
  }
  let Some(recorded_recipe) = &run.recipe else {
    return ran_with.iter().any(|read| db.item.get(&read.id).is_err());
  };
  let Ok((recipe, resolved)) = run_inputs(db, access, work_item) else {
    // Owners can see a broken input. A chat may simply lack permission to inspect it.
    return !access.restricted();
  };
  if work_item.work.as_ref().is_some_and(|w| w.sources_changed) || &recipe_stamp(recipe) != recorded_recipe {
    return true;
  }
  let inputs = resolved.iter().flat_map(|reference| &reference.items);
  let (ran_with, tools) = split_reads(ran_with);
  if inputs.clone().count() != ran_with.len() || !tools_unchanged(db, access, &work_item.id, tools) {
    return true;
  }
  inputs.zip(ran_with).any(|(input, read)| {
    input.id != read.id
      || read.stamp.as_ref().is_some_and(|stamp| input_stamp(db, access, &work_item.id, input).as_ref() != Some(stamp))
  })
}

/// The staleness of the work items an edit to an item may change, taken before the edit, to send those that changed
/// once it is written. Near means: the item itself and the work items attached to it, those attached to the item it is
/// attached to, those in the container it is in and attached to that container's children, and, for a work item, the
/// work items that use it. Of those, only the ones whose recipe or last run involves the item, the item it is
/// attached to, or its container: so editing a row of a filled column looks at that row's work item, not the column.
pub struct StalenessWatch {
  owner_id: Uid,
  before: Vec<(Uid, bool)>,
}

/// The most work items one edit looks at.
const WATCH_LIMIT: usize = 200;

fn container_of<'a>(db: &'a Db, item: &'a Item) -> Option<&'a Item> {
  let parent = db.item.get(item.parent_id.as_ref()?).ok()?;
  match item.relationship_to_parent {
    RelationshipToParent::Child => Some(parent),
    RelationshipToParent::Attachment => db.item.get(parent.parent_id.as_ref()?).ok(),
    _ => None,
  }
}

fn watched_work_items<'a>(db: &'a Db, items: &[&'a Item]) -> Vec<&'a Item> {
  let mut involved = HashSet::new();
  let mut near: Vec<&Item> = Vec::new();
  let attached_work = |id: &Uid| -> Vec<&'a Item> {
    db.item
      .get_attachments(id)
      .unwrap_or_default()
      .into_iter()
      .filter(|item| item.item_type == ItemType::Work)
      .collect()
  };
  let mut affected_instances = HashSet::new();
  for item in items {
    involved.insert(item.id.clone());
    near.push(item);
    near.extend(attached_work(&item.id));
    if item.relationship_to_parent == RelationshipToParent::Attachment
      && let Some(parent_id) = &item.parent_id
    {
      involved.insert(parent_id.clone());
      near.extend(attached_work(parent_id));
    }
    if let Some(container) = container_of(db, item) {
      involved.insert(container.id.clone());
      for child in db.item.get_children(&container.id).unwrap_or_default() {
        near.push(child);
        near.extend(attached_work(&child.id));
      }
    }
    if super::is_recipe(item) {
      for instance in instances(db, item) {
        affected_instances.insert(instance.id.clone());
        near.push(instance);
      }
    }
  }
  let reads_involved = |work: &Item| {
    work
      .work
      .as_ref()
      .and_then(|work| work.run.as_ref())
      .and_then(|run| run.ran_with.as_ref())
      .is_some_and(|ran_with| ran_with.iter().any(|read| involved.contains(&read.id)))
  };
  let mut seen = HashSet::new();
  near
    .into_iter()
    .filter(|work| work.item_type == ItemType::Work && seen.insert(work.id.clone()))
    .filter(|work| involved.contains(&work.id) || affected_instances.contains(&work.id) || reads_involved(work))
    .take(WATCH_LIMIT)
    .collect()
}

impl StalenessWatch {
  /// Before an edit that changes `old` into `new`, which may be the same item moved, or another item.
  pub fn before(db: &Db, old: &Item, new: &Item) -> StalenessWatch {
    let items = if old.id == new.id && old.parent_id == new.parent_id { vec![old] } else { vec![old, new] };
    Self::watch(db, &old.owner_id, [old, new], watched_work_items(db, &items))
  }

  /// Track a batch once, before its first write. A field can appear where there
  /// was no value to record in ran_with, or on a holder displayed through a link.
  pub fn before_fields<'a>(db: &Db, owner_id: &Uid, items: impl IntoIterator<Item = &'a Item>) -> Self {
    Self::watch(db, owner_id, items, Vec::new())
  }

  fn watch<'a, 'b>(
    db: &'a Db,
    owner_id: &Uid,
    items: impl IntoIterator<Item = &'b Item>,
    mut candidates: Vec<&'a Item>,
  ) -> Self {
    let mut holders = HashSet::new();
    let mut containers = HashSet::new();
    let links = |id: &Uid| {
      db.item
        .get_linked_from_ids(id)
        .into_iter()
        .filter_map(|id| db.item.get(&id).ok())
        .filter(|link| link.item_type == ItemType::Link && &link.owner_id == owner_id)
    };
    for item in items {
      // Container moves, removal and sorting can change which rows are read and in what order.
      if is_container_item_type(item.item_type) {
        containers.insert(item.id.clone());
      }
      for placement in std::iter::once(item).chain(links(&item.id)) {
        let Some(parent) = &placement.parent_id else { continue };
        match placement.relationship_to_parent {
          RelationshipToParent::Child => {
            containers.insert(parent.clone());
          }
          RelationshipToParent::Attachment if placement.field.is_some() => {
            holders.insert(parent.clone());
          }
          _ => {}
        }
      }
    }
    for id in holders {
      for row in db.item.get(&id).ok().into_iter().chain(links(&id)) {
        if row.relationship_to_parent == RelationshipToParent::Child
          && let Some(parent) = &row.parent_id
        {
          containers.insert(parent.clone());
        }
      }
      candidates.extend(
        db.item.get_attachments(&id).unwrap_or_default().into_iter().filter(|item| item.item_type == ItemType::Work),
      );
    }
    let readers = containers
      .iter()
      .flat_map(|id| db.item.field_readers(id))
      .filter(|item| &item.owner_id == owner_id)
      .collect::<Vec<_>>();
    let recipes = readers.iter().filter(|item| super::is_recipe(item)).map(|item| &item.id).collect::<Vec<_>>();
    if !recipes.is_empty() {
      candidates.extend(instances_of(db, owner_id, recipes));
    }
    candidates.extend(readers);
    let mut seen = HashSet::new();
    let before = candidates
      .into_iter()
      .filter(|work| {
        &work.owner_id == owner_id && work.work.as_ref().is_some_and(|w| w.run.is_some()) && seen.insert(&work.id)
      })
      .take(WATCH_LIMIT)
      .map(|work| (work.id.clone(), is_stale(db, work)))
      .collect();
    StalenessWatch { owner_id: owner_id.clone(), before }
  }

  /// After the edit is written and its own changes flushed: sends the work items whose staleness changed, as a change
  /// of their own, newer than the version the edit's response acknowledged.
  pub fn send_changes(self, db: &mut MutexGuard<'_, Db>) {
    let changed = self
      .before
      .into_iter()
      .filter(|(id, was_stale)| db.item.get(id).is_ok_and(|work| is_stale(db, work) != *was_stale))
      .map(|(id, _)| id)
      .collect::<Vec<_>>();
    if changed.is_empty() {
      return;
    }
    let mut deltas = HashMap::new();
    for id in &changed {
      let result: InfuResult<()> = (|| {
        let work = db.item.get(id)?;
        let Some(parent_id) = work.parent_id.clone() else { return Ok(()) };
        match work.relationship_to_parent {
          RelationshipToParent::Child => {
            let delta = build_child_upsert_delta(db, work)?;
            merge_container_delta(&mut deltas, &parent_id, delta);
          }
          RelationshipToParent::Attachment => {
            if let Some(container_id) = maybe_container_id_for_attachment_parent(db, &parent_id)? {
              let mut delta = ContainerSyncDelta::default();
              add_attachment_snapshot_delta_for_parent(db, &mut delta, &parent_id)?;
              merge_container_delta(&mut deltas, &container_id, delta);
            }
          }
          _ => {}
        }
        Ok(())
      })();
      if let Err(e) = result {
        warn!("Could not send the staleness of work item '{}': {}", id, e);
      }
    }
    flush_container_sync_changes(db, &self.owner_id, deltas, HashSet::new());
  }
}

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

//! What is done to all of a recipe's work items at once: replacing each with its answer ("Detach all"), or giving
//! each a copy of the recipe so it no longer needs it ("Detach recipes"), as the client offers before a recipe is
//! trashed.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infusdk::item::Item;
use infusdk::item::work::WorkFields;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use serde::{Deserialize, Serialize};
use tokio::sync::MutexGuard;

use super::super::item_ops::write_item_update;
use super::super::{
  add_attachment_snapshot_delta_for_parent, build_child_upsert_delta, flush_container_sync_changes, insert_sync_ack,
  maybe_container_id_for_attachment_parent, merge_container_delta,
};
use super::detach::detach;
use super::recipe::{effective_recipe, inheritors};
use super::{is_recipe, plural};
use crate::ai::search_eligibility::is_in_trash;
use crate::storage::db::Db;
use crate::storage::db::container_sync::ContainerSyncDelta;
use crate::storage::db::session::Session;
use infusdk::item::RelationshipToParent;

/// The work items using a recipe, wherever they are, through recipes inheriting from it: what its counts count.
pub(in crate::web::routes::command) fn instances<'a>(db: &'a Db, recipe: &Item) -> Vec<&'a Item> {
  inheritors(db, &recipe.owner_id, &recipe.id).into_iter().filter(|item| !is_recipe(item)).collect()
}

/// The user's recipe `id`, not in the trash.
fn own_recipe<'a>(db: &'a Db, user_id: &Uid, id: &Uid) -> InfuResult<&'a Item> {
  let recipe = db
    .item
    .get(id)
    .ok()
    .filter(|item| is_uid(id) && &item.owner_id == user_id && is_recipe(item))
    .ok_or(format!("Recipe '{id}' was not found."))?;
  if is_in_trash(db, recipe) {
    return Err(format!("Recipe '{id}' is in the trash.").into());
  }
  Ok(recipe)
}

/// Adds what open views need to show `item` as it now is: its upsert in the container it's in, or the attachment
/// snapshot of the item it's attached to.
pub(super) fn add_item_delta(
  db: &MutexGuard<'_, Db>,
  deltas: &mut HashMap<Uid, ContainerSyncDelta>,
  item: &Item,
) -> InfuResult<()> {
  let Some(parent_id) = item.parent_id.clone() else { return Ok(()) };
  match item.relationship_to_parent {
    RelationshipToParent::Child => merge_container_delta(deltas, &parent_id, build_child_upsert_delta(db, item)?),
    RelationshipToParent::Attachment => {
      if let Some(container_id) = maybe_container_id_for_attachment_parent(db, &parent_id)? {
        let mut delta = ContainerSyncDelta::default();
        add_attachment_snapshot_delta_for_parent(db, &mut delta, &parent_id)?;
        merge_container_delta(deltas, &container_id, delta);
      }
    }
    _ => {}
  }
  Ok(())
}

/// Sends `id` to the views it's in again, if it's still there: a recipe whose count of work items changed.
pub(super) fn resend(db: &mut MutexGuard<'_, Db>, user_id: &Uid, id: &Uid) -> InfuResult<()> {
  let mut deltas = HashMap::new();
  if let Ok(item) = db.item.get(id) {
    add_item_delta(db, &mut deltas, &item.clone())?;
  }
  flush_container_sync_changes(db, user_id, deltas, HashSet::new());
  Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DetachWorkItemsRequest {
  ids: Option<Vec<Uid>>,
  /// Every work item using this recipe.
  recipe_id: Option<Uid>,
}

/// A work item left as it was, and why.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Skipped {
  id: Uid,
  why: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DetachWorkItemsResponse {
  detached: usize,
  skipped: Vec<Skipped>,
  /// "Replaced 25 work items with their answers. 3 had no answer to keep.", for the user.
  summary: String,
}

/// Replaces each work item named, or each using a recipe, with its answer, under one hold of the lock. Those that can't
/// be (no answer yet, running, a recipe) are left, and listed with why. Views get each replacement through container
/// sync.
pub(in crate::web::routes::command) async fn handle_detach_work_items(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to detach work items.")?;
  let request: DetachWorkItemsRequest = serde_json::from_str(json_data)?;
  let mut db = db.lock().await;
  let (ids, recipe_id) = match (request.ids, request.recipe_id) {
    (Some(ids), None) => (ids, None),
    (None, Some(recipe_id)) => {
      let recipe = own_recipe(&db, &session.user_id, &recipe_id)?;
      (instances(&db, recipe).into_iter().map(|item| item.id.clone()).collect(), Some(recipe_id))
    }
    _ => return Err("Name the work items with either 'ids' or 'recipeId'.".into()),
  };
  let mut detached = 0;
  let mut skipped = Vec::new();
  for id in ids {
    if db.item.get(&id).is_ok_and(is_recipe) {
      skipped.push(Skipped { id, why: "A recipe has no answer.".to_owned() });
      continue;
    }
    let result = detach(&mut db, &session.user_id, &id).await?;
    match result.get("refused").and_then(|why| why.as_str()) {
      Some(why) => skipped.push(Skipped { id, why: why.to_owned() }),
      None => detached += 1,
    }
  }
  if let Some(recipe_id) = &recipe_id {
    resend(&mut db, &session.user_id, recipe_id)?;
  }
  let mut summary = format!(
    "Replaced {} with {}.",
    plural(detached, "work item"),
    if detached == 1 { "its answer" } else { "their answers" }
  );
  if !skipped.is_empty() {
    let no_answer = skipped.iter().filter(|skipped| skipped.why.starts_with("There is no answer")).count();
    if no_answer == skipped.len() {
      summary.push_str(&format!(" {} had no answer to keep.", plural(no_answer, "work item")));
    } else {
      summary.push_str(&format!(
        " {} left as {}.",
        plural(skipped.len(), "work item"),
        if skipped.len() == 1 { "it was" } else { "they were" }
      ));
    }
  }
  let response = DetachWorkItemsResponse { detached, skipped, summary };
  let mut json = serde_json::to_value(&response)?.as_object().cloned().unwrap_or_default();
  insert_sync_ack(&mut json, None)?;
  Ok(Some(serde_json::to_string(&json)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DetachRecipeRequest {
  recipe_id: Uid,
}

/// Gives each work item inheriting from a recipe directly (instances, and recipes made from it) what it takes from the
/// recipe, through the recipe's own archetypes, and stops it inheriting: as the work item dialog's "Detach recipe"
/// does for one. Each then asks the same as before, so a run that was up to date stays so. Afterwards the recipe is
/// used by nothing, and can be trashed or changed without changing them.
pub(in crate::web::routes::command) async fn handle_detach_recipe(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to detach a recipe.")?;
  let request: DetachRecipeRequest = serde_json::from_str(json_data)?;
  let mut db = db.lock().await;
  let recipe = own_recipe(&db, &session.user_id, &request.recipe_id)?.clone();
  let given = effective_recipe(&db, &recipe);
  let changed = db
    .item
    .user_items(&session.user_id)
    .filter(|item| item.work.as_ref().is_some_and(|work| work.archetype_id.as_ref() == Some(&recipe.id)))
    .map(|item| {
      let mut new = item.clone();
      let work = new.work.get_or_insert_with(WorkFields::default);
      work.instruction =
        work.instruction.take().or_else(|| given.instruction.as_ref().map(|field| field.value.clone()));
      work.answer = work.answer.take().or_else(|| given.answer.as_ref().map(|field| field.value.clone()));
      work.inputs = work.inputs.take().or_else(|| given.inputs.as_ref().map(|field| field.value.clone()));
      work.model = work.model.take().or_else(|| given.model.as_ref().map(|field| field.value.clone()));
      work.archetype_id = None;
      new
    })
    .collect::<Vec<_>>();
  let count = changed.len();
  let mut deltas = HashMap::new();
  let mut follow_ups = Vec::new();
  for item in changed {
    let old = db.item.get(&item.id)?.clone();
    follow_ups.push(write_item_update(&mut db, &old, &item, &mut deltas).await?);
  }
  add_item_delta(&db, &mut deltas, &recipe)?;
  let sync_ack = flush_container_sync_changes(&mut db, &session.user_id, deltas, HashSet::new());
  drop(db);
  for follow_up in follow_ups {
    follow_up.queue();
  }
  let mut json = serde_json::Map::new();
  json.insert("count".to_owned(), count.into());
  insert_sync_ack(&mut json, sync_ack)?;
  Ok(Some(serde_json::to_string(&json)?))
}

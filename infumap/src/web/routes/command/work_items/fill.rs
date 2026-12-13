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

//! Apply and Fill like share one placement rule. Only a missing field can receive work.
//! Running the new instances is a separate, explicit choice.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infusdk::item::work::WorkFields;
use infusdk::item::{Item, ItemType, RelationshipToParent, is_attachments_item_type, is_container_item_type};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use serde::{Deserialize, Serialize};
use tokio::sync::MutexGuard;

use super::super::chat::{Access, Grant, is_tabular, readable_children_in_display_order};
use super::super::item_ops::item_added;
use super::super::{
  add_attachment_snapshot_delta_for_parent, flush_container_sync_changes, maybe_container_id_for_attachment_parent,
  merge_container_delta,
};
use super::{is_recipe, runner, validate_archetype};
use crate::ai::search_eligibility::is_in_trash;
use crate::storage::db::Db;
use crate::storage::db::session::Session;
use crate::util::ordering::new_ordering_within;

/// A container selects its direct children. Explicit holders let a user try one row first.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged, deny_unknown_fields, rename_all_fields = "camelCase")]
pub(in crate::web::routes::command) enum ApplyTo {
  ContainerField { container_id: Uid, field: String },
  ItemsField { item_ids: Vec<Uid>, field: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApplyRequest {
  recipe_id: Uid,
  target: ApplyTo,
  #[serde(default)]
  preview: bool,
  /// Queue the new work items once they are made.
  #[serde(default)]
  run: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FillLikeRequest {
  /// The work item to copy. Unnamed work requires an explicit destination.
  id: Uid,
  field: Option<String>,
  #[serde(default)]
  preview: bool,
  /// Queue the new work items once they are made.
  #[serde(default)]
  run: bool,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct MadeResponse {
  ids: Vec<Uid>,
  unwritable: usize,
  ineligible: usize,
  /// The work items added.
  count: usize,
  /// Occupied fields, including blank items and unanswered work.
  skipped: usize,
  /// How many of the new work items were queued.
  queued: usize,
}

/// What making work items did: the new work items, in the order of their places, and the places skipped.
#[derive(Debug, PartialEq)]
pub(in crate::web::routes::command) struct Made {
  pub ineligible: usize,
  pub ids: Vec<Uid>,
  pub skipped: usize,
  pub unwritable: usize,
}

enum Target<'a> {
  Container(&'a Item, String),
  Items(Vec<&'a Item>, String),
}

struct Making<'a> {
  definition: WorkFields,
  width_gr: i64,
  /// Filling copies the definition to peers, leaving the original holder alone.
  source_holder: Option<&'a Uid>,
}

fn output_field(name: &str) -> InfuResult<String> {
  let name = name.trim();
  if name.is_empty() {
    return Err("Give a nonempty output field name.".into());
  }
  Ok(name.to_owned())
}

fn ordered_attachments<'a>(db: &'a Db, item: &Item) -> InfuResult<Vec<&'a Item>> {
  let mut attachments = db.item.get_attachments(&item.id)?;
  attachments.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
  Ok(attachments)
}

pub(in crate::web::routes::command) struct PlacementAccess<'a> {
  user_id: Uid,
  grant: Option<&'a Grant<'a>>,
}

impl From<&Uid> for PlacementAccess<'_> {
  fn from(user_id: &Uid) -> Self {
    Self { user_id: user_id.clone(), grant: None }
  }
}

impl<'a> From<&'a Grant<'a>> for PlacementAccess<'a> {
  fn from(grant: &'a Grant<'a>) -> Self {
    Self { user_id: grant.user_id.to_owned(), grant: Some(grant) }
  }
}

/// New work placements and counts of rows skipped before writing.
struct Plan {
  ineligible: usize,
  unwritable: usize,
  items: Vec<Item>,
  skipped: usize,
}

impl Plan {
  fn added(&self) -> usize {
    self.items.len()
  }
}

fn plan(db: &Db, actor: &PlacementAccess, making: &Making, target: &Target) -> InfuResult<Plan> {
  let user_id = &actor.user_id;
  let writable = |item: &Item| actor.grant.is_none_or(|grant| grant.writable(db, item));
  let denied = "This chat cannot change the requested destination. Attach it or send a message from its page.";
  let new_work = |holder: &Item, ordering: Vec<u8>| {
    let mut item = Item::new_work(
      &holder.id,
      ordering,
      Vector { x: 0, y: 0 },
      making.width_gr,
      RelationshipToParent::Attachment,
      making.definition.clone(),
    );
    item.owner_id = user_id.clone();
    item
  };
  let refused = |item: &Item| super::answer_refusal(db, item).map(|refusal| refusal.into());
  let access = actor.grant.map(Grant::access).unwrap_or(Access { user_id, scope: None, granted: None });
  let mut result = Plan { ineligible: 0, unwritable: 0, items: Vec::new(), skipped: 0 };
  let attach = |result: &mut Plan, holder: &Item, name: &str| -> InfuResult<()> {
    // Check the placement itself. A blank note, unrun work and detached answer all occupy a field.
    let values = ordered_attachments(db, holder)?;
    if values.iter().any(|a| a.field.as_ref().is_some_and(|f| f.eq_ignore_ascii_case(name))) {
      result.skipped += 1;
    } else {
      let mut item = new_work(holder, new_ordering_within(values.last().map(|a| &a.ordering), None));
      item.field = Some(name.to_owned());
      result.items.push(item);
    }
    Ok(())
  };
  match target {
    Target::Container(container, field) => {
      if !writable(container) {
        return Err(denied.into());
      }
      if let Some(refusal) = refused(container) {
        return Err(refusal);
      }
      for child in readable_children_in_display_order(db, &access, container).map_err(|e| e.message().to_owned())? {
        // A work item answers about something; another work item, or a link standing in for an item, isn't that.
        if making.source_holder == Some(&child.id) {
          continue;
        }
        if !is_attachments_item_type(child.item_type) {
          result.ineligible += 1;
          continue;
        }
        if !writable(child) {
          result.unwritable += 1;
          continue;
        }
        attach(&mut result, child, field)?;
      }
    }
    Target::Items(items, field) => {
      for item in items {
        if item.item_type == ItemType::Link {
          result.ineligible += 1;
          continue;
        }
        if !writable(item) {
          return Err(denied.into());
        }
        if let Some(refusal) = refused(item) {
          return Err(refusal);
        }
        attach(&mut result, item, field)?;
      }
    }
  }
  db.item.validate_field_writes(&result.items)?;
  super::inputs::validate_placements(db, &access, &result.items)?;
  Ok(result)
}

/// The user's own item `id`, not in the trash, as `what` says it must be.
fn own<'a>(db: &'a Db, user_id: &Uid, id: &Uid, what: &str) -> InfuResult<&'a Item> {
  let item = db
    .item
    .get(id)
    .ok()
    .filter(|item| is_uid(id) && &item.owner_id == user_id)
    .ok_or(format!("{what} '{id}' was not found."))?;
  if is_in_trash(db, item) {
    return Err(format!("{what} '{id}' is in the trash.").into());
  }
  Ok(item)
}

/// The recipe to apply, and where.
fn resolve_apply<'a>(db: &'a Db, user_id: &Uid, recipe_id: &Uid, to: &ApplyTo) -> InfuResult<(&'a Item, Target<'a>)> {
  let recipe = own(db, user_id, recipe_id, "Recipe")?;
  if !is_recipe(recipe) {
    return Err(
      format!(
        "'{recipe_id}' is not a recipe. Only a recipe can be applied; to copy a work item into the places beside it, \
         fill like it."
      )
      .into(),
    );
  }
  let target = match to {
    ApplyTo::ContainerField { container_id: id, field } => {
      let container = own(db, user_id, id, "Container")?;
      if !is_container_item_type(container.item_type) {
        return Err(format!("'{id}' is not a page, table or composite.").into());
      }
      Target::Container(container, output_field(field)?)
    }
    ApplyTo::ItemsField { item_ids: ids, field } => {
      if ids.is_empty() {
        return Err("Name at least one item to apply the recipe to.".into());
      }
      let mut seen = HashSet::new();
      let mut found = Vec::new();
      for id in ids.iter().filter(|id| seen.insert(*id)) {
        let item = own(db, user_id, id, "Item")?;
        if item.item_type == ItemType::Link && ids.len() > 1 {
          // Count the skipped placement without ever following the link.
          found.push(item);
          continue;
        }
        if !is_attachments_item_type(item.item_type) {
          let why = match item.item_type {
            ItemType::Work => "a work item, which answers about something rather than being something to answer about",
            ItemType::Link => "a link: apply to the item it links to",
            _ => "an item that can't have attachments",
          };
          return Err(format!("'{id}' is {why}.").into());
        }
        found.push(item);
      }
      Target::Items(found, output_field(field)?)
    }
  };
  Ok((recipe, target))
}

/// A work item using the recipe, setting nothing itself.
fn applying(recipe: &Item) -> Making<'_> {
  Making {
    definition: WorkFields { archetype_id: Some(recipe.id.clone()), ..WorkFields::default() },
    width_gr: recipe.spatial_width_gr.unwrap_or(8 * GRID_SIZE),
    source_holder: None,
  }
}

fn fill_target<'a>(db: &'a Db, source: &Item, requested: Option<&str>) -> InfuResult<Target<'a>> {
  let not_placed = "Attach the work item to an item first (a table cell, or an item on a page).";
  if source.relationship_to_parent != RelationshipToParent::Attachment {
    return Err(not_placed.into());
  }
  let holder = source.parent_id.as_ref().and_then(|id| db.item.get(id).ok()).ok_or(not_placed)?;
  let container = holder.parent_id.as_ref().and_then(|id| db.item.get(id).ok()).ok_or(not_placed)?;
  if holder.relationship_to_parent != RelationshipToParent::Child || !is_container_item_type(container.item_type) {
    return Err(not_placed.into());
  }
  let field = match (&source.field, requested) {
    (Some(name), Some(other)) if !name.eq_ignore_ascii_case(other.trim()) => {
      return Err(format!("This work item fills field {name:?}. Use that field or omit field.").into());
    }
    (Some(name), _) => name.clone(),
    (None, Some(name)) => output_field(name)?,
    (None, None) => return Err("This work item is unnamed. Choose an output field for its copies.".into()),
  };
  Ok(Target::Container(container, field))
}

/// The work item to fill like, what its copies are, and where they go. A copy is the source's own definition: the same
/// recipe, if it uses one, and everything it sets itself, overrides included, without its run or answer. The source is
/// never made an archetype, so it stays a work item like the others.
fn resolve_fill<'a>(
  db: &'a Db,
  user_id: &Uid,
  source_id: &Uid,
  requested: Option<&str>,
) -> InfuResult<(Making<'a>, Target<'a>)> {
  let source = own(db, user_id, source_id, "Work item")?;
  if source.item_type != ItemType::Work {
    return Err(format!("Work item '{source_id}' was not found.").into());
  }
  if is_recipe(source) {
    return Err("This is a recipe, which never runs: apply it rather than fill like it.".into());
  }
  let work = source.work.clone().unwrap_or_default();
  let making = Making {
    definition: WorkFields { run: None, sources_changed: false, recipe: false, ..work },
    width_gr: source.spatial_width_gr.unwrap_or(8 * GRID_SIZE),
    source_holder: source.parent_id.as_ref(),
  };
  Ok((making, fill_target(db, source, requested)?))
}

/// What applying a recipe or filling would do, worked out without writing anything.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::web::routes::command) struct Preview {
  pub container_id: Option<Uid>,
  pub added: usize,
  pub field: String,
  pub outside_view: bool,
  pub ineligible: usize,
  pub unwritable: usize,
  pub skipped: usize,
}

fn preview(db: &Db, actor: &PlacementAccess, making: &Making, target: &Target) -> InfuResult<Preview> {
  let plan = plan(db, actor, making, target)?;
  let (container_id, field) = match target {
    Target::Container(container, field) => (Some(container.id.clone()), field),
    Target::Items(_, field) => (None, field),
  };
  let outside = |parent: &Item| {
    is_tabular(parent)
      && !parent.shows_field(field)
      && actor.grant.is_none_or(|g| g.access().can_read_contents(db, parent))
  };
  let outside_view = match target {
    Target::Container(container, _) => outside(container),
    Target::Items(items, _) => items.iter().any(|holder| {
      holder.item_type != ItemType::Link
        && holder.relationship_to_parent == RelationshipToParent::Child
        && holder.parent_id.as_ref().and_then(|id| db.item.get(id).ok()).is_some_and(outside)
    }),
  };
  Ok(Preview {
    container_id,
    outside_view,
    field: field.clone(),
    ineligible: plan.ineligible,
    unwritable: plan.unwritable,
    added: plan.added(),
    skipped: plan.skipped,
  })
}

pub(in crate::web::routes::command) fn preview_apply<'a>(
  db: &Db,
  actor: impl Into<PlacementAccess<'a>>,
  recipe_id: &Uid,
  to: &ApplyTo,
) -> InfuResult<Preview> {
  let actor = actor.into();
  let user_id = &actor.user_id;
  let (recipe, target) = resolve_apply(db, user_id, recipe_id, to)?;
  preview(db, &actor, &applying(recipe), &target)
}

pub(in crate::web::routes::command) fn preview_fill_like<'a>(
  db: &Db,
  actor: impl Into<PlacementAccess<'a>>,
  source_id: &Uid,
  field: Option<&str>,
) -> InfuResult<Preview> {
  let actor = actor.into();
  let user_id = &actor.user_id;
  let (making, target) = resolve_fill(db, user_id, source_id, field)?;
  preview(db, &actor, &making, &target)
}

/// Applies a recipe: a work item using it in each empty place of the target. Nothing is queued.
pub(in crate::web::routes::command) async fn make_instances<'a>(
  db: &mut MutexGuard<'_, Db>,
  actor: impl Into<PlacementAccess<'a>>,
  recipe_id: &Uid,
  to: &ApplyTo,
) -> InfuResult<Made> {
  let actor = actor.into();
  let user_id = &actor.user_id;
  let plan = {
    let (recipe, target) = resolve_apply(db, user_id, recipe_id, to)?;
    plan(db, &actor, &applying(recipe), &target)?
  };
  let made = write(db, user_id, plan).await?;
  // The recipe is drawn with how many work items use it.
  if !made.ids.is_empty() {
    super::bulk::resend(db, user_id, recipe_id)?;
  }
  Ok(made)
}

/// Fills like a work item: a copy of it in each empty place beside it. Nothing is queued.
pub(in crate::web::routes::command) async fn fill_like<'a>(
  db: &mut MutexGuard<'_, Db>,
  actor: impl Into<PlacementAccess<'a>>,
  source_id: &Uid,
  field: Option<&str>,
) -> InfuResult<Made> {
  let actor = actor.into();
  let user_id = &actor.user_id;
  let (plan, recipe_id) = {
    let (making, target) = resolve_fill(db, user_id, source_id, field)?;
    (plan(db, &actor, &making, &target)?, making.definition.archetype_id.clone())
  };
  let made = write(db, user_id, plan).await?;
  if let Some(recipe_id) = recipe_id.filter(|_| !made.ids.is_empty()) {
    super::bulk::resend(db, user_id, &recipe_id)?;
  }
  Ok(made)
}

async fn write(db: &mut MutexGuard<'_, Db>, user_id: &Uid, plan: Plan) -> InfuResult<Made> {
  // Every new work item has the same definition and nothing inheriting from it, so checking one checks them all.
  if let Some(first) = plan.items.first() {
    validate_archetype(db, first)?;
  }

  let staleness = super::StalenessWatch::before_fields(db, user_id, &plan.items);
  for item in &plan.items {
    db.item.add(item.clone()).await?;
  }
  // The new work items are attachments: each holder's attachment snapshot is sent to the views
  // of the container it is in, all in one flush.
  let mut deltas = HashMap::new();
  let holders = plan.items.iter().filter_map(|item| item.parent_id.clone()).collect::<HashSet<_>>();
  for holder in &holders {
    if let Some(container_id) = maybe_container_id_for_attachment_parent(db, holder)? {
      let mut delta = Default::default();
      add_attachment_snapshot_delta_for_parent(db, &mut delta, holder)?;
      merge_container_delta(&mut deltas, &container_id, delta);
    }
  }
  let _ = flush_container_sync_changes(db, user_id, deltas, HashSet::new());
  staleness.send_changes(db);
  let data_dir = db.item.data_dir().to_owned();
  let work_items = plan.items;
  for item in &work_items {
    item_added(&data_dir, item, None, false).await;
  }
  Ok(Made {
    ineligible: plan.ineligible,
    unwritable: plan.unwritable,
    ids: work_items.into_iter().map(|item| item.id).collect(),
    skipped: plan.skipped,
  })
}

/// Makes work items with `make`, under the lock, then queues the new ones if `run` is set. Queueing writes each work
/// item's status under the lock itself, so it can't happen in the same hold: the work items are written and sent to
/// views first, and a view briefly sees them unrun. The runner is looked up before anything is made, so a server that
/// can't run them refuses without adding any.
async fn make_then_queue(
  db: &Arc<tokio::sync::Mutex<Db>>,
  run: bool,
  make: impl AsyncFnOnce(&mut MutexGuard<'_, Db>) -> InfuResult<Made>,
) -> InfuResult<Option<String>> {
  let runner = if run { Some(runner()?) } else { None };
  let made = {
    let mut db = db.lock().await;
    make(&mut db).await?
  };
  let queued = match runner {
    Some(runner) if !made.ids.is_empty() => runner.enqueue(&made.ids).await,
    _ => 0,
  };
  Ok(Some(serde_json::to_string(&MadeResponse {
    count: made.ids.len(),
    ids: made.ids,
    unwritable: made.unwritable,
    ineligible: made.ineligible,
    skipped: made.skipped,
    queued,
  })?))
}

/// Applies a recipe to a target, and queues what it made when asked.
pub(in crate::web::routes::command) async fn handle_apply_recipe(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to apply a recipe.")?;
  let request: ApplyRequest = serde_json::from_str(json_data)?;
  let to = request.target;
  if request.preview {
    let db = db.lock().await;
    let preview = preview_apply(&db, &session.user_id, &request.recipe_id, &to)?;
    return Ok(Some(serde_json::to_string(&preview)?));
  }
  make_then_queue(db, request.run, async |db| make_instances(db, &session.user_id, &request.recipe_id, &to).await).await
}

/// Fills like a work item and queues the new instances when requested.
pub(in crate::web::routes::command) async fn handle_fill_like(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to fill like a work item.")?;
  let request: FillLikeRequest = serde_json::from_str(json_data)?;
  let field = request.field.as_deref();
  if request.preview {
    let db = db.lock().await;
    let preview = preview_fill_like(&db, &session.user_id, &request.id, field)?;
    return Ok(Some(serde_json::to_string(&preview)?));
  }
  make_then_queue(db, request.run, async |db| fill_like(db, &session.user_id, &request.id, field).await).await
}

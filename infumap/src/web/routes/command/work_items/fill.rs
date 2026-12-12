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

//! Making work items in many places at once: a recipe applied to a target given at the time (a column of a table, the
//! items of a container, or items picked one by one), or a work item filled like itself into the places beside it.
//!
//! Making work items never runs them. The callers queue the new ones only when asked to, so applying without running,
//! as a choice or later as a recipe's setting, needs nothing more than not asking. Nothing queues unrun instances on
//! its own (no scan, no write hook): running stays something asked for.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infusdk::item::work::WorkFields;
use infusdk::item::{
  ArrangeAlgorithm, Item, ItemType, RelationshipToParent, is_attachments_item_type, is_container_item_type,
};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use serde::{Deserialize, Serialize};
use tokio::sync::MutexGuard;

use super::super::chat::{Access, Grant, readable_children_in_display_order};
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

/// Where a recipe is applied, as named by its caller.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::web::routes::command) enum ApplyTo {
  /// Column `column` of a table, counted as a work item's column input counts: the row items are 0, the table's first
  /// attachment column 1. In every row, or only in `rows`.
  Column { table: Uid, column: usize, rows: Option<Vec<Uid>> },
  /// Each item in a page or composite, each getting an attached work item.
  Container(Uid),
  /// Each of these items, each getting an attached work item.
  Items(Vec<Uid>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApplyTargetRequest {
  table_id: Option<Uid>,
  column: Option<usize>,
  row_ids: Option<Vec<Uid>>,
  container_id: Option<Uid>,
  item_ids: Option<Vec<Uid>>,
}

impl ApplyTargetRequest {
  fn apply_to(self) -> InfuResult<ApplyTo> {
    match self {
      ApplyTargetRequest {
        table_id: Some(table),
        column: Some(column),
        row_ids,
        container_id: None,
        item_ids: None,
      } => Ok(ApplyTo::Column { table, column, rows: row_ids }),
      ApplyTargetRequest { table_id: None, column: None, row_ids: None, container_id: Some(id), item_ids: None } => {
        Ok(ApplyTo::Container(id))
      }
      ApplyTargetRequest { table_id: None, column: None, row_ids: None, container_id: None, item_ids: Some(ids) } => {
        Ok(ApplyTo::Items(ids))
      }
      _ => Err(
        "The target is a 'tableId' with a 'column' (and optionally 'rowIds'), a 'containerId', or 'itemIds'.".into(),
      ),
    }
  }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApplyRequest {
  recipe_id: Uid,
  target: ApplyTargetRequest,
  /// Queue the new work items once they are made.
  #[serde(default)]
  run: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FillLikeRequest {
  /// The work item to copy.
  id: Uid,
  /// Queue the new work items once they are made.
  #[serde(default)]
  run: bool,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct MadeResponse {
  /// The work items added.
  count: usize,
  /// Places that already had one: a cell holding anything, or an item with such a work item attached.
  skipped: usize,
  /// How many of the new work items were queued.
  queued: usize,
}

/// What making work items did: the new work items, in the order of their places, and the places skipped.
#[derive(Debug, PartialEq)]
pub(in crate::web::routes::command) struct Made {
  pub ids: Vec<Uid>,
  pub skipped: usize,
  pub unwritable: usize,
}

/// Where work items are made.
enum Target<'a> {
  /// The cell `slot` (attachment `slot` of each row, column `slot + 1`) of every row of a table, or of those given.
  Column { table: &'a Item, slot: usize, rows: Option<Vec<&'a Item>> },
  /// An attachment of each item in a container.
  Container(&'a Item),
  /// An attachment of each of these items.
  Items(Vec<&'a Item>),
}

/// What the work items made are, and which work items already there count as one of them.
struct Making<'a> {
  definition: WorkFields,
  width_gr: i64,
  /// When applying, the recipe: an item with any work item using it attached already has one, whatever that work item
  /// sets itself. When filling, None: only a work item defined the same way counts.
  recipe: Option<&'a Uid>,
  /// When filling, the item the work item copied is on: where the fill comes from, so neither filled nor skipped.
  source_holder: Option<&'a Uid>,
}

impl Making<'_> {
  fn is_one(&self, work: &WorkFields) -> bool {
    match self.recipe {
      Some(recipe) => work.archetype_id.as_ref() == Some(recipe),
      None => WorkFields { run: None, ..work.clone() } == self.definition,
    }
  }

  fn is_source_holder(&self, item: &Item) -> bool {
    self.source_holder == Some(&item.id)
  }
}

/// A row's attachment slots in order: the placeholder's id for an empty cell, else None.
struct Slot {
  ordering: Vec<u8>,
  placeholder: Option<Uid>,
}

fn slots(db: &Db, item: &Item) -> Vec<Slot> {
  let mut attachments = db.item.get_attachments(&item.id).unwrap_or_default();
  attachments.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
  attachments
    .into_iter()
    .map(|attachment| Slot {
      ordering: attachment.ordering.clone(),
      placeholder: (attachment.item_type == ItemType::Placeholder).then(|| attachment.id.clone()),
    })
    .collect()
}

/// A table, or a page laid out as one: its children are rows, and their attachments its cells.
pub(super) fn is_tabular(item: &Item) -> bool {
  item.item_type == ItemType::Table
    || (item.item_type == ItemType::Page && item.arrange_algorithm == Some(ArrangeAlgorithm::Table))
}

/// Whether `item` already has one of the work items being made attached.
fn has_one(db: &Db, item: &Item, making: &Making) -> bool {
  db.item.get_attachments(&item.id).unwrap_or_default().iter().any(|attachment| {
    attachment.item_type == ItemType::Work && attachment.work.as_ref().is_some_and(|work| making.is_one(work))
  })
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

/// The items to add (placeholders first where a cell needs gaps filled before it), the placeholders the new work items
/// take the place of, and how many places were skipped.
struct Plan {
  unwritable: usize,
  items: Vec<Item>,
  replaced: Vec<Uid>,
  skipped: usize,
}

impl Plan {
  fn added(&self) -> usize {
    self.items.iter().filter(|item| item.item_type == ItemType::Work).count()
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
  let at_end = |holder: &Item| new_ordering_within(slots(db, holder).last().map(|slot| &slot.ordering), None);
  let refused = |item: &Item| super::answer_refusal(db, item).map(|refusal| refusal.into());
  let access = actor.grant.map(Grant::access).unwrap_or(Access { user_id, scope: None, granted: None });
  let mut result = Plan { unwritable: 0, items: Vec::new(), replaced: Vec::new(), skipped: 0 };
  match target {
    Target::Column { table, slot, rows } => {
      if !writable(table) || rows.as_ref().is_some_and(|rows| rows.iter().any(|row| !writable(row))) {
        return Err(denied.into());
      }
      if let Some(refusal) = refused(table) {
        return Err(refusal);
      }
      let rows = match rows {
        Some(rows) => rows.clone(),
        None => readable_children_in_display_order(db, &access, table).map_err(|e| e.message().to_owned())?,
      };
      for row in rows {
        // A link standing in for an item has no cells of its own.
        if !is_attachments_item_type(row.item_type) || making.is_source_holder(row) {
          continue;
        }
        if !writable(row) {
          result.unwritable += 1;
          continue;
        }
        let mut row_slots = slots(db, row);
        match row_slots.get(*slot) {
          Some(Slot { placeholder: Some(placeholder), ordering }) => {
            result.replaced.push(placeholder.clone());
            result.items.push(new_work(row, ordering.clone()));
          }
          // A cell holding anything (a work item, a result it was replaced with, a note) is left as it is.
          Some(_) => result.skipped += 1,
          None => {
            // As a drop on a cell past a row's last attachment does, placeholders fill the cells before it.
            while row_slots.len() < *slot {
              let ordering = new_ordering_within(row_slots.last().map(|slot| &slot.ordering), None);
              let mut placeholder = Item::new_placeholder(&row.id, ordering.clone());
              placeholder.owner_id = user_id.clone();
              row_slots.push(Slot { ordering, placeholder: Some(placeholder.id.clone()) });
              result.items.push(placeholder);
            }
            let ordering = new_ordering_within(row_slots.last().map(|slot| &slot.ordering), None);
            result.items.push(new_work(row, ordering));
          }
        }
      }
    }
    Target::Container(container) => {
      if !writable(container) {
        return Err(denied.into());
      }
      if let Some(refusal) = refused(container) {
        return Err(refusal);
      }
      for child in readable_children_in_display_order(db, &access, container).map_err(|e| e.message().to_owned())? {
        // A work item answers about something; another work item, or a link standing in for an item, isn't that.
        if !is_attachments_item_type(child.item_type) || making.is_source_holder(child) {
          continue;
        }
        if !writable(child) {
          result.unwritable += 1;
          continue;
        }
        if has_one(db, child, making) {
          result.skipped += 1;
        } else {
          result.items.push(new_work(child, at_end(child)));
        }
      }
    }
    Target::Items(items) => {
      for item in items {
        if !writable(item) {
          return Err(denied.into());
        }
        if let Some(refusal) = refused(item) {
          return Err(refusal);
        }
        if has_one(db, item, making) {
          result.skipped += 1;
        } else {
          result.items.push(new_work(item, at_end(item)));
        }
      }
    }
  }
  super::inputs::validate_placements(db, &access, &result.items, &result.replaced)?;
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
    ApplyTo::Column { table, column, rows } => {
      let table = own(db, user_id, table, "Table")?;
      if !is_tabular(table) {
        return Err(format!("'{}' is not a table.", table.id).into());
      }
      let columns = table.table_columns.as_ref().map_or(0, |columns| columns.len());
      if *column == 0 {
        return Err("Column 0 is the rows' own items: apply to an attachment column, 1 or more.".into());
      }
      if *column >= columns {
        return Err(format!("There is no column {column}: the table's columns are 0 to {}.", columns - 1).into());
      }
      let rows = match rows {
        None => None,
        Some(rows) => {
          let mut seen = HashSet::new();
          let mut found = Vec::new();
          for id in rows.iter().filter(|id| seen.insert(*id)) {
            let row = own(db, user_id, id, "Row")?;
            if row.parent_id.as_ref() != Some(&table.id) || row.relationship_to_parent != RelationshipToParent::Child {
              return Err(format!("'{id}' is not a row of the table.").into());
            }
            found.push(row);
          }
          Some(found)
        }
      };
      Target::Column { table, slot: column - 1, rows }
    }
    ApplyTo::Container(id) => {
      let container = own(db, user_id, id, "Container")?;
      if !is_container_item_type(container.item_type) {
        return Err(format!("'{id}' is not a page or composite.").into());
      }
      // Each row's attachment goes in a cell, and which one is something only a column says.
      if is_tabular(container) {
        return Err(format!("'{id}' is a table: apply to one of its columns.").into());
      }
      Target::Container(container)
    }
    ApplyTo::Items(ids) => {
      if ids.is_empty() {
        return Err("Name at least one item to apply the recipe to.".into());
      }
      let mut seen = HashSet::new();
      let mut found = Vec::new();
      for id in ids.iter().filter(|id| seen.insert(*id)) {
        let item = own(db, user_id, id, "Item")?;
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
      Target::Items(found)
    }
  };
  Ok((recipe, target))
}

/// A work item using the recipe, setting nothing itself.
fn applying(recipe: &Item) -> Making<'_> {
  Making {
    definition: WorkFields { archetype_id: Some(recipe.id.clone()), ..WorkFields::default() },
    width_gr: recipe.spatial_width_gr.unwrap_or(8 * GRID_SIZE),
    recipe: Some(&recipe.id),
    source_holder: None,
  }
}

/// Where a work item is, as the places to fill like it: a table cell fills its column; an attachment of anything else
/// fills the container that thing is in.
fn fill_target<'a>(db: &'a Db, source: &Item) -> InfuResult<Target<'a>> {
  let not_placed = "Attach the work item to an item first (a table cell, or an item on a page).";
  if source.relationship_to_parent != RelationshipToParent::Attachment {
    return Err(not_placed.into());
  }
  let holder = source.parent_id.as_ref().and_then(|id| db.item.get(id).ok()).ok_or(not_placed)?;
  let container = holder.parent_id.as_ref().and_then(|id| db.item.get(id).ok()).ok_or(not_placed)?;
  if holder.relationship_to_parent != RelationshipToParent::Child || !is_container_item_type(container.item_type) {
    return Err(not_placed.into());
  }
  // A page laid out as a table has cells as a table does: filling its items one attachment past their last would put
  // the copies in different columns from row to row.
  if is_tabular(container) {
    let slot = slots(db, holder).iter().position(|slot| slot.ordering == source.ordering).ok_or(not_placed)?;
    return Ok(Target::Column { table: container, slot, rows: None });
  }
  Ok(Target::Container(container))
}

/// The work item to fill like, what its copies are, and where they go. A copy is the source's own definition: the same
/// recipe, if it uses one, and everything it sets itself, overrides included, without its run or answer. The source is
/// never made an archetype, so it stays a work item like the others.
fn resolve_fill<'a>(db: &'a Db, user_id: &Uid, source_id: &Uid) -> InfuResult<(Making<'a>, Target<'a>)> {
  let source = own(db, user_id, source_id, "Work item")?;
  if source.item_type != ItemType::Work {
    return Err(format!("Work item '{source_id}' was not found.").into());
  }
  if is_recipe(source) {
    return Err("This is a recipe, which never runs: apply it rather than fill like it.".into());
  }
  let work = source.work.clone().unwrap_or_default();
  let making = Making {
    definition: WorkFields { run: None, recipe: false, ..work },
    width_gr: source.spatial_width_gr.unwrap_or(8 * GRID_SIZE),
    recipe: None,
    source_holder: source.parent_id.as_ref(),
  };
  Ok((making, fill_target(db, source)?))
}

/// What applying a recipe or filling would do, worked out without writing anything.
pub(in crate::web::routes::command) struct Preview {
  /// The table, for a column; the container; None for items picked one by one.
  pub container_id: Option<Uid>,
  /// For a column: its name, or its number counted as a column input counts when unnamed.
  pub column: Option<String>,
  pub added: usize,
  pub unwritable: usize,
  pub skipped: usize,
}

fn preview(db: &Db, actor: &PlacementAccess, making: &Making, target: &Target) -> InfuResult<Preview> {
  let plan = plan(db, actor, making, target)?;
  let (container_id, column) = match target {
    Target::Column { table, slot, .. } => {
      let name = table
        .table_columns
        .as_ref()
        .and_then(|columns| columns.get(slot + 1))
        .map(|column| column.name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{}", slot + 1));
      (Some(table.id.clone()), Some(name))
    }
    Target::Container(container) => (Some(container.id.clone()), None),
    Target::Items(_) => (None, None),
  };
  Ok(Preview { container_id, column, unwritable: plan.unwritable, added: plan.added(), skipped: plan.skipped })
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
) -> InfuResult<Preview> {
  let actor = actor.into();
  let user_id = &actor.user_id;
  let (making, target) = resolve_fill(db, user_id, source_id)?;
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
) -> InfuResult<Made> {
  let actor = actor.into();
  let user_id = &actor.user_id;
  let (plan, recipe_id) = {
    let (making, target) = resolve_fill(db, user_id, source_id)?;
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
  if let Some(first) = plan.items.iter().find(|item| item.item_type == ItemType::Work) {
    validate_archetype(db, first)?;
  }

  for id in &plan.replaced {
    db.item.remove(id).await?;
  }
  for item in &plan.items {
    db.item.add(item.clone()).await?;
  }
  // The new work items, and any placeholders, are attachments: each holder's attachment snapshot is sent to the views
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
  let data_dir = db.item.data_dir().to_owned();
  let work_items = plan.items.into_iter().filter(|item| item.item_type == ItemType::Work).collect::<Vec<_>>();
  for item in &work_items {
    item_added(&data_dir, item, None, false).await;
  }
  Ok(Made {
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
  Ok(Some(serde_json::to_string(&MadeResponse { count: made.ids.len(), skipped: made.skipped, queued })?))
}

/// Applies a recipe to a target, and queues what it made when asked.
pub(in crate::web::routes::command) async fn handle_apply_recipe(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to apply a recipe.")?;
  let request: ApplyRequest = serde_json::from_str(json_data)?;
  let to = request.target.apply_to()?;
  make_then_queue(db, request.run, async |db| make_instances(db, &session.user_id, &request.recipe_id, &to).await).await
}

/// Fills like a work item, and queues what it made when asked. Also serves `fill-work-item`, the client's name for it
/// until its button is replaced.
pub(in crate::web::routes::command) async fn handle_fill_like(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to fill like a work item.")?;
  let request: FillLikeRequest = serde_json::from_str(json_data)?;
  make_then_queue(db, request.run, async |db| fill_like(db, &session.user_id, &request.id).await).await
}

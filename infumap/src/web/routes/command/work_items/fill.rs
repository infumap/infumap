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

use infusdk::item::table_row::{RowCell, TableRow};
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
  Column {
    table: Uid,
    column: usize,
    rows: Option<Vec<Uid>>,
  },
  /// Each item in a page or composite, each getting an attached work item.
  Container(Uid),
  /// Each of these items, each getting an attached work item.
  Items(Vec<Uid>),
  ContainerField {
    container: Uid,
    field: String,
  },
  ItemsField {
    items: Vec<Uid>,
    field: String,
  },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApplyTargetRequest {
  field: Option<String>,
  table_id: Option<Uid>,
  column: Option<usize>,
  row_ids: Option<Vec<Uid>>,
  container_id: Option<Uid>,
  item_ids: Option<Vec<Uid>>,
}

impl ApplyTargetRequest {
  fn apply_to(self) -> InfuResult<ApplyTo> {
    match (self.table_id, self.column, self.row_ids, self.container_id, self.item_ids, self.field) {
      (Some(table), Some(column), rows, None, None, None) => Ok(ApplyTo::Column { table, column, rows }),
      (None, None, None, Some(id), None, None) => Ok(ApplyTo::Container(id)),
      (None, None, None, None, Some(ids), None) => Ok(ApplyTo::Items(ids)),
      (None, None, None, Some(container), None, Some(field)) => Ok(ApplyTo::ContainerField { container, field }),
      (None, None, None, None, Some(items), Some(field)) => Ok(ApplyTo::ItemsField { items, field }),
      _ => Err(
        "Choose a tableId with column and optional rowIds, or containerId or itemIds with an optional field.".into(),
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
  ids: Vec<Uid>,
  unwritable: usize,
  ineligible: usize,
  /// The work items added.
  count: usize,
  /// Occupied fields or cells, or items with matching work for an unnamed destination.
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

/// Where work items are made.
enum Target<'a> {
  /// A zero-based column in every row of a table, or only the rows given.
  Column { table: &'a Item, column: usize, rows: Option<Vec<&'a Item>> },
  /// An attachment of each item in a container.
  Container(&'a Item, Option<String>),
  /// An attachment of each of these items.
  Items(Vec<&'a Item>, Option<String>),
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
      None => WorkFields { run: None, sources_changed: false, ..work.clone() } == self.definition,
    }
  }

  fn is_source_holder(&self, item: &Item) -> bool {
    self.source_holder == Some(&item.id)
  }
}

fn ordered_attachments<'a>(db: &'a Db, item: &Item) -> InfuResult<Vec<&'a Item>> {
  let mut attachments = db.item.get_attachments(&item.id)?;
  attachments.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
  Ok(attachments)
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
  ineligible: usize,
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
  let at_end = |holder: &Item| -> InfuResult<Vec<u8>> {
    Ok(new_ordering_within(ordered_attachments(db, holder)?.last().map(|item| &item.ordering), None))
  };
  let refused = |item: &Item| super::answer_refusal(db, item).map(|refusal| refusal.into());
  let access = actor.grant.map(Grant::access).unwrap_or(Access { user_id, scope: None, granted: None });
  let mut result = Plan { ineligible: 0, unwritable: 0, items: Vec::new(), replaced: Vec::new(), skipped: 0 };
  let attach = |result: &mut Plan, holder: &Item, field: Option<&str>| -> InfuResult<()> {
    if let Some(name) = field {
      // Occupancy belongs to the attachment, including an unrun work item, a
      // blank value or a detached result. The recipe is irrelevant here.
      let values = ordered_attachments(db, holder)?;
      if values.iter().any(|a| a.field.as_ref().is_some_and(|f| f.eq_ignore_ascii_case(name))) {
        result.skipped += 1;
      } else {
        let mut item = new_work(holder, new_ordering_within(values.last().map(|a| &a.ordering), None));
        item.field = Some(name.to_owned());
        result.items.push(item);
      }
    } else if has_one(db, holder, making) {
      result.skipped += 1;
    } else {
      result.items.push(new_work(holder, at_end(holder)?));
    }
    Ok(())
  };
  match target {
    Target::Column { table, column, rows } => {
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
        if making.is_source_holder(row) {
          continue;
        }
        if !is_attachments_item_type(row.item_type) {
          result.ineligible += 1;
          continue;
        }
        if !writable(row) {
          result.unwritable += 1;
          continue;
        }
        let attachments = ordered_attachments(db, row)?;
        let mapping = TableRow::from_items(table, row, row, &attachments, column + 1)?;
        match mapping.cells[*column] {
          RowCell::Replace(id) => {
            result.replaced.push(id.clone());
            result.items.push(new_work(row, db.item.get(id)?.ordering.clone()));
          }
          RowCell::Attachment(_) | RowCell::Row(_) => result.skipped += 1,
          RowCell::Append { gaps } => {
            let mut ordering = new_ordering_within(attachments.last().map(|item| &item.ordering), None);
            for _ in 0..gaps {
              let mut placeholder = Item::new_placeholder(&row.id, ordering);
              placeholder.owner_id = user_id.clone();
              ordering = new_ordering_within(Some(&placeholder.ordering), None);
              result.items.push(placeholder);
            }
            result.items.push(new_work(row, ordering));
          }
          RowCell::Field(name) => {
            let mut work = new_work(row, new_ordering_within(attachments.last().map(|item| &item.ordering), None));
            work.field = Some(name.to_owned());
            result.items.push(work);
          }
        }
      }
    }
    Target::Container(container, field) => {
      if !writable(container) {
        return Err(denied.into());
      }
      if let Some(refusal) = refused(container) {
        return Err(refusal);
      }
      for child in readable_children_in_display_order(db, &access, container).map_err(|e| e.message().to_owned())? {
        // A work item answers about something; another work item, or a link standing in for an item, isn't that.
        if making.is_source_holder(child) {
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
        attach(&mut result, child, field.as_deref())?;
      }
    }
    Target::Items(items, field) => {
      for item in items {
        if !writable(item) {
          return Err(denied.into());
        }
        if let Some(refusal) = refused(item) {
          return Err(refusal);
        }
        attach(&mut result, item, field.as_deref())?;
      }
    }
  }
  db.item.validate_field_writes(&result.items)?;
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
  let field = match to {
    ApplyTo::ContainerField { field, .. } | ApplyTo::ItemsField { field, .. } => {
      let name = field.trim();
      if name.is_empty() {
        return Err("Give a nonempty output field name.".into());
      }
      Some(name.to_owned())
    }
    _ => None,
  };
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
      Target::Column { table, column: *column, rows }
    }
    ApplyTo::Container(id) | ApplyTo::ContainerField { container: id, .. } => {
      let container = own(db, user_id, id, "Container")?;
      if !is_container_item_type(container.item_type) {
        return Err(format!("'{id}' is not a page, table or composite.").into());
      }
      if field.is_none() && is_tabular(container) {
        return Err(format!("'{id}' is a table: apply to one of its columns.").into());
      }
      Target::Container(container, field)
    }
    ApplyTo::Items(ids) | ApplyTo::ItemsField { items: ids, .. } => {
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
      Target::Items(found, field)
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

/// Named work fills the same field across the container. Unnamed work follows
/// its column in a table and its definition on other containers.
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
  // A named output follows its holder, even in a table with no matching binding.
  if let Some(field) = &source.field {
    return Ok(Target::Container(container, Some(field.clone())));
  }
  // A page laid out as a table has cells as a table does: filling its items one attachment past their last would put
  // the copies in different columns from row to row.
  if is_tabular(container) {
    let attachments = ordered_attachments(db, holder)?;
    let mapping = TableRow::from_items(
      container,
      holder,
      holder,
      &attachments,
      container.table_columns.as_ref().map_or(1, Vec::len) + attachments.len(),
    )?;
    let column = mapping.cells.iter().position(|cell| *cell == RowCell::Attachment(&source.id)).ok_or(not_placed)?;
    return Ok(Target::Column { table: container, column, rows: None });
  }
  Ok(Target::Container(container, None))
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
    definition: WorkFields { run: None, sources_changed: false, recipe: false, ..work },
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
  /// Resolved column including its number for the chat preview.
  pub column: Option<String>,
  pub added: usize,
  pub field: Option<String>,
  pub ineligible: usize,
  pub unwritable: usize,
  pub skipped: usize,
}

fn preview(db: &Db, actor: &PlacementAccess, making: &Making, target: &Target) -> InfuResult<Preview> {
  let plan = plan(db, actor, making, target)?;
  let (container_id, column) = match target {
    Target::Column { table, column, .. } => {
      (Some(table.id.clone()), Some(super::super::chat::column::label(table, *column)))
    }
    Target::Container(container, _) => (Some(container.id.clone()), None),
    Target::Items(..) => (None, None),
  };
  let field = match target {
    Target::Container(_, field) | Target::Items(_, field) => field.clone(),
    _ => None,
  };
  Ok(Preview {
    container_id,
    column,
    field,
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

  let staleness = super::StalenessWatch::before_fields(db, user_id, &plan.items);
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
  staleness.send_changes(db);
  let data_dir = db.item.data_dir().to_owned();
  let work_items = plan.items.into_iter().filter(|item| item.item_type == ItemType::Work).collect::<Vec<_>>();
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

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

//! Fill: one work item made into many, one for each row of a table column or each item in a container, all inheriting
//! the same recipe. This is how a question is asked of every filing.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infusdk::item::work::WorkFields;
use infusdk::item::{Item, ItemType, RelationshipToParent, is_attachments_item_type, is_container_item_type};
use infusdk::util::geometry::Vector;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use serde::{Deserialize, Serialize};
use tokio::sync::MutexGuard;

use super::super::chat::{Access, readable_children_in_display_order};
use super::super::item_ops::item_added;
use super::super::{
  add_attachment_snapshot_delta_for_parent, flush_container_sync_changes, maybe_container_id_for_attachment_parent,
  merge_container_delta,
};
use super::validate_archetype;
use crate::ai::search_eligibility::is_in_trash;
use crate::storage::db::Db;
use crate::storage::db::session::Session;
use crate::util::ordering::new_ordering_within;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FillRequest {
  /// The work item to fill from.
  id: Uid,
  /// Fill every item in this container, instead of where the work item is.
  container_id: Option<Uid>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(in crate::web::routes::command) struct FillResponse {
  /// The work items added.
  pub count: usize,
  /// Places that already had one: a filled cell, or an item with a work item of the same recipe attached.
  pub skipped: usize,
}

/// Where a fill puts work items.
enum Target<'a> {
  /// The cell `slot` (attachment `slot` of each row, column `slot + 1`) of every row of a table.
  Column { table: &'a Item, slot: usize },
  /// An attachment of each item in a container.
  Container(&'a Item),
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

/// Where the source is, as a fill target: a table cell fills its column; an attachment of anything else fills the
/// container that thing is in.
fn target_of<'a>(db: &'a Db, source: &Item) -> InfuResult<Target<'a>> {
  let not_placed =
    "Attach the work item to an item first (a table cell, or an item on a page), or name a container to fill.";
  if source.relationship_to_parent != RelationshipToParent::Attachment {
    return Err(not_placed.into());
  }
  let holder = source.parent_id.as_ref().and_then(|id| db.item.get(id).ok()).ok_or(not_placed)?;
  let container = holder.parent_id.as_ref().and_then(|id| db.item.get(id).ok()).ok_or(not_placed)?;
  if holder.relationship_to_parent != RelationshipToParent::Child || !is_container_item_type(container.item_type) {
    return Err(not_placed.into());
  }
  if container.item_type == ItemType::Table {
    let slot = slots(db, holder).iter().position(|slot| slot.ordering == source.ordering).ok_or(not_placed)?;
    return Ok(Target::Column { table: container, slot });
  }
  Ok(Target::Container(container))
}

/// Whether `item` already has a work item like the ones a fill makes attached: one defined as `definition` is.
fn has_work_item_like(db: &Db, item: &Item, definition: &WorkFields) -> bool {
  db.item.get_attachments(&item.id).unwrap_or_default().iter().any(|attachment| {
    attachment.item_type == ItemType::Work
      && attachment.work.as_ref().is_some_and(|work| &WorkFields { run: None, ..work.clone() } == definition)
  })
}

/// What each work item a fill makes is defined as. Only a recipe can be inherited from, so the source never becomes an
/// archetype: a source that uses a recipe gives work items that use the same one, and a source with its own recipe
/// gives copies of what it sets itself. What a source using a recipe sets itself (an override of the inputs for its
/// own cell, say) is usually particular to it, so it isn't carried over, as the client's copies don't carry it.
fn definition(source: &Item) -> WorkFields {
  match source.work.as_ref() {
    Some(work) if work.archetype_id.is_some() => {
      WorkFields { archetype_id: work.archetype_id.clone(), ..WorkFields::default() }
    }
    Some(work) => WorkFields { run: None, recipe: false, ..work.clone() },
    None => WorkFields::default(),
  }
}

/// The items to add (placeholders first where a cell needs gaps filled before it), the placeholders the new work items
/// take the place of, and how many places were skipped.
struct Plan {
  items: Vec<Item>,
  replaced: Vec<Uid>,
  added: usize,
  skipped: usize,
}

fn plan(db: &Db, user_id: &Uid, source: &Item, target: &Target) -> InfuResult<Plan> {
  let definition = definition(source);
  let width_gr = source.spatial_width_gr.unwrap_or(8 * infusdk::util::geometry::GRID_SIZE);
  let new_work = |holder: &Item, ordering: Vec<u8>| {
    let mut item = Item::new_work(
      &holder.id,
      ordering,
      Vector { x: 0, y: 0 },
      width_gr,
      RelationshipToParent::Attachment,
      definition.clone(),
    );
    item.owner_id = user_id.clone();
    item
  };
  let into = match target {
    Target::Column { table, .. } => table,
    Target::Container(container) => container,
  };
  if let Some(refusal) = super::answer_refusal(db, into) {
    return Err(refusal.into());
  }
  let access = Access { user_id, scope: None, granted: None };
  let mut result = Plan { items: Vec::new(), replaced: Vec::new(), added: 0, skipped: 0 };
  match target {
    Target::Column { table, slot } => {
      for row in readable_children_in_display_order(db, &access, table).map_err(|e| e.message().to_owned())? {
        // The source's own place isn't one that "already had one": it is where the fill comes from.
        if !is_attachments_item_type(row.item_type) || source.parent_id.as_ref() == Some(&row.id) {
          continue;
        }
        let mut row_slots = slots(db, row);
        match row_slots.get(*slot) {
          Some(Slot { placeholder: Some(placeholder), ordering }) => {
            result.replaced.push(placeholder.clone());
            result.items.push(new_work(row, ordering.clone()));
          }
          Some(_) => {
            result.skipped += 1;
            continue;
          }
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
        result.added += 1;
      }
    }
    Target::Container(container) => {
      for child in readable_children_in_display_order(db, &access, container).map_err(|e| e.message().to_owned())? {
        // A work item answers about something; another work item, or a link standing in for an item, isn't that.
        if !is_attachments_item_type(child.item_type)
          || child.item_type == ItemType::Work
          || source.parent_id.as_ref() == Some(&child.id)
        {
          continue;
        }
        if has_work_item_like(db, child, &definition) {
          result.skipped += 1;
          continue;
        }
        let ordering = new_ordering_within(slots(db, child).last().map(|slot| &slot.ordering), None);
        result.items.push(new_work(child, ordering));
        result.added += 1;
      }
    }
  }
  Ok(result)
}

/// Fills from a work item: an inheriting work item in every empty cell of its table column, or attached to every item
/// in its container (or the container named), skipping places that already have one.
pub(in crate::web::routes::command) async fn handle_fill_work_item(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to fill from a work item.")?;
  let request: FillRequest = serde_json::from_str(json_data)?;
  let mut db = db.lock().await;
  let response = fill(&mut db, &session.user_id, &request.id, request.container_id.as_ref()).await?;
  Ok(Some(serde_json::to_string(&response)?))
}

/// What a fill would do, worked out without writing anything: where, and how many it would add and skip.
pub(in crate::web::routes::command) struct FillPreview {
  /// The container whose items get work items: the table, for a column.
  pub container_id: Uid,
  /// For a column: its name, or its number counted from 1 when unnamed.
  pub column: Option<String>,
  pub added: usize,
  pub skipped: usize,
}

pub(in crate::web::routes::command) fn preview_fill(
  db: &Db,
  user_id: &Uid,
  source_id: &Uid,
  container_id: Option<&Uid>,
) -> InfuResult<FillPreview> {
  let (source, target) = resolve(db, user_id, source_id, container_id)?;
  let plan = plan(db, user_id, source, &target)?;
  let (container, column) = match target {
    Target::Column { table, slot } => {
      let name = table
        .table_columns
        .as_ref()
        .and_then(|columns| columns.get(slot + 1))
        .map(|column| column.name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{}", slot + 2));
      (table, Some(name))
    }
    Target::Container(container) => (container, None),
  };
  Ok(FillPreview { container_id: container.id.clone(), column, added: plan.added, skipped: plan.skipped })
}

/// The work item to fill from, and where it fills.
fn resolve<'a>(
  db: &'a Db,
  user_id: &Uid,
  source_id: &Uid,
  container_id: Option<&Uid>,
) -> InfuResult<(&'a Item, Target<'a>)> {
  let own = |id: &Uid| db.item.get(id).ok().filter(|item| &item.owner_id == user_id);
  let source = own(source_id)
    .filter(|item| is_uid(source_id) && item.item_type == ItemType::Work)
    .ok_or(format!("Work item '{}' was not found.", source_id))?;
  if is_in_trash(db, source) {
    return Err("The work item is in the trash.".into());
  }
  if super::is_recipe(source) {
    return Err("This is a recipe, which never runs: fill from a work item that uses it.".into());
  }
  let target = match container_id {
    None => target_of(db, source)?,
    Some(container_id) => {
      let container = own(container_id)
        .filter(|item| is_uid(container_id) && is_container_item_type(item.item_type))
        .ok_or(format!("Container '{}' was not found.", container_id))?;
      match target_of(db, source) {
        Ok(Target::Column { table, slot }) if table.id == container.id => Target::Column { table, slot },
        // Which column of a table to fill isn't something a container says: the work item's own cell does.
        _ if container.item_type == ItemType::Table => {
          return Err("To fill a table column, put the work item in a cell of that column and fill from it.".into());
        }
        _ => Target::Container(container),
      }
    }
  };
  Ok((source, target))
}

pub(in crate::web::routes::command) async fn fill(
  db: &mut MutexGuard<'_, Db>,
  user_id: &Uid,
  source_id: &Uid,
  container_id: Option<&Uid>,
) -> InfuResult<FillResponse> {
  let (source, target) = resolve(db, user_id, source_id, container_id)?;
  let plan = plan(db, user_id, source, &target)?;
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
  // of the container it is in.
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
  for item in plan.items.iter().filter(|item| item.item_type == ItemType::Work) {
    item_added(&data_dir, item, None, false).await;
  }
  Ok(FillResponse { count: plan.added, skipped: plan.skipped })
}

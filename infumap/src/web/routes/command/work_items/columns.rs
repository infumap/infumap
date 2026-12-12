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

//! Column inputs follow their cells. A work item reading a table's column names it by position, so when a column
//! change moves cells (Insert column, Delete column, a chat's `columns`), every work item reading that table is
//! remapped with the same mapping as the cells, as a table's sort column is (`remapSortColumn` in the client). A
//! heading-only change moves no cells, so it remaps nothing.
//!
//! This is done on the server, for every work item of the user, rather than by the client for the ones it has loaded:
//! a work item can read a table from any page, loaded or not, and only the server can carry a run's recipe stamp over,
//! so a column that only changed its number doesn't make the answers that read it out of date.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infusdk::item::work::WorkInput;
use infusdk::item::{Item, ItemType, is_container_item_type};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use serde::Deserialize;

use super::super::item_ops::write_item_update;
use super::super::{flush_container_sync_changes, insert_sync_ack};
use super::recipe::{Sourced, effective_recipe, inheritors};
use super::stale::recipe_stamp;
use crate::storage::db::Db;
use crate::storage::db::session::Session;

/// The work items whose inputs, or whose runs' recipe stamps, change when the columns of `table_id` move: `map` gives
/// the new number of each old column (counted as column inputs count, the row items 0), or None for one deleted, and
/// `name` the name of an old column. Each is returned as it will be, in no particular order, for the caller to write.
///
/// A deleted column's readers get a `DeletedColumn` input, and their runs' stamps are left: reading nothing they can
/// read, they are out of date until another column is chosen. Trashed work items are remapped too, so one restored
/// reads what it read before.
pub(in crate::web::routes::command) fn remap_column_inputs(
  db: &Db,
  owner_id: &Uid,
  table_id: &Uid,
  map: impl Fn(usize) -> Option<usize>,
  name: impl Fn(usize) -> String,
) -> Vec<Item> {
  let reads_table = |item: &Item| {
    item.item_type == ItemType::Work
      && item.work.as_ref().and_then(|work| work.inputs.as_ref()).is_some_and(|inputs| {
        inputs.iter().any(|input| matches!(input, WorkInput::Column { table_id: id, .. } if id == table_id))
      })
  };
  let readers = db.item.user_items(owner_id).filter(|item| reads_table(item)).collect::<Vec<_>>();
  let mut changed: HashMap<Uid, Item> = HashMap::new();
  for reader in readers {
    let Some(inputs) = reader.work.as_ref().and_then(|work| work.inputs.as_ref()) else { continue };
    let mut deleted = false;
    let remapped = inputs
      .iter()
      .map(|input| match input {
        WorkInput::Column { table_id: id, index } if id == table_id => match map(*index as usize) {
          Some(now) => WorkInput::Column { table_id: id.clone(), index: now as i64 },
          None => {
            deleted = true;
            WorkInput::DeletedColumn { table_id: id.clone(), index: *index, name: name(*index as usize) }
          }
        },
        other => other.clone(),
      })
      .collect::<Vec<_>>();
    if &remapped == inputs {
      continue;
    }
    // The reader, and the work items that take their inputs from it: a recipe's instances.
    let mut users = vec![reader];
    users.extend(inheritors(db, owner_id, &reader.id));
    for user in users {
      let recipe = effective_recipe(db, user);
      if recipe.inputs.as_ref().map(|inputs| &inputs.from) != Some(&reader.id) {
        continue;
      }
      let mut item = changed.remove(&user.id).unwrap_or_else(|| user.clone());
      let Some(work) = item.work.as_mut() else { continue };
      if user.id == reader.id {
        work.inputs = Some(remapped.clone());
      }
      // The same cells, read by another number: a run that was up to date stays so.
      if !deleted
        && let Some(run) = work.run.as_mut()
        && run.recipe.as_ref() == Some(&recipe_stamp(&recipe))
      {
        let after = super::recipe::Recipe {
          inputs: Some(Sourced { value: remapped.clone(), from: reader.id.clone() }),
          ..recipe.clone()
        };
        run.recipe = Some(recipe_stamp(&after));
      }
      if item.work != user.work {
        changed.insert(user.id.clone(), item);
      }
    }
  }
  changed.into_values().collect()
}

/// The new number of each old column after `change`, as `remap_column_inputs` takes it.
pub(in crate::web::routes::command) fn column_map(change: &ColumnChange) -> impl Fn(usize) -> Option<usize> + use<> {
  let change = *change;
  move |column| match change {
    ColumnChange::Inserted(at) if column >= at => Some(column + 1),
    ColumnChange::Deleted(at) if column == at => None,
    ColumnChange::Deleted(at) if column > at => Some(column - 1),
    _ => Some(column),
  }
}

/// A change to a table's columns that moved its cells, as the client's column menu makes one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::web::routes::command) enum ColumnChange {
  /// A column inserted at this number: those from it on move one right.
  Inserted(usize),
  /// The column at this number deleted: those after it move one left.
  Deleted(usize),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemapRequest {
  table_id: Uid,
  permutation: Option<Vec<usize>>,
  inserted: Option<usize>,
  deleted: Option<usize>,
  /// The deleted column's name, as it was: the table may already be saved without it.
  deleted_name: Option<String>,
}

/// After the client's Insert column or Delete column has moved a table's cells: remaps the work items reading the
/// table's columns, and sends them to the views they are in. Returns how many changed.
pub(in crate::web::routes::command) async fn handle_remap_column_inputs(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to remap column inputs.")?;
  let request: RemapRequest = serde_json::from_str(json_data)?;
  let change = match (request.inserted, request.deleted, &request.permutation) {
    (Some(at), None, None) if at > 0 => Some(ColumnChange::Inserted(at)),
    (None, Some(at), None) if at > 0 => Some(ColumnChange::Deleted(at)),
    (None, None, Some(map))
      if map.first() == Some(&0)
        && map.iter().all(|&i| i < map.len())
        && map.iter().collect::<HashSet<_>>().len() == map.len() =>
    {
      None
    }
    _ => {
      return Err("Give a column to insert or delete after column 0, or a permutation keeping column 0 first.".into());
    }
  };
  let mut db = db.lock().await;
  let table = db
    .item
    .get(&request.table_id)
    .ok()
    .filter(|table| table.owner_id == session.user_id && is_container_item_type(table.item_type))
    .ok_or(format!("Table '{}' was not found.", request.table_id))?;
  let names = table.table_columns.iter().flatten().map(|column| column.name.trim().to_owned()).collect::<Vec<_>>();
  let deleted_name = request.deleted_name.map(|name| name.trim().to_owned());
  let name = |column: usize| deleted_name.clone().or_else(|| names.get(column).cloned()).unwrap_or_default();
  let shift = change.as_ref().map(column_map);
  let map = |index| match &shift {
    Some(shift) => shift(index),
    None => Some(request.permutation.as_ref().and_then(|map| map.get(index)).copied().unwrap_or(index)),
  };
  let changed = remap_column_inputs(&db, &session.user_id, &request.table_id, map, name);
  let count = changed.len();
  let mut deltas = HashMap::new();
  let mut follow_ups = Vec::new();
  for item in changed {
    let old = db.item.get(&item.id)?.clone();
    follow_ups.push(write_item_update(&mut db, &old, &item, &mut deltas).await?);
  }
  let sync_ack = flush_container_sync_changes(&mut db, &session.user_id, deltas, HashSet::new());
  drop(db);
  for follow_up in follow_ups {
    follow_up.queue();
  }
  let mut result = serde_json::Map::new();
  result.insert("count".to_owned(), count.into());
  insert_sync_ack(&mut result, sync_ack)?;
  Ok(Some(serde_json::to_string(&result)?))
}

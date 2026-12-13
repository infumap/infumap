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

//! Resolve a work item's single definition and find the instances of a shared recipe.

use std::collections::HashSet;

use infusdk::item::Item;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;

use crate::ai::search_eligibility::is_in_trash;
use crate::storage::db::Db;

pub fn definition_item<'a>(db: &'a Db, item: &'a Item) -> Result<&'a Item, String> {
  let work = item.work.as_ref().ok_or("Expected a work item.")?;
  work.validate_definition().map_err(|e| e.message().to_owned())?;
  let Some(id) = &work.archetype_id else { return Ok(item) };
  let recipe =
    db.item.get(id).ok().filter(|r| r.owner_id == item.owner_id).ok_or_else(|| format!("Recipe '{id}' is missing."))?;
  if !super::is_recipe(recipe) {
    return Err(format!("Item '{id}' is not a recipe."));
  }
  if is_in_trash(db, recipe) {
    return Err(format!("Recipe '{id}' is in the trash."));
  }
  Ok(recipe)
}

pub fn repair_hint(db: &Db, item: &Item) -> Option<String> {
  match definition_item(db, item) {
    Ok(source) => source.work.as_ref()?.repair_hint(),
    Err(reason) => Some(reason),
  }
}

pub fn validate_recipe_reference(db: &Db, item: &Item) -> InfuResult<()> {
  if item.work.is_some() {
    definition_item(db, item)?;
  }
  Ok(())
}

pub fn instances<'a>(db: &'a Db, recipe: &Item) -> Vec<&'a Item> {
  instances_of(db, &recipe.owner_id, [&recipe.id])
}

pub(super) fn instances_of<'a, 'b>(
  db: &'a Db,
  owner_id: &Uid,
  ids: impl IntoIterator<Item = &'b Uid>,
) -> Vec<&'a Item> {
  let ids: HashSet<_> = ids.into_iter().collect();
  db.item
    .user_items(owner_id)
    .filter(|item| {
      item.work.as_ref().and_then(|work| work.archetype_id.as_ref()).is_some_and(|id| ids.contains(id))
        && !is_in_trash(db, item)
    })
    .collect()
}

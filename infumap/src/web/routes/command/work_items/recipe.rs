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

//! A work item's effective recipe: each field read from the work item, else its archetype, else that one's archetype,
//! and so on. Archetypes let hundreds of work items share one definition, so changing the question is one edit.

use std::collections::{HashMap, HashSet};

use infusdk::item::work::{WorkAnswer, WorkInput, WorkModel};
use infusdk::item::{Item, ItemType};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;

use crate::ai::search_eligibility::is_in_trash;
use crate::storage::db::Db;

/// Why a work item can't inherit from one that isn't a recipe.
pub const NOT_A_RECIPE: &str = "Only a recipe can be inherited from, and that work item isn't one. Make it a recipe \
  first, or copy what it asks into this work item.";

/// The most archetypes above a work item. Chains this long are already hard to follow; the limit is there so a
/// mistake can't build one hundreds deep, as filling from a filled cell would if fill pointed at its source.
pub use infusdk::item::work::MAX_ARCHETYPE_DEPTH;

/// A field's value and the work item it was read from: the work item itself, or one of its archetypes.
#[derive(Clone, Debug, PartialEq)]
pub struct Sourced<T> {
  pub value: T,
  pub from: Uid,
}

/// Why reading up the archetype chain stopped short.
#[derive(Clone, Debug, PartialEq)]
pub enum ChainBreak {
  /// Deleted, or another user's, which looks the same.
  Missing(Uid),
  InTrash(Uid),
  NotWorkItem(Uid),
  /// Only a recipe may be inherited from. Writes refuse anything else, so this is an archetype that stopped being a
  /// recipe while only trashed work items inherited from it, one of which was then restored.
  NotRecipe(Uid),
  /// Writes refuse cycles, so only an archetype changed by something that skipped the check gets here.
  Cycle(Uid),
  TooDeep,
}

impl ChainBreak {
  pub fn message(&self) -> String {
    match self {
      ChainBreak::Missing(id) => format!("Archetype '{}' is missing.", id),
      ChainBreak::InTrash(id) => format!("Archetype '{}' is in the trash.", id),
      ChainBreak::NotWorkItem(id) => format!("Archetype '{}' is not a work item.", id),
      ChainBreak::NotRecipe(id) => format!("Archetype '{}' is not a recipe.", id),
      ChainBreak::Cycle(id) => format!("Archetype '{}' inherits from itself.", id),
      ChainBreak::TooDeep => format!("There are more than {} archetypes above this work item.", MAX_ARCHETYPE_DEPTH),
    }
  }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recipe {
  pub instruction: Option<Sourced<String>>,
  pub answer: Option<Sourced<WorkAnswer>>,
  pub inputs: Option<Sourced<Vec<WorkInput>>>,
  pub model: Option<Sourced<WorkModel>>,
  /// The archetypes read, nearest first.
  pub chain: Vec<Uid>,
  pub broken: Option<ChainBreak>,
}

impl Recipe {
  pub fn repair_hint(&self) -> Option<String> {
    if let Some(inputs) = &self.inputs {
      for (index, input) in inputs.value.iter().enumerate() {
        if let Some(hint) = input.repair_hint() {
          return Some(format!("workInputs[{index}] needs repair. {hint}"));
        }
      }
    }
    self.answer.as_ref()?.value.repair_hint()
  }
}

/// The archetype `id` names, as `owner_id` may use it.
fn archetype<'a>(db: &'a Db, owner_id: &Uid, id: &Uid) -> Result<&'a Item, ChainBreak> {
  let item = db.item.get(id).ok().filter(|item| &item.owner_id == owner_id).ok_or(ChainBreak::Missing(id.clone()))?;
  if item.item_type != ItemType::Work || item.work.is_none() {
    return Err(ChainBreak::NotWorkItem(id.clone()));
  }
  if is_in_trash(db, item) {
    return Err(ChainBreak::InTrash(id.clone()));
  }
  if !item.work.as_ref().is_some_and(|work| work.recipe) {
    return Err(ChainBreak::NotRecipe(id.clone()));
  }
  Ok(item)
}

/// The work item and its archetypes, nearest first, and why the chain stopped short, if it did.
fn chain<'a>(db: &'a Db, work_item: &'a Item) -> (Vec<&'a Item>, Option<ChainBreak>) {
  let mut items = vec![work_item];
  let mut seen = HashSet::from([&work_item.id]);
  let mut current = work_item;
  while let Some(next_id) = current.work.as_ref().and_then(|work| work.archetype_id.as_ref()) {
    if items.len() > MAX_ARCHETYPE_DEPTH {
      return (items, Some(ChainBreak::TooDeep));
    }
    if !seen.insert(next_id) {
      return (items, Some(ChainBreak::Cycle(next_id.clone())));
    }
    match archetype(db, &work_item.owner_id, next_id) {
      Ok(next) => {
        items.push(next);
        current = next;
      }
      Err(chain_break) => return (items, Some(chain_break)),
    }
  }
  (items, None)
}

/// Each field from the nearest work item in the chain that sets it. Fields found before a break in the chain count,
/// so a work item with a missing archetype still shows what it sets itself.
pub fn effective_recipe(db: &Db, work_item: &Item) -> Recipe {
  let (items, broken) = chain(db, work_item);
  fn nearest<T: Clone>(items: &[&Item], field: impl Fn(&Item) -> Option<&T>) -> Option<Sourced<T>> {
    items.iter().find_map(|item| field(item).map(|value| Sourced { value: value.clone(), from: item.id.clone() }))
  }
  Recipe {
    instruction: nearest(&items, |item| item.work.as_ref()?.instruction.as_ref()),
    answer: nearest(&items, |item| item.work.as_ref()?.answer.as_ref()),
    inputs: nearest(&items, |item| item.work.as_ref()?.inputs.as_ref()),
    model: nearest(&items, |item| item.work.as_ref()?.model.as_ref()),
    chain: items.iter().skip(1).map(|item| item.id.clone()).collect(),
    broken,
  }
}

/// For each work item of `owner_id` used as an archetype, the work items that name it directly. Trashed ones are left
/// out: they inherit, but nobody is looking at them.
fn direct_inheritors<'a>(db: &'a Db, owner_id: &Uid) -> HashMap<&'a Uid, Vec<&'a Item>> {
  let mut map: HashMap<&Uid, Vec<&Item>> = HashMap::new();
  for item in db.item.user_items(owner_id) {
    if let Some(archetype_id) = item.work.as_ref().and_then(|work| work.archetype_id.as_ref()) {
      if !is_in_trash(db, item) {
        map.entry(archetype_id).or_default().push(item);
      }
    }
  }
  map
}

/// Every work item that inherits from `id`, directly or through others: what an edit to it changes.
pub fn inheritors<'a>(db: &'a Db, owner_id: &Uid, id: &Uid) -> Vec<&'a Item> {
  inheritors_of(db, owner_id, vec![id])
}

pub(super) fn inheritors_of<'a, 'b>(db: &'a Db, owner_id: &Uid, mut pending: Vec<&'b Uid>) -> Vec<&'a Item>
where
  'a: 'b,
{
  let direct = direct_inheritors(db, owner_id);
  let mut result = Vec::new();
  let mut seen = pending.iter().copied().collect::<HashSet<_>>();
  while let Some(next) = pending.pop() {
    for inheritor in direct.get(next).into_iter().flatten() {
      if seen.insert(&inheritor.id) {
        result.push(*inheritor);
        pending.push(&inheritor.id);
      }
    }
  }
  result
}

/// How many levels of work items inherit from `id`, along the longest line.
fn depth_below(direct: &HashMap<&Uid, Vec<&Item>>, id: &Uid, seen: &mut HashSet<Uid>) -> usize {
  if !seen.insert(id.clone()) {
    return 0;
  }
  let depth = direct
    .get(id)
    .into_iter()
    .flatten()
    .map(|inheritor| 1 + depth_below(direct, &inheritor.id, seen))
    .max()
    .unwrap_or(0);
  seen.remove(id);
  depth
}

/// Checks a work item's archetype as it is written: it must be one of the owner's recipes, out of the trash, and not
/// make a cycle or a chain deeper than the limit, counting the work items that inherit from this one. A missing
/// archetype is allowed once set, but not set to.
pub fn validate_archetype(db: &Db, work_item: &Item) -> InfuResult<()> {
  let Some(archetype_id) = work_item.work.as_ref().and_then(|work| work.archetype_id.as_ref()) else {
    return Ok(());
  };
  let first = archetype(db, &work_item.owner_id, archetype_id).map_err(|chain_break| match chain_break {
    ChainBreak::NotRecipe(_) => NOT_A_RECIPE.to_owned(),
    chain_break => chain_break.message(),
  })?;
  let (above, broken) = chain(db, first);
  if above.iter().any(|item| item.id == work_item.id) || broken == Some(ChainBreak::Cycle(work_item.id.clone())) {
    return Err("A work item can't inherit from itself, directly or through others.".into());
  }
  let direct = direct_inheritors(db, &work_item.owner_id);
  let below = depth_below(&direct, &work_item.id, &mut HashSet::new());
  // The archetypes above the work item, and the levels inheriting from it, which would all get deeper.
  if above.len() + below > MAX_ARCHETYPE_DEPTH || broken == Some(ChainBreak::TooDeep) {
    return Err(format!("There would be more than {} archetypes in a chain.", MAX_ARCHETYPE_DEPTH).into());
  }
  Ok(())
}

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

//! The two repairs a chat may make without replacing a work item with its answer.

use std::collections::{HashMap, HashSet};

use infusdk::item::Item;
use infusdk::item::work::WorkInput;
use infusdk::util::infu::InfuResult;
use infusdk::util::time::unix_now_secs_i64;
use infusdk::util::uid::Uid;
use serde_json::Value;
use tokio::sync::MutexGuard;

use super::super::container_fragments::{item_label, item_link};
use super::super::grant::{Grant, ancestry};
use super::super::preview::{Entry, labels, preview_json};
use super::super::update::{self, UpdatePlan};
use super::super::{add::InputSpec, column};
use super::{find_work_item, named, pending, plural};
use crate::storage::db::Db;
use crate::web::routes::command::flush_container_sync_changes;
use crate::web::routes::command::item_ops::{UpdateFollowUp, write_item_update};
use crate::web::routes::command::work_items::{
  StalenessWatch, effective_recipe, inheritors, is_recipe, readable_recipe, resend, validate_inputs,
};

pub(super) struct Edit {
  old: Item,
  new: Item,
  affected: usize,
}

impl Edit {
  fn summary(&self) -> String {
    format!(
      "Edited {}. The change affects {}. No runs started.",
      item_link(&self.new),
      plural(self.affected, "work item")
    )
  }

  pub(super) fn preview(&self, db: &Db, grant: &Grant) -> Value {
    let old = self.old.work.as_ref().unwrap();
    let new = self.new.work.as_ref().unwrap();
    let mut lines = Vec::new();
    if old.instruction != new.instruction {
      lines.push(format!("Instruction: {}", new.instruction.as_deref().unwrap_or_default()));
    }
    if old.inputs != new.inputs {
      let inputs = new
        .inputs
        .iter()
        .flatten()
        .map(|input| match input {
          WorkInput::Column { table_id, index } => column::input_label(db, &grant.access(), table_id, *index),
          _ => input.to_json().to_string(),
        })
        .collect::<Vec<_>>();
      lines.push(format!("Inputs: [{}]", inputs.join(", ")));
    }
    let summary = format!("Edit {}. The change affects {}.", item_link(&self.old), plural(self.affected, "work item"));
    preview_json(&summary, vec![Entry { label: item_label(&self.old), lines }], &[])
  }

  pub(super) async fn write(self, db: &mut MutexGuard<'_, Db>) -> InfuResult<(String, UpdateFollowUp)> {
    let watch = StalenessWatch::before(db, &self.old, &self.new);
    let mut deltas = HashMap::new();
    let follow_up = write_item_update(db, &self.old, &self.new, &mut deltas).await?;
    flush_container_sync_changes(db, &self.new.owner_id, deltas, HashSet::new());
    watch.send_changes(db);
    Ok((self.summary(), follow_up))
  }
}

pub(super) fn edit(
  db: &Db,
  grant: &Grant,
  id: &Uid,
  instruction: Option<String>,
  inputs: Option<Vec<InputSpec>>,
) -> Result<Edit, String> {
  let old = find_work_item(db, grant, id)?;
  if !is_recipe(old) {
    return Err("Only a recipe can be edited with infumap_work.".to_owned());
  }
  if !grant.writable(db, old) {
    return Err(grant.unwritable_message(db, old, "edited"));
  }
  let user = db.user.get(&old.owner_id).ok_or("The user was not found.")?;
  if ancestry(db, old).iter().any(|item| item.id == user.queries_page_id) {
    return Err("The Queries page and its contents are protected.".to_owned());
  }
  let mut new = old.clone();
  let work = new.work.as_mut().unwrap();
  if let Some(instruction) = instruction {
    work.instruction = Some(instruction);
  }
  if let Some(inputs) = inputs {
    work.inputs = Some(
      inputs
        .iter()
        .enumerate()
        .map(|(i, input)| input.resolve(db, &grant.access()).map_err(|message| format!("inputs[{i}]: {message}")))
        .collect::<Result<_, _>>()?,
    );
  }

  let previous = old.work.as_ref().unwrap();
  let changes_instruction = previous.instruction != work.instruction;
  let changes_inputs = previous.inputs != work.inputs;
  if !changes_instruction && !changes_inputs {
    return Err("This recipe already has those settings.".to_owned());
  }
  // A descendant may override either field, including on an intermediate recipe. Check the
  // source of each changed field before counting the edit or validating it at that placement.
  let mut affected = 0;
  let mut placements = Vec::new();
  for item in inheritors(db, &old.owner_id, &old.id) {
    let recipe = effective_recipe(db, item);
    let follows = |source: Option<&Uid>| {
      source != Some(&item.id) && recipe.chain.iter().take_while(|id| *id != &old.id).all(|id| Some(id) != source)
    };
    let inherits_inputs = changes_inputs && follows(recipe.inputs.as_ref().map(|field| &field.from));
    let inherits_instruction = changes_instruction && follows(recipe.instruction.as_ref().map(|field| &field.from));
    if !inherits_inputs && !inherits_instruction {
      continue;
    }
    if !grant.writable(db, item) || ancestry(db, item).iter().any(|ancestor| ancestor.id == user.queries_page_id) {
      return Err("This edit would change work items outside this chat's write access.".to_owned());
    }
    readable_recipe(db, &grant.access(), item)?;
    if pending(item) {
      return Err(
        "A work item using this recipe is queued or running. Wait for it to finish before editing.".to_owned(),
      );
    }
    if is_recipe(item) {
      continue;
    }
    if inherits_inputs {
      placements.push(item);
    } else if inherits_instruction {
      // Editing the prompt must not let a chat repurpose an input it cannot itself read.
      super::run_inputs(db, &grant.access(), item)?;
    }
    affected += 1;
  }
  let inputs = readable_recipe(db, &grant.access(), &new)?.inputs;
  validate_inputs(db, &grant.access(), &new, &placements, inputs.as_ref().map_or(&[], |inputs| &inputs.value[..]))?;
  new.last_modified_date = unix_now_secs_i64().map_err(|e| e.message().to_owned())?;
  Ok(Edit { old: old.clone(), new, affected })
}

pub(super) fn remove(db: &Db, grant: &Grant, created: &HashSet<Uid>, ids: &[Uid]) -> Result<UpdatePlan, String> {
  let mut seen = HashSet::new();
  let mut items = Vec::new();
  for id in ids {
    let item = find_work_item(db, grant, id)?;
    if id != &item.id {
      return Err("Give the work item's own link to remove it.".to_owned());
    }
    if !created.contains(&item.id) {
      return Err(format!(
        "Only work items recorded as created by this chat can be removed. {} wasn't.",
        item_link(item)
      ));
    }
    if !grant.writable(db, item) {
      return Err(grant.unwritable_message(db, item, "removed"));
    }
    if pending(item) {
      return Err(format!("{} is queued or running. Wait for it to finish before removing it.", item_link(item)));
    }
    if seen.insert(&item.id) {
      items.push(item);
    }
  }
  for recipe in items.iter().filter(|item| is_recipe(item)) {
    if inheritors(db, &recipe.owner_id, &recipe.id).iter().any(|item| !seen.contains(&item.id)) {
      return Err(format!("{} still has work items using it. Remove or detach those first.", item_link(recipe)));
    }
  }
  update::plan_work_trash(db, grant, &items)
}

pub(super) fn remove_preview(db: &Db, grant: &Grant, plan: &UpdatePlan) -> Value {
  let entries = plan
    .items
    .iter()
    .map(|(old, _)| Entry {
      label: labels(&named(db, &grant.access(), old)),
      lines: vec!["Move to Trash with any answer".to_owned()],
    })
    .collect();
  preview_json(&format!("Move {} to Trash.", plural(plan.items.len(), "work item")), entries, &plan.warnings)
}

pub(super) async fn write_removal(
  db: &mut MutexGuard<'_, Db>,
  grant: &Grant<'_>,
  plan: UpdatePlan,
) -> InfuResult<update::Done> {
  let recipes = plan.items.iter().flat_map(|(old, _)| effective_recipe(db, old).chain).collect::<HashSet<_>>();
  let done = update::write_plan(db, grant, plan).await?;
  let user_id = grant.user_id.to_owned();
  for recipe in recipes {
    resend(db, &user_id, &recipe)?;
  }
  Ok(done)
}

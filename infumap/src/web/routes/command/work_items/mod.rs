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

//! Work items: stored, re-runnable model requests, each with one result. This module resolves what a work item is (its
//! recipe, read up its archetype chain) and what it reads (its inputs).

mod answer;
mod bulk;
#[cfg(test)]
mod columns;
mod detach;
mod fill;
mod inputs;
mod recipe;
mod runner;
mod stale;

use std::sync::Arc;

use infusdk::item::work::{WorkAnswer, WorkInput, WorkModel, WorkStatus};
use infusdk::item::{Item, ItemType, is_container_item_type};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::chat::{Access, item_label, readable_children_in_display_order};
use crate::storage::db::Db;
use crate::storage::db::session::Session;
use crate::storage::object;

pub(super) use bulk::{
  detach_each, detach_refusal, handle_detach_recipe, handle_detach_work_items, instances, left_summary, resend,
};
pub(super) use detach::handle_detach_work_item_result;
pub(super) use fill::{
  ApplyTo, Preview as MakePreview, fill_like, handle_apply_recipe, handle_fill_like, make_instances, preview_apply,
  preview_fill_like,
};
pub(super) use inputs::{
  ACCESS_DENIED, input_text, readable_recipe, resolve_references, run_inputs, validate_inputs, validate_placements,
};
pub(super) use recipe::{Sourced, effective_recipe, inheritors, validate_archetype};
use runner::WorkRunner;
pub(super) use runner::delete_last_run_log;
pub(super) use runner::runner;
pub(crate) use runner::{start_work_item_runner, work_item_concurrency};
pub(super) use stale::{StalenessWatch, is_stale, is_stale_for};

/// A work item's answer: its one child. None until a run gives one, and after a run finds nothing relevant.
pub(super) fn work_answer<'a>(db: &'a Db, work_item: &Item) -> Option<&'a Item> {
  if work_item.item_type != ItemType::Work {
    return None;
  }
  db.item.get_children(&work_item.id).ok()?.into_iter().next()
}

/// The work item whose answer `item` is, or is in. Answers are read-only: only a run or Detach changes one, or anything
/// in it. Decided by where the item is, not what it is, so every kind of answer, and every way to change one, is
/// covered by this one check.
pub(super) fn answer_holder<'a>(db: &'a Db, item: &Item) -> Option<&'a Item> {
  let mut parent_id = item.parent_id.as_ref()?;
  // Bounded, as a guard against a cycle the database shouldn't have.
  for _ in 0..1000 {
    let parent = db.item.get(parent_id).ok()?;
    if parent.item_type == ItemType::Work {
      return Some(parent);
    }
    parent_id = parent.parent_id.as_ref()?;
  }
  None
}

/// Why an item can't be changed by the user or a chat, if it is in a work item's answer.
pub(super) fn answer_refusal(db: &Db, item: &Item) -> Option<String> {
  answer_holder(db, item).map(|_| ANSWER_READ_ONLY.to_owned())
}

/// Why an add (no `old`) or an update can't be made, if it would change a work item's answer: anything in one,
/// anything moved into one, or a link pointed inside one. A re-run replaces what is in an answer with new items, so
/// such a link would soon point at nothing; a link to the answer itself is fine, since a re-run keeps its id.
pub(super) fn answer_change_refusal(db: &Db, old: Option<&Item>, new: &Item) -> Option<String> {
  if let Some(refusal) = old.and_then(|old| answer_refusal(db, old)).or_else(|| answer_refusal(db, new)) {
    return Some(refusal);
  }
  if old.is_some_and(|old| old.link_to == new.link_to) {
    return None;
  }
  let target = db.item.get(new.link_to.as_ref()?).ok()?;
  inside_answer(db, target).then(|| LINK_INTO_ANSWER.to_owned())
}

/// Whether `item` is inside a work item's answer, below the answer's own item: where no link may point.
pub(super) fn inside_answer(db: &Db, item: &Item) -> bool {
  answer_holder(db, item).is_some_and(|holder| item.parent_id.as_ref() != Some(&holder.id))
}

/// Whether `item` is a recipe: a work item that others inherit from, and that never runs or has an answer.
pub(super) fn is_recipe(item: &Item) -> bool {
  item.item_type == ItemType::Work && item.work.as_ref().is_some_and(|work| work.recipe)
}

/// Why an add (no `old`) or an update can't be made, if it would make a recipe of a work item that has an answer or is
/// running, or stop a recipe being one while work items inherit from it. A work item that ran without leaving an
/// answer (it failed, or found nothing relevant) may become one: the caller drops its run.
pub(super) fn recipe_change_refusal(db: &Db, old: Option<&Item>, new: &Item) -> Option<String> {
  if let Some(work) = &new.work {
    let previous = old.and_then(|item| item.work.as_ref());
    // Full-item saves may retain outstanding repairs. Allow removing them
    // one at a time without accepting new or modified obsolete selectors.
    // An explicit override may start as a copy of the inherited definition.
    let inherited =
      old.filter(|_| previous.is_some_and(|w| w.archetype_id.is_some())).map(|item| effective_recipe(db, item));
    let mut retained = previous
      .and_then(|w| w.inputs.as_ref())
      .or_else(|| inherited.as_ref()?.inputs.as_ref().map(|inputs| &inputs.value))
      .into_iter()
      .flatten()
      .filter(|input| input.repair_hint().is_some())
      .collect::<Vec<_>>();
    for (index, input) in work.inputs.iter().flatten().enumerate() {
      if let Some(hint) = input.repair_hint() {
        let Some(pos) = retained.iter().position(|old| *old == input) else {
          return Some(format!("workInputs[{index}] needs repair. {hint}"));
        };
        retained.remove(pos);
      }
    }
    if let Some(answer) = &work.answer
      && previous
        .and_then(|w| w.answer.as_ref())
        .or_else(|| inherited.as_ref()?.answer.as_ref().map(|answer| &answer.value))
        != Some(answer)
      && let Some(hint) = answer.repair_hint()
    {
      return Some(hint);
    }
  }
  let (was, is) = (old.is_some_and(is_recipe), is_recipe(new));
  if is
    && !was
    && let Some(old) = old
  {
    // A recipe never has an answer: one made from a work item with an answer would have to lose it.
    if work_answer(db, old).is_some() {
      return Some(
        "A work item with an answer can't become a recipe. Replace it with its answer, and make a new \
        recipe."
          .to_owned(),
      );
    }
    let status = old.work.as_ref().and_then(|work| work.run.as_ref()).map(|run| run.status);
    if matches!(status, Some(WorkStatus::Queued | WorkStatus::Running)) {
      return Some("It's running. Stop it, or let it finish, before making it a recipe.".to_owned());
    }
  }
  if was && !is {
    let used_by = inheritors(db, &new.owner_id, &new.id).len();
    if used_by > 0 {
      return Some(format!(
        "{} inherit{} from this recipe. Choose Make independent on each before changing the recipe into a work item.",
        plural(used_by, "work item"),
        if used_by == 1 { "s" } else { "" }
      ));
    }
  }
  None
}

pub(super) fn plural(count: usize, one: &str) -> String {
  format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

/// How the work items that use a recipe stand. Recipes inheriting from it aren't counted: they never run.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RecipeCounts {
  pub instances: usize,
  pub answered: usize,
  pub unrun: usize,
  /// Queued or running.
  pub pending: usize,
  pub failed: usize,
  pub stale: usize,
}

pub(super) fn recipe_counts(db: &Db, recipe: &Item) -> RecipeCounts {
  recipe_counts_for(db, recipe, &Access { user_id: &recipe.owner_id, scope: None, granted: None })
}

pub(super) fn recipe_counts_for(db: &Db, recipe: &Item, access: &Access) -> RecipeCounts {
  let mut counts = RecipeCounts::default();
  for item in inheritors(db, &recipe.owner_id, &recipe.id).into_iter().filter(|item| !is_recipe(item)) {
    if !access.can_read(db, item) {
      continue;
    }
    counts.instances += 1;
    match item.work.as_ref().and_then(|work| work.run.as_ref()).map(|run| run.status) {
      None => counts.unrun += 1,
      Some(WorkStatus::Queued | WorkStatus::Running) => counts.pending += 1,
      Some(WorkStatus::Failed) => counts.failed += 1,
      Some(WorkStatus::Done | WorkStatus::Irrelevant) => {}
    }
    if work_answer(db, item).is_some() {
      counts.answered += 1;
    }
    if is_stale_for(db, access, item) {
      counts.stale += 1;
    }
  }
  counts
}

impl RecipeCounts {
  /// "used by 28 work items: 25 answered, 3 not run".
  pub fn describe(&self) -> String {
    if self.instances == 0 {
      return "used by no work items".to_owned();
    }
    let parts = [
      (self.answered, "answered"),
      (self.unrun, "not run"),
      (self.pending, "queued or running"),
      (self.failed, "failed"),
      (self.stale, "out of date"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, what)| format!("{count} {what}"))
    .collect::<Vec<_>>();
    format!("used by {}: {}", plural(self.instances, "work item"), parts.join(", "))
  }
}

pub(super) const ANSWER_READ_ONLY: &str =
  "This is a work item's answer, which only a run changes: rerun it, or replace the work item with its answer.";

pub(super) const LINK_INTO_ANSWER: &str = "This is inside a work item's answer, which a re-run replaces: link to the work item, \
  or to its answer as a whole.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkItemInfoRequest {
  id: Uid,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SourcedJson<T: Serialize> {
  value: T,
  /// The work item the value was read from: this one, or an archetype.
  from: Uid,
}

fn sourced_json<T: Clone + Serialize>(sourced: &Option<Sourced<T>>) -> Option<SourcedJson<T>> {
  sourced.as_ref().map(|sourced| SourcedJson { value: sourced.value.clone(), from: sourced.from.clone() })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecipeJson {
  instruction: Option<SourcedJson<String>>,
  answer: Option<SourcedJson<WorkAnswer>>,
  inputs: Option<SourcedJson<Vec<Value>>>,
  model: Option<SourcedJson<WorkModel>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChainEntryJson {
  id: Uid,
  title: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InputItemJson {
  id: Uid,
  title: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  attached_to: Option<Uid>,
  #[serde(skip_serializing_if = "Option::is_none")]
  source: Option<String>,
  #[serde(skip_serializing_if = "std::ops::Not::not")]
  previous: bool,
  estimated_tokens: usize,
  #[serde(skip_serializing_if = "Option::is_none")]
  left_out: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InputJson {
  reference: Value,
  #[serde(skip_serializing_if = "Option::is_none")]
  error: Option<String>,
  items: Vec<InputItemJson>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkItemInfoResponse {
  sources_changed: bool,
  recipe: RecipeJson,
  /// The archetypes, nearest first.
  chain: Vec<ChainEntryJson>,
  /// Why the archetype chain stops short: a run would fail with this.
  broken: Option<String>,
  /// How many work items inherit from this one, directly or through others: what an edit to it changes.
  used_by: usize,
  /// For a recipe, how the work items that use it stand.
  #[serde(skip_serializing_if = "Option::is_none")]
  recipe_counts: Option<RecipeCounts>,
  inputs: Vec<InputJson>,
  estimated_input_tokens: usize,
}

/// What a work item is and what it would read, for its editor: each recipe field with where it came from, the work
/// items an edit to it would change, and its inputs with their sizes.
pub(super) async fn handle_work_item_info(
  db: &Arc<tokio::sync::Mutex<Db>>,
  object_store: Arc<object::ObjectStore>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to read a work item.")?;
  let request: WorkItemInfoRequest = serde_json::from_str(json_data)?;
  if !is_uid(&request.id) {
    return Err("Invalid work item id.".into());
  }
  let (recipe, chain, used_by, recipe_counts, resolved, sources_changed) = {
    let db = db.lock().await;
    let work_item = db
      .item
      .get(&request.id)
      .ok()
      .filter(|item| item.owner_id == session.user_id && item.item_type == ItemType::Work)
      .ok_or("Work item was not found.")?;
    let recipe = effective_recipe(&db, work_item);
    let chain = recipe
      .chain
      .iter()
      .map(|id| ChainEntryJson { id: id.clone(), title: db.item.get(id).map(work_item_name).unwrap_or_default() })
      .collect::<Vec<_>>();
    let used_by = inheritors(&db, &session.user_id, &work_item.id).len();
    let recipe_counts = is_recipe(work_item).then(|| recipe_counts(&db, work_item));
    let access = Access { user_id: &session.user_id, scope: None, granted: None };
    // A recipe's relative inputs describe the work items that use it, so it reads nothing itself.
    let references = match is_recipe(work_item) {
      true => Vec::new(),
      false => recipe.inputs.as_ref().map(|inputs| inputs.value.clone()).unwrap_or_default(),
    };
    let resolved = resolve_references(&db, &access, work_item, &references);
    (recipe, chain, used_by, recipe_counts, resolved, work_item.work.as_ref().is_some_and(|work| work.sources_changed))
  };
  let text = input_text(db, object_store, &session.user_id, &resolved).await;
  let mut sections = text.sections.iter();
  let inputs = resolved
    .iter()
    .map(|reference| InputJson {
      reference: reference.reference.to_json(),
      error: reference.error.clone(),
      items: sections
        .by_ref()
        .take(reference.items.len())
        .map(|section| InputItemJson {
          id: section.item.id.clone(),
          title: section.title.clone(),
          attached_to: section.item.attached_to.clone(),
          source: section.item.field.as_ref().map(|f| f.title.clone()),
          previous: section.item.field.as_ref().is_some_and(|f| f.previous),
          estimated_tokens: inputs::estimated_tokens(&section.markdown),
          left_out: section.left_out.clone(),
        })
        .collect(),
    })
    .collect();
  let response = WorkItemInfoResponse {
    sources_changed,
    recipe: RecipeJson {
      instruction: sourced_json(&recipe.instruction),
      answer: sourced_json(&recipe.answer),
      inputs: recipe.inputs.as_ref().map(|inputs| SourcedJson {
        value: inputs.value.iter().map(WorkInput::to_json).collect(),
        from: inputs.from.clone(),
      }),
      model: sourced_json(&recipe.model),
    },
    chain,
    broken: recipe.broken.as_ref().map(|broken| broken.message()),
    used_by,
    recipe_counts,
    inputs,
    estimated_input_tokens: text.estimated_tokens,
  };
  Ok(Some(serde_json::to_string(&response)?))
}

/// What a work item is called where it's named as an archetype ("from Questions"): its title, or else the start of
/// its own instruction, since most work items are never given a title.
fn work_item_name(item: &Item) -> String {
  let title = item.title.as_deref().unwrap_or("").trim();
  if !title.is_empty() || item.item_type != ItemType::Work {
    return item_label(item);
  }
  let instruction = item.work.as_ref().and_then(|work| work.instruction.as_deref()).unwrap_or("").trim();
  if instruction.is_empty() {
    return "untitled work item".to_owned();
  }
  let first_line = instruction.lines().next().unwrap_or("");
  const MAX_CHARS: usize = 48;
  if first_line.chars().count() <= MAX_CHARS && first_line.len() == instruction.len() {
    return first_line.to_owned();
  }
  let start = first_line.chars().take(MAX_CHARS).collect::<String>();
  // Stop at the last whole word, unless that loses most of it.
  let cut = match start.rfind(' ') {
    Some(space) if first_line.chars().count() > MAX_CHARS && space > MAX_CHARS / 2 => &start[..space],
    _ => &start,
  };
  format!("{}…", cut.trim_end())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckArchetypeRequest {
  id: Uid,
  archetype_id: Uid,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckArchetypeResponse {
  /// Why the work item can't inherit from it; absent when it can.
  #[serde(skip_serializing_if = "Option::is_none")]
  error: Option<String>,
  /// The archetype's name, when it is a work item.
  #[serde(skip_serializing_if = "Option::is_none")]
  name: Option<String>,
}

/// Whether a work item could inherit from another, as a save of the change would check it. The editor asks first,
/// because a refused update leaves the client's copy of the item ahead of the server's, with nothing said about why.
pub(super) async fn handle_check_work_item_archetype(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to check a recipe.")?;
  let request: CheckArchetypeRequest = serde_json::from_str(json_data)?;
  let db = db.lock().await;
  let work_item = db
    .item
    .get(&request.id)
    .ok()
    .filter(|item| item.owner_id == session.user_id && item.item_type == ItemType::Work)
    .ok_or("Work item was not found.")?;
  let name = db
    .item
    .get(&request.archetype_id)
    .ok()
    .filter(|item| item.owner_id == session.user_id && item.item_type == ItemType::Work)
    .map(work_item_name);
  let mut candidate = work_item.clone();
  candidate.work.get_or_insert_with(Default::default).archetype_id = Some(request.archetype_id.clone());
  let error = if !is_uid(&request.archetype_id) {
    Some("That isn't an item id.".to_owned())
  } else {
    validate_archetype(&db, &candidate).err().map(|e| e.message().to_owned())
  };
  Ok(Some(serde_json::to_string(&CheckArchetypeResponse { error, name })?))
}

/// Names work items: by id, or as everything under a container.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkItemsRequest {
  ids: Option<Vec<Uid>>,
  container_id: Option<Uid>,
  /// The work items using this recipe, wherever they are, picked as those under a container are.
  recipe_id: Option<Uid>,
  /// With `containerId` or `recipeId`, for run-work-items: the stale work items, in place of those never run.
  #[serde(default)]
  stale: bool,
  /// With `containerId` or `recipeId`, for run-work-items: the failed work items, in place of those never run.
  #[serde(default)]
  failed: bool,
}

/// Which of the work items under a container, or using a recipe, a request picks.
#[derive(Clone, Copy)]
pub(super) enum Picking {
  Unrun,
  Stale,
  Failed,
}

#[derive(Serialize)]
struct CountResponse {
  count: usize,
}

/// The UI's recursive operation includes nested containers. Chat's "children" stops at the
/// first level, just as applying a recipe does. Both include work attached to a row and skip links.
pub(super) fn work_items_under<'a>(
  db: &'a Db,
  access: &Access,
  container: &'a Item,
  found: &mut Vec<&'a Item>,
) -> InfuResult<()> {
  collect_work_items(db, access, container, true, found)
}

pub(super) fn collect_work_items<'a>(
  db: &'a Db,
  access: &Access,
  container: &'a Item,
  recursive: bool,
  found: &mut Vec<&'a Item>,
) -> InfuResult<()> {
  for child in readable_children_in_display_order(db, access, container).map_err(|e| e.message().to_owned())? {
    // Recipes never run, so they aren't among the work items to run, stop or report on.
    if child.item_type == ItemType::Work && !is_recipe(child) {
      found.push(child);
    }
    let mut attachments = db.item.get_attachments(&child.id).unwrap_or_default();
    attachments.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
    found.extend(attachments.into_iter().filter(|attachment| {
      attachment.item_type == ItemType::Work && !is_recipe(attachment) && access.can_read(db, attachment)
    }));
    if recursive && is_container_item_type(child.item_type) && access.can_read_contents(db, child) {
      work_items_under(db, access, child, found)?;
    }
  }
  Ok(())
}

/// The ids a request names: each of `ids`, which must be the user's work items; each work item under `containerId`, or
/// using `recipeId`, that `under` picks, given what the request asks for.
async fn requested_work_items(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user_id: &Uid,
  json_data: &str,
  under: impl Fn(&Db, &Item, Picking) -> bool,
) -> InfuResult<Vec<Uid>> {
  let request: WorkItemsRequest = serde_json::from_str(json_data)?;
  let picking = match (request.stale, request.failed) {
    (false, false) => Picking::Unrun,
    (true, false) => Picking::Stale,
    (false, true) => Picking::Failed,
    (true, true) => return Err("Give 'stale' or 'failed', not both.".into()),
  };
  if !matches!(picking, Picking::Unrun) && request.container_id.is_none() && request.recipe_id.is_none() {
    return Err("'stale' and 'failed' pick from the work items under a 'containerId' or using a 'recipeId'.".into());
  }
  let db = db.lock().await;
  let own = |id: &Uid| db.item.get(id).ok().filter(|item| &item.owner_id == user_id);
  let picked = |found: Vec<&Item>| {
    found.into_iter().filter(|item| under(&db, item, picking)).map(|item| item.id.clone()).collect()
  };
  match (request.ids, request.container_id, request.recipe_id) {
    (Some(ids), None, None) => {
      for id in &ids {
        match own(id).filter(|item| is_uid(id) && item.item_type == ItemType::Work) {
          None => return Err(format!("Work item '{}' was not found.", id).into()),
          Some(item) if is_recipe(item) => {
            return Err(format!("Work item '{}' is a recipe, which never runs.", id).into());
          }
          Some(_) => {}
        }
      }
      Ok(ids)
    }
    (None, Some(container_id), None) => {
      let container = own(&container_id)
        .filter(|item| is_container_item_type(item.item_type))
        .ok_or(format!("Container '{}' was not found.", container_id))?;
      let access = Access { user_id, scope: None, granted: None };
      let mut found = Vec::new();
      work_items_under(&db, &access, container, &mut found)?;
      Ok(picked(found))
    }
    (None, None, Some(recipe_id)) => {
      let recipe =
        own(&recipe_id).filter(|item| is_recipe(item)).ok_or(format!("Recipe '{}' was not found.", recipe_id))?;
      // A work item in the trash isn't one the user is looking at, as under a container.
      Ok(picked(
        instances(&db, recipe)
          .into_iter()
          .filter(|item| !crate::ai::search_eligibility::is_in_trash(&db, item))
          .collect(),
      ))
    }
    _ => Err("Name the work items with one of 'ids', 'containerId' or 'recipeId'.".into()),
  }
}

/// Queues work items: those named, or every work item under a container or using a recipe that has never run, or with
/// `stale` every one whose answer is out of date, or with `failed` every one whose last run failed. One already queued
/// or running is left as it is. Returns how many were queued.
pub(super) async fn handle_run_work_items(
  db: &Arc<tokio::sync::Mutex<Db>>,
  runner: &WorkRunner,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to run work items.")?;
  let picked = |db: &Db, item: &Item, picking: Picking| {
    let status = item.work.as_ref().and_then(|work| work.run.as_ref()).map(|run| run.status);
    match picking {
      Picking::Unrun => item.work.is_some() && status.is_none(),
      Picking::Stale => is_stale(db, item),
      Picking::Failed => status == Some(WorkStatus::Failed),
    }
  };
  let ids = requested_work_items(db, &session.user_id, json_data, picked).await?;
  {
    let db = db.lock().await;
    for id in &ids {
      if let Some(hint) = effective_recipe(&db, db.item.get(id)?).repair_hint() {
        return Err(format!("Work item '{id}' cannot run. {hint}").into());
      }
    }
  }
  let count = runner.enqueue(&ids).await;
  Ok(Some(serde_json::to_string(&CountResponse { count })?))
}

/// Stops work items that are queued or running: those named, or every one under a container. Returns how many.
pub(super) async fn handle_cancel_work_items(
  db: &Arc<tokio::sync::Mutex<Db>>,
  runner: &WorkRunner,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to cancel work items.")?;
  let ids = requested_work_items(db, &session.user_id, json_data, |_, _, _| true).await?;
  let count = runner.cancel(&ids).await;
  Ok(Some(serde_json::to_string(&CountResponse { count })?))
}

#[cfg(test)]
mod bulk_tests;
#[cfg(test)]
mod columns_tests;
#[cfg(test)]
mod detach_tests;
#[cfg(test)]
mod fill_tests;
#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod stale_tests;
#[cfg(test)]
pub(super) mod test_answers;
#[cfg(test)]
mod tests;

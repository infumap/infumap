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

mod inputs;
mod recipe;

use std::sync::Arc;

use infusdk::item::ItemType;
use infusdk::item::work::{WorkInput, WorkShape};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::chat::{Access, item_label};
use crate::storage::db::Db;
use crate::storage::db::session::Session;
use crate::storage::object;

pub(super) use inputs::{DEFAULT_INPUT_TOKEN_BUDGET, input_text, resolve_references};
pub(super) use recipe::{Sourced, effective_recipe, inheritors, validate_archetype};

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
  shape: Option<SourcedJson<WorkShape>>,
  inputs: Option<SourcedJson<Vec<Value>>>,
  model: Option<SourcedJson<String>>,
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
  column: Option<String>,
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
  recipe: RecipeJson,
  /// The archetypes, nearest first.
  chain: Vec<ChainEntryJson>,
  /// Why the archetype chain stops short: a run would fail with this.
  broken: Option<String>,
  /// How many work items inherit from this one, directly or through others: what an edit to it changes.
  used_by: usize,
  inputs: Vec<InputJson>,
  estimated_input_tokens: usize,
  input_token_budget: usize,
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
  let (recipe, chain, used_by, resolved) = {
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
      .map(|id| ChainEntryJson { id: id.clone(), title: db.item.get(id).map(item_label).unwrap_or_default() })
      .collect::<Vec<_>>();
    let used_by = inheritors(&db, &session.user_id, &work_item.id).len();
    let access = Access { user_id: &session.user_id, scope: None, granted: None };
    let references = recipe.inputs.as_ref().map(|inputs| inputs.value.clone()).unwrap_or_default();
    let resolved = resolve_references(&db, &access, work_item, &references);
    (recipe, chain, used_by, resolved)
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
          column: section.item.column.clone(),
          estimated_tokens: inputs::estimated_tokens(&section.markdown),
          left_out: section.left_out.clone(),
        })
        .collect(),
    })
    .collect();
  let response = WorkItemInfoResponse {
    recipe: RecipeJson {
      instruction: sourced_json(&recipe.instruction),
      shape: sourced_json(&recipe.shape),
      inputs: recipe.inputs.as_ref().map(|inputs| SourcedJson {
        value: inputs.value.iter().map(WorkInput::to_json).collect(),
        from: inputs.from.clone(),
      }),
      model: sourced_json(&recipe.model),
    },
    chain,
    broken: recipe.broken.as_ref().map(|broken| broken.message()),
    used_by,
    inputs,
    estimated_input_tokens: text.estimated_tokens,
    input_token_budget: DEFAULT_INPUT_TOKEN_BUDGET,
  };
  Ok(Some(serde_json::to_string(&response)?))
}

#[cfg(test)]
mod tests;

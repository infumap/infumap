// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Read-only chat inspection. Use the chat's access throughout, including for recipe ancestors,
//! source placements and link targets. The work editor runs with the owner's broader access.

use std::collections::BTreeMap;

use infusdk::item::work::WorkInput;
use infusdk::item::{Item, ItemType, RelationshipToParent, is_attachments_item_type};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use serde_json::{Value, json};

use super::super::work_items::{
  is_recipe, is_stale_for, readable_recipe, recipe_counts_for, resolve_references, work_answer,
};
use super::{Access, CHAT_FRAGMENT_TOOL_DEFAULT_MAX_CHARS, container_fragments, is_tabular, item_link};
use crate::storage::db::Db;

const SOURCE_SAMPLE: usize = 10;

fn link(id: &Uid) -> String {
  format!("infumap://{id}")
}

fn readable<'a>(db: &'a Db, access: &Access, id: &Uid) -> Option<&'a Item> {
  let placement = db.item.get(id).ok().filter(|item| access.can_read(db, item))?;
  access.content(db, placement)
}

/// The stored form uses bare IDs. Never serialize one into a chat before checking both ends of the link.
fn input_spec(db: &Db, access: &Access, input: &WorkInput) -> Value {
  let (key, id) = match input {
    WorkInput::Item(id) => ("item", id),
    WorkInput::Children(id) | WorkInput::ChildrenField { container_id: id, .. } => ("children", id),
    WorkInput::Column { table_id, .. } | WorkInput::DeletedColumn { table_id, .. } => ("column", table_id),
    WorkInput::Field(_) | WorkInput::Attached | WorkInput::Parent | WorkInput::Cell(_) => return input.to_json(),
  };
  let Some(source) = readable(db, access, id) else { return Value::Null };
  if !access.can_read_contents(db, source) {
    return Value::Null;
  }
  let mut spec = input.to_json();
  spec[key] = Value::String(link(id));
  spec
}

/// Resolve at the instance, never at the recipe's storage location. Keep the same order and
/// deduplication as a run, without loading files or copying their contents into chat.
fn sources(db: &Db, access: &Access, item: &Item, inputs: &[WorkInput]) -> Value {
  let resolved = resolve_references(db, access, item, inputs);
  let mut result = Vec::new();
  for reference in resolved {
    if reference.error.is_some() {
      // Resolution errors may quote inaccessible source IDs or titles.
      result.push(json!({"unavailable": true}));
      continue;
    }
    let mut examples = Vec::new();
    let mut omitted = 0;
    for source in &reference.items {
      let reason = source.field.as_ref().and_then(|field| field.omitted);
      omitted += usize::from(reason.is_some());
      if examples.len() == SOURCE_SAMPLE {
        continue;
      }
      let mut entry = json!({});
      if let Some(holder) = &source.attached_to {
        entry["holder"] = json!(link(holder));
      }
      // Missing fields use the row ID as a marker. An unanswered work item still has its own link.
      if source.attached_to.as_ref() != Some(&source.id) {
        entry["item"] = json!(link(&source.id));
      }
      if let Some(reason) = reason {
        entry["omitted"] = json!(reason);
      } else if source.field.as_ref().is_some_and(|field| field.previous) {
        entry["previousAnswer"] = json!(true);
      }
      examples.push(entry);
    }
    let mut group = json!({"items": examples});
    if omitted > 0 {
      group["omitted"] = json!(omitted);
    }
    if reference.items.len() > SOURCE_SAMPLE {
      group["more"] = json!(reference.items.len() - SOURCE_SAMPLE);
    }
    result.push(group);
  }
  Value::Array(result)
}

pub(super) fn work(db: &Db, access: &Access, item: &Item) -> Vec<String> {
  // Unlike prose, JSON must retain whitespace inside strings when the fragments are joined.
  let text = work_info(db, access, item).to_string();
  text
    .chars()
    .collect::<Vec<_>>()
    .chunks(CHAT_FRAGMENT_TOOL_DEFAULT_MAX_CHARS)
    .map(|chunk| chunk.iter().collect())
    .collect()
}

fn work_info(db: &Db, access: &Access, item: &Item) -> Value {
  let template = is_recipe(item);
  let mut info = json!({"item": link(&item.id), "kind": if template { "recipe" } else { "work" }});
  if let Some(id) = &item.parent_id
    && readable(db, access, id).is_some()
  {
    let key = if item.relationship_to_parent == RelationshipToParent::Attachment { "holder" } else { "parent" };
    info[key] = json!(link(id));
  }
  if let Some(name) = &item.field {
    info["field"] = json!(name);
  }
  if template {
    info["counts"] = json!(recipe_counts_for(db, item, access));
  } else {
    let run = item.work.as_ref().and_then(|work| work.run.as_ref());
    info["status"] = json!(run.map_or("unrun", |run| run.status.as_str()));
    info["hasAnswer"] = json!(work_answer(db, item).is_some());
    if let Some(run) = run {
      if let Some(time) = run.ran_at {
        info["ranAt"] = json!(time);
      }
      if let Some(model) = &run.model {
        info["lastRunModel"] = json!(model);
      }
    }
  }
  let Ok(recipe) = readable_recipe(db, access, item) else {
    info["unavailable"] =
      json!("The recipe is missing or outside this chat's access. Do not reconstruct it from answers.");
    return info;
  };

  // Keep effective settings in the vocabulary accepted by infumap_add. Provenance and
  // run metadata stay outside the definition so they cannot accidentally become overrides.
  let answer = recipe.answer.as_ref().map(|s| s.value.clone()).unwrap_or_default();
  let inputs = recipe.inputs.as_ref().map_or(&[][..], |s| s.value.as_slice());
  let specs: Vec<_> = inputs.iter().map(|input| input_spec(db, access, input)).collect();
  let mut problems = Vec::new();
  if specs.iter().any(Value::is_null) {
    problems.push("Some inputs are unavailable (null). Do not replace this input list.".to_owned());
  }
  if let Some(message) = recipe.repair_hint() {
    problems.push(message);
  }
  let mut definition = json!({
    "type": "work",
    "inputs": specs,
    "answer": answer.answer_type,
    "allowNotRelevant": answer.allow_irrelevant,
  });
  if template {
    definition["recipe"] = json!(true);
  }
  if let Some(title) = item.title.as_deref().filter(|title| !title.trim().is_empty()) {
    definition["title"] = json!(title);
  }
  if let Some(instruction) = recipe.instruction.as_ref().filter(|s| !s.value.trim().is_empty()) {
    definition["instruction"] = json!(instruction.value);
  } else {
    problems.push("Missing instruction.".to_owned());
  }
  if let Some(columns) = answer.columns {
    definition["columns"] = json!(columns);
  }
  info["definition"] = definition;
  info["model"] = recipe.model.as_ref().map_or_else(|| json!("account default at run time"), |s| json!(s.value));
  if let Some(parent) = recipe.chain.first() {
    info["recipe"] = json!(link(parent));
    let mut inherited = json!({});
    let mut overrides = Vec::new();
    for (key, source) in [
      ("instruction", recipe.instruction.as_ref().map(|s| &s.from)),
      ("inputs", recipe.inputs.as_ref().map(|s| &s.from)),
      ("answer", recipe.answer.as_ref().map(|s| &s.from)),
      ("model", recipe.model.as_ref().map(|s| &s.from)),
    ] {
      if let Some(id) = source {
        if id == &item.id {
          overrides.push(key);
        } else {
          inherited[key] = json!(link(id));
        }
      }
    }
    info["inheritedFrom"] = inherited;
    info["overrides"] = json!(overrides);
  }
  if !problems.is_empty() {
    info["problems"] = json!(problems);
  }
  if !template {
    info["resolvedInputs"] = sources(db, access, item, inputs);
    if is_stale_for(db, access, item) {
      info["stale"] = json!(true);
    }
  }
  info
}

#[derive(Default)]
struct Field {
  name: String,
  kinds: BTreeMap<&'static str, usize>,
}

impl Field {
  fn add(&mut self, value: Option<&Item>) {
    let kind = match value {
      None => "unavailable link",
      Some(item) if item.item_type != ItemType::Work => item.item_type.as_str(),
      Some(item) if is_recipe(item) => "recipe",
      Some(item) => item.work.as_ref().and_then(|w| w.run.as_ref()).map_or("unrun", |run| run.status.as_str()),
    };
    *self.kinds.entry(kind).or_default() += 1;
  }

  fn line(&self, group: &str, holders: usize) -> String {
    let occupied = self.kinds.values().sum::<usize>();
    let mut line = format!("{group} {} — {occupied}/{holders}", json!(self.name));
    if !self.kinds.is_empty() {
      let parts = self.kinds.iter().map(|(kind, n)| format!("{kind} {n}")).collect::<Vec<_>>();
      line.push_str(&format!(" ({})", parts.join(", ")));
    }
    line
  }
}

/// Count placements as the field aggregate does, including repeated readable links. Do not infer
/// missing values from inaccessible placements, or use the linked target's field name.
pub(super) fn inventory(db: &Db, access: &Access, container: &Item) -> InfuResult<Vec<String>> {
  let mut fields = BTreeMap::<String, Field>::new();
  let mut holders = 0;
  let mut linked = 0;
  let mut placements = 0;
  for row in db.item.get_children(&container.id)? {
    if !access.can_read(db, row) {
      continue;
    }
    let Some(holder) = access.content(db, row) else { continue };
    if !is_attachments_item_type(holder.item_type) || !access.can_read_contents(db, holder) {
      continue;
    }
    let attachments = db.item.get_attachments(&holder.id)?;
    placements += 1 + attachments.len();
    if placements > container_fragments::MAX_PLACEMENTS {
      return Err("Too many placements to inspect. Read a smaller container.".into());
    }
    holders += 1;
    linked += usize::from(row.item_type == ItemType::Link);
    for attachment in attachments {
      let Some(name) = attachment.field.as_deref().map(str::trim).filter(|name| !name.is_empty()) else { continue };
      if attachment.item_type == ItemType::Placeholder || !access.can_read(db, attachment) {
        continue;
      }
      let field = fields.entry(name.to_ascii_lowercase()).or_default();
      if field.name.is_empty() || name < field.name.as_str() {
        field.name = name.to_owned();
      }
      field.add(access.content(db, attachment));
    }
  }
  let mut lines = vec![format!(
    "Readable field counts across {holders} direct children that can hold attachments ({linked} linked). \
     Counts by item type or work status. Unreadable fields are excluded."
  )];
  if is_tabular(container) {
    let visible = super::add::visible_columns(container);
    for (index, column) in container.table_columns.iter().flatten().enumerate() {
      if index == 0 {
        lines.push(format!("Row heading {}", json!(column.name)));
        continue;
      }
      let mut field = fields.remove(&column.name.trim().to_ascii_lowercase()).unwrap_or_default();
      field.name.clone_from(&column.name);
      lines.push(field.line(if index < visible { "Column" } else { "Hidden column" }, holders));
    }
  }
  let group = if is_tabular(container) { "Outside columns" } else { "Field" };
  for field in fields.values() {
    lines.push(field.line(group, holders));
  }
  for recipe in container_fragments::attached_recipes(db, access, container)? {
    lines.push(format!("Recipe {}", item_link(recipe)));
  }
  Ok(container_fragments::split_text(&lines.join("\n"), CHAT_FRAGMENT_TOOL_DEFAULT_MAX_CHARS))
}

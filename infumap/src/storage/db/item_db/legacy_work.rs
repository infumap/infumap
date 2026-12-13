// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! v45 -> v46. Replay the work items before resolving any definition. A parent
//! recipe may have changed after the last edit to its instances.

use std::collections::{BTreeMap, HashSet};

use infusdk::db::kv_store::JsonLogSerializable;
use infusdk::item::Item;
use infusdk::item::work::MAX_ARCHETYPE_DEPTH;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use serde_json::{Map, Value};

#[derive(Default)]
pub(crate) struct WorkMigration(BTreeMap<Uid, Item>);

impl WorkMigration {
  pub(crate) fn observe(&mut self, record: &Map<String, Value>) -> InfuResult<()> {
    let kind = record.get("__recordType").and_then(Value::as_str).ok_or("Missing record type.")?;
    if kind == "containerVersion" {
      return Ok(());
    }
    let id = record.get("id").and_then(Value::as_str).ok_or("Missing item ID.")?;
    match kind {
      "entry" | "replace" => {
        self.0.remove(id);
        if record.get("itemType").and_then(Value::as_str) == Some("work") {
          self.0.insert(id.to_owned(), Item::from_json(record)?);
        }
      }
      "update" => {
        if let Some(item) = self.0.get_mut(id) {
          item.apply_json_update(record)?;
        }
      }
      "delete" => {
        self.0.remove(id);
      }
      _ => return Err(format!("Unknown item record type '{kind}'.").into()),
    }
    Ok(())
  }

  pub(crate) fn updates(&self) -> InfuResult<Vec<Map<String, Value>>> {
    let mut updates = Vec::new();
    for original in self.0.values() {
      let fields = original.work.as_ref().ok_or("Missing work fields.")?;
      if fields.archetype_id.is_none() || (!fields.recipe && !fields.has_definition()) {
        // Ordinary instances keep their immediate recipe, even if it needs flattening.
        fields.validate_definition()?;
        continue;
      }
      let mut item = original.clone();
      let work = item.work.as_mut().unwrap();
      let mut next = work.archetype_id.take();
      let mut seen = HashSet::new();
      while let Some(id) = next {
        if !seen.insert(id.clone()) || seen.len() > MAX_ARCHETYPE_DEPTH {
          return Err(format!("Invalid recipe chain for '{}'.", item.id).into());
        }
        // Include trash so restoration preserves the definition. Never fill
        // missing settings with defaults when a source has actually disappeared.
        let parent = self
          .0
          .get(&id)
          .filter(|p| p.owner_id == item.owner_id)
          .and_then(|p| p.work.as_ref())
          .filter(|w| w.recipe)
          .ok_or_else(|| format!("Cannot flatten work item '{}': recipe '{id}' is unavailable.", item.id))?;
        work.instruction = work.instruction.take().or_else(|| parent.instruction.clone());
        work.answer = work.answer.take().or_else(|| parent.answer.clone());
        work.inputs = work.inputs.take().or_else(|| parent.inputs.clone());
        work.model = work.model.take().or_else(|| parent.model.clone());
        next = parent.archetype_id.clone();
      }
      work.validate_definition()?;
      let update = Item::create_json_update(original, &item)?;
      let mut replay = original.clone();
      replay.apply_json_update(&update)?;
      if replay.to_json()? != item.to_json()? {
        return Err(format!("Work migration failed to preserve item '{}'.", item.id).into());
      }
      updates.push(update);
    }
    Ok(updates)
  }
}

// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Write only final entries. Replaying even a superseded positional heading as a
//! v45 field could reject a valid log before reaching the correcting update.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

use infusdk::db::kv_store::{JsonLogSerializable, LogReplayObserver};
use infusdk::item::{Item, holds_children_item_type};
use infusdk::util::infu::InfuResult;
use infusdk::util::json::table_columns_to_array;
use infusdk::util::uid::{Uid, is_uid};
use serde::Serialize;
use serde_json::{Map, Value};

use super::super::{ContainerVersionRecord, ItemLogDescriptorRecord};
use super::{Cell, ContainerVersionReplayState, FieldClaims, LegacyLog, Plan, Row, Snapshot};

#[derive(Default, Serialize)]
pub(super) struct Gaps<'a> {
  pub(super) retired: BTreeSet<&'a str>,
  // Placeholder -> referring item IDs, including the owning item of local chats.
  pub(super) referenced: BTreeMap<&'a str, BTreeSet<Uid>>,
}

impl Gaps<'_> {
  pub(super) fn check_text(&mut self, text: &str, source: &Uid) {
    if self.retired.is_empty() && self.referenced.is_empty() {
      return;
    }
    for token in text.split(|c: char| !c.is_ascii_hexdigit()).filter(|s| is_uid(s)) {
      // infumap:// URLs are case insensitive.
      let lower = token.to_ascii_lowercase();
      let token = lower.as_str();
      if let Some(id) = self.retired.take(token) {
        self.referenced.entry(id).or_default().insert(source.clone());
      } else if let Some(refs) = self.referenced.get_mut(token) {
        refs.insert(source.clone());
      }
    }
  }
}

impl LegacyLog {
  pub(super) fn table_gaps(&self, snapshot: &Snapshot<'_>) -> InfuResult<Gaps<'_>> {
    let mut gaps = Gaps::default();
    for row in snapshot.tables.values().flat_map(|table| &table.rows) {
      let Row::Resolved { cells, .. } = row else { continue };
      for cell in cells {
        if let Cell::Gap(id) = cell {
          let item = &self.items[*id];
          // Conservatively retain noncanonical IDs.
          if is_uid(&item.id) && item.id == item.id.to_ascii_lowercase() {
            gaps.retired.insert(&item.id);
          }
        }
      }
    }
    if !gaps.retired.is_empty() {
      // Check the original state before clearing any execution scope. Scanning
      // persisted values also covers IDs in rich text, nested work inputs, read
      // stamps and links. A mention is enough reason to keep a placeholder.
      for item in self.items.values() {
        let mut entry = item.to_json()?;
        entry.remove("id");
        entry.remove("thumbnail");
        gaps.check_text(&serde_json::to_string(&entry)?, &item.id);
      }
    }
    Ok(gaps)
  }
}

impl Plan<'_> {
  fn entry(&self, original: &Item) -> InfuResult<Map<String, Value>> {
    let id = &original.id;
    let mut entry = if let Some(update) = self.work_repairs.get(id).and_then(|repair| repair.update.as_ref()) {
      let mut item = original.clone();
      item.apply_json_update(update)?;
      item.to_json()?
    } else {
      original.to_json()?
    };
    if let Some(columns) = self.resolution.columns.get(id) {
      entry.insert("tableColumns".into(), table_columns_to_array(columns));
    }
    if let Some(name) = self.resolution.assignments.get(id) {
      if original.field.is_some() {
        return Err("Migration cannot overwrite an existing field.".into());
      }
      entry.insert("field".into(), name.clone().into());
    }
    Ok(entry)
  }

  fn write_and_verify(&self, log: &LegacyLog, path: &Path) -> InfuResult<()> {
    let epoch = log
      .versions
      .log_epoch
      .checked_add(1)
      .filter(|v| *v <= i64::MAX as u64)
      .ok_or("The item log epoch cannot be advanced.")?;
    let descriptor = ItemLogDescriptorRecord { version: 45, value_type: Item::value_type_identifier(), epoch };
    let mut versions = log.versions.version_by_container.clone();
    let mut items = Vec::new();
    // A traversal from Home would lose disconnected items. Preserve even
    // unreachable relationships and versions belonging to deleted containers.
    for item in log.items.values() {
      if holds_children_item_type(item.item_type) {
        versions.entry(item.id.clone()).or_insert(0);
      }
      if !self.gaps.retired.contains(item.id.as_str()) {
        items.push(item);
      }
    }
    items.sort_unstable_by_key(|item| &item.id);
    let mut version_ids: Vec<_> = versions.keys().collect();
    version_ids.sort_unstable();
    let mut writer = BufWriter::new(File::create(path)?);
    write_record(&mut writer, &descriptor)?;
    for item in &items {
      write_record(&mut writer, &self.entry(item)?)?;
    }
    for id in version_ids {
      write_record(&mut writer, &ContainerVersionRecord { container_id: id.clone(), version: versions[id] })?;
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    drop(writer);

    // Require the exact compact shape as well as a successful ordinary replay.
    // Compare decoded entries to the original with only the planned edits
    // applied, including every reference, attachment, work run and sort.
    let mut lines = BufReader::new(File::open(path)?).lines();
    let mut read = || -> InfuResult<Map<String, Value>> {
      Ok(serde_json::from_str(&lines.next().ok_or("Incomplete migration candidate.")??)?)
    };
    let mut replay = ContainerVersionReplayState::new();
    let header = read()?;
    if serde_json::to_value(&descriptor)? != Value::Object(header.clone()) {
      return Err("Incorrect migration descriptor.".into());
    }
    replay.on_descriptor(&header, 45, Item::value_type_identifier())?;
    let mut loaded = HashMap::with_capacity(items.len());
    for original in items {
      let record = read()?;
      let item = Item::from_json(&record)?;
      if record != self.entry(original)?
        || item.to_json()? != record
        || super::super::referenced_item_ids(&item) != super::super::referenced_item_ids(original)
      {
        return Err(format!("Unexpected change to item '{}' during migration.", original.id).into());
      }
      replay.on_entry(&item)?;
      if loaded.insert(item.id.clone(), item).is_some() {
        return Err("Duplicate item in migration candidate.".into());
      }
    }
    for _ in 0..versions.len() {
      if !replay.on_custom_record(&read()?)? {
        return Err("Expected a container version in the migration candidate.".into());
      }
    }
    if lines.next().is_some() || replay.log_epoch != epoch || replay.version_by_container != versions {
      return Err("Migration changed the expected sync state or record count.".into());
    }
    let mut claims = FieldClaims::default();
    for item in loaded.values() {
      claims.claim(item)?;
    }
    self.resolution.verify_views(&self.original, &loaded)
  }
}

fn write_record(writer: &mut impl Write, value: &impl Serialize) -> InfuResult<()> {
  serde_json::to_writer(&mut *writer, value)?;
  writer.write_all(b"\n")?;
  Ok(())
}

pub(crate) fn convert(
  source: &Path,
  descriptor: &Map<String, Value>,
  records: impl Iterator<Item = InfuResult<Map<String, Value>>>,
  output: &Path,
  report: impl Write,
) -> InfuResult<()> {
  let log = LegacyLog::replay_v44(descriptor, records)?;
  let plan = log.plan(source)?;
  plan.write_and_verify(&log, output)?;
  serde_json::to_writer_pretty(report, &plan)?;
  Ok(())
}

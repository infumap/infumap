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

use infusdk::db::kv_store::JsonLogSerializable;
use infusdk::db::kv_store::KVStore;
use infusdk::db::kv_store::LogReplayObserver;
use infusdk::item::TableColumn;
use infusdk::item::holds_children_item_type;
use infusdk::item::is_attachments_item_type;
use infusdk::item::is_positionable_type;
use infusdk::item::work::WorkInput;
use infusdk::item::{Item, ItemType, OBJECT_VERSION_ID_FIELD, RelationshipToParent};
use infusdk::util::geometry::GRID_SIZE;
use infusdk::util::geometry::Vector;
use infusdk::util::infu::InfuResult;
use infusdk::util::json;
use infusdk::util::time::unix_now_secs_i64;
use infusdk::util::uid::{Uid, is_empty_uid, is_uid};
use log::{debug, info, warn};
use serde::Serialize;
use serde::ser::SerializeStruct;
use serde_json::{Map, Number, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncWriteExt, BufWriter};

use crate::util::fs::{expand_tilde, path_exists};
use crate::util::mime::{mime_type_from_title_extension, normalized_mime_type};

use super::user::User;

pub(crate) mod legacy_tables;
pub(crate) mod legacy_work;

pub const CURRENT_ITEM_LOG_VERSION: i64 = 47;

/// Replay a staged log without adding its items to the live database's indexes.
pub(crate) async fn validate_item_log(path: &str) -> InfuResult<()> {
  validate_item_log_version(path, CURRENT_ITEM_LOG_VERSION).await
}

/// The single-step CLI must also replay the intermediate v45 log. It may
/// contain definitions that are only flattened in the following step.
pub(crate) async fn validate_item_log_version(path: &str, version: i64) -> InfuResult<()> {
  let mut replay = ContainerVersionReplayState::new();
  let store = KVStore::<Item>::init_with_observer(path, version, &mut replay).await?;
  validate_stored_fields(&store, version)
}

/// Reserve names against both stored siblings and other writes in the same operation. Rewriting
/// the same item in place is allowed. A batch must not depend on overwriting another item's name
/// partway through the write, since individual log records are committed separately.
#[derive(Default)]
struct FieldClaims<'a>(HashMap<(&'a Uid, String), &'a Uid>);

impl<'a> FieldClaims<'a> {
  fn claim(&mut self, item: &'a Item) -> InfuResult<()> {
    if let (Some(parent), Some(field)) = (&item.parent_id, &item.field)
      && let Some(previous) = self.0.insert((parent, field.to_ascii_lowercase()), &item.id)
      && previous != &item.id
    {
      return Err(format!("An attachment already uses the field '{field}'. Choose a different name.").into());
    }
    Ok(())
  }
}

fn validate_work_definition(item: &Item) -> InfuResult<()> {
  if let Some(work) = &item.work {
    work.validate_definition().map_err(|e| format!("Work item '{}': {e}", item.id))?;
  }
  Ok(())
}

fn validate_stored_fields(store: &KVStore<Item>, version: i64) -> InfuResult<()> {
  let mut claims = FieldClaims::default();
  for (_, item) in store.get_iter() {
    if version >= 46 {
      validate_work_definition(item)?;
    }
    claims.claim(item)?;
  }
  Ok(())
}

#[derive(Clone, Default)]
pub struct MimeTypeMigrationState {
  pub is_data_item: bool,
  pub title: Option<String>,
  pub mime_type: Option<String>,
}

#[derive(Default)]
pub struct MimeTypeMigrationStats {
  scanned_records: usize,
  changed_records: usize,
  changed_entry_records: usize,
  changed_update_records: usize,
  changed_item_ids: HashSet<String>,
  changed_mime_types: BTreeMap<(String, String), usize>,
}

impl MimeTypeMigrationStats {
  pub fn record_change(&mut self, item_id: &str, record_type: &str, from: Option<&str>, to: &str) {
    self.changed_records += 1;
    self.changed_item_ids.insert(item_id.to_owned());
    *self.changed_mime_types.entry((from.unwrap_or("<missing>").to_owned(), to.to_owned())).or_insert(0) += 1;
    match record_type {
      "entry" => self.changed_entry_records += 1,
      "update" => self.changed_update_records += 1,
      _ => {}
    }
  }

  pub fn render_summary(&self) -> Vec<String> {
    let mut lines = vec![
      format!("Scanned {} item records.", self.scanned_records),
      format!("Changed MIME type on {} records across {} items.", self.changed_records, self.changed_item_ids.len()),
    ];
    if self.changed_records > 0 {
      lines.push(format!(
        "Changed entry records: {}. Changed update records: {}.",
        self.changed_entry_records, self.changed_update_records
      ));
      for ((from, to), count) in &self.changed_mime_types {
        lines.push(format!("{} -> {}: {}", from, to, count));
      }
    }
    lines
  }
}

#[derive(PartialEq, Eq, Hash, Clone)]
pub struct ItemAndUserId {
  pub user_id: Uid,
  pub item_id: Uid,
}

/// Db for Item instances for all users, assuming the mandated data folder hierarchy.
/// Not thread safe.
pub struct ItemDb {
  data_dir: String,
  store_by_user_id: HashMap<Uid, KVStore<Item>>,
  dirty_user_ids: HashSet<Uid>,
  loaded_log_epoch_by_user_id: HashMap<Uid, u64>,
  loaded_container_versions_by_user_id: HashMap<Uid, HashMap<Uid, u64>>,

  // indexes
  owner_id_by_item_id: HashMap<Uid, Uid>,
  children_of: HashMap<Uid, Vec<Uid>>,
  attachments_of: HashMap<Uid, Vec<Uid>>,
  /// Item id -> ids of the links and notes that refer to it.
  linked_from: HashMap<Uid, Vec<Uid>>,
  /// Group id -> ids of the children that carry it, from all loaded users.
  group_members: HashMap<Uid, Vec<Uid>>,
  /// Containers named by field aggregates, even when none of their children have that field yet.
  field_readers: HashMap<Uid, HashSet<Uid>>,
}

#[derive(Clone)]
struct ReplayItemState {
  parent_id: Option<Uid>,
  relationship_to_parent: RelationshipToParent,
}

struct ContainerVersionReplayState {
  log_epoch: u64,
  item_by_id: HashMap<Uid, ReplayItemState>,
  version_by_container: HashMap<Uid, u64>,
  has_seen_compaction_versions: bool,
}

impl ContainerVersionReplayState {
  fn new() -> Self {
    Self {
      log_epoch: 0,
      item_by_id: HashMap::new(),
      version_by_container: HashMap::new(),
      has_seen_compaction_versions: false,
    }
  }

  fn into_loaded_sync_state(self) -> (u64, HashMap<Uid, u64>) {
    (self.log_epoch, self.version_by_container)
  }

  fn apply_entry(&mut self, item: &Item) {
    self.record_version_for_item_add(item);
    self.item_by_id.insert(item.id.clone(), replay_item_state(item));
  }

  fn apply_update(&mut self, old_item: &Item, new_item: &Item) {
    let mut touched_container_ids = HashSet::new();

    if let Some(container_id) = maybe_container_id_for_child_item(old_item) {
      touched_container_ids.insert(container_id);
    }
    if let Some(container_id) = maybe_container_id_for_child_item(new_item) {
      touched_container_ids.insert(container_id);
    }

    if old_item.relationship_to_parent == RelationshipToParent::Attachment {
      if let Some(parent_id) = &old_item.parent_id {
        if let Some(container_id) = self.maybe_container_id_for_attachment_parent(parent_id) {
          touched_container_ids.insert(container_id);
        }
      }
    }
    if new_item.relationship_to_parent == RelationshipToParent::Attachment {
      if let Some(parent_id) = &new_item.parent_id {
        if let Some(container_id) = self.maybe_container_id_for_attachment_parent(parent_id) {
          touched_container_ids.insert(container_id);
        }
      }
    }

    self.bump_containers(touched_container_ids);
    self.item_by_id.insert(new_item.id.clone(), replay_item_state(new_item));
  }

  fn apply_delete(&mut self, old_item: &Item) {
    let mut touched_container_ids = HashSet::new();

    if let Some(container_id) = maybe_container_id_for_child_item(old_item) {
      touched_container_ids.insert(container_id);
    }
    if old_item.relationship_to_parent == RelationshipToParent::Attachment {
      if let Some(parent_id) = &old_item.parent_id {
        if let Some(container_id) = self.maybe_container_id_for_attachment_parent(parent_id) {
          touched_container_ids.insert(container_id);
        }
      }
    }

    self.bump_containers(touched_container_ids);
    self.item_by_id.remove(&old_item.id);
  }

  fn record_compaction_version(&mut self, container_id: &Uid, version: u64) {
    if !self.has_seen_compaction_versions {
      self.version_by_container.clear();
      self.has_seen_compaction_versions = true;
    }
    self.version_by_container.insert(container_id.clone(), version);
  }

  fn record_log_epoch(&mut self, epoch: u64) {
    self.log_epoch = epoch;
  }

  fn record_version_for_item_add(&mut self, item: &Item) {
    let mut touched_container_ids = HashSet::new();

    if let Some(container_id) = maybe_container_id_for_child_item(item) {
      touched_container_ids.insert(container_id);
    }
    if item.relationship_to_parent == RelationshipToParent::Attachment {
      if let Some(parent_id) = &item.parent_id {
        if let Some(container_id) = self.maybe_container_id_for_attachment_parent(parent_id) {
          touched_container_ids.insert(container_id);
        }
      }
    }

    self.bump_containers(touched_container_ids);
  }

  /// As for ItemDb::maybe_container_id_for_attachment_parent.
  fn maybe_container_id_for_attachment_parent(&self, parent_id: &Uid) -> Option<Uid> {
    let parent_item = self.item_by_id.get(parent_id)?;
    match parent_item.relationship_to_parent {
      RelationshipToParent::Child => parent_item.parent_id.clone(),
      RelationshipToParent::Attachment => {
        let grandparent_item = self.item_by_id.get(parent_item.parent_id.as_ref()?)?;
        if grandparent_item.relationship_to_parent == RelationshipToParent::Child {
          grandparent_item.parent_id.clone()
        } else {
          None
        }
      }
      _ => None,
    }
  }

  fn bump_containers(&mut self, container_ids: HashSet<Uid>) {
    for container_id in container_ids {
      let version = self.version_by_container.entry(container_id).or_insert(0);
      *version += 1;
    }
  }
}

impl LogReplayObserver<Item> for ContainerVersionReplayState {
  fn on_descriptor(
    &mut self,
    descriptor_record: &Map<String, Value>,
    _version: i64,
    _value_type: &str,
  ) -> InfuResult<()> {
    let epoch = json::get_integer_field(descriptor_record, "epoch")?.ok_or("Item log descriptor missing 'epoch'.")?;
    if epoch < 0 {
      return Err(format!("Item log descriptor had negative epoch {}.", epoch).into());
    }
    self.record_log_epoch(epoch as u64);
    Ok(())
  }

  fn on_entry(&mut self, entry: &Item) -> InfuResult<()> {
    self.apply_entry(entry);
    Ok(())
  }

  fn on_update(&mut self, old: &Item, new: &Item, update_record: &Map<String, Value>) -> InfuResult<()> {
    // The server-only reference changes neither the container snapshot nor its live sync version.
    if update_record.len() == 3 && update_record.contains_key(OBJECT_VERSION_ID_FIELD) {
      return Ok(());
    }
    self.apply_update(old, new);
    Ok(())
  }

  fn on_replace(&mut self, old: &Item, new: &Item) -> InfuResult<()> {
    self.apply_update(old, new);
    Ok(())
  }

  fn on_delete(&mut self, old: &Item) -> InfuResult<()> {
    self.apply_delete(old);
    Ok(())
  }

  fn on_custom_record(&mut self, record: &Map<String, Value>) -> InfuResult<bool> {
    let record_type = json::get_string_field(record, "__recordType")?;
    match record_type.as_deref() {
      Some("containerVersion") => {
        let container_id =
          json::get_string_field(record, "containerId")?.ok_or("Container version record missing 'containerId'.")?;
        let version =
          json::get_integer_field(record, "version")?.ok_or("Container version record missing 'version'.")?;
        if version < 0 {
          return Err(
            format!("Container version record for '{}' had negative version {}.", container_id, version).into(),
          );
        }
        self.record_compaction_version(&container_id, version as u64);
        Ok(true)
      }
      _ => Ok(false),
    }
  }
}

struct ItemLogDescriptorRecord<'a> {
  version: i64,
  value_type: &'a str,
  epoch: u64,
}

impl Serialize for ItemLogDescriptorRecord<'_> {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: serde::Serializer,
  {
    const NUM_FIELDS: usize = 4;
    let mut state = serializer.serialize_struct("ItemLogDescriptorRecord", NUM_FIELDS)?;
    state.serialize_field("__recordType", "descriptor")?;
    state.serialize_field("version", &self.version)?;
    state.serialize_field("valueType", &self.value_type)?;
    state.serialize_field("epoch", &self.epoch)?;
    state.end()
  }
}

struct ContainerVersionRecord {
  container_id: Uid,
  version: u64,
}

impl Serialize for ContainerVersionRecord {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: serde::Serializer,
  {
    const NUM_FIELDS: usize = 3;
    let mut state = serializer.serialize_struct("ContainerVersionRecord", NUM_FIELDS)?;
    state.serialize_field("__recordType", "containerVersion")?;
    state.serialize_field("containerId", &self.container_id)?;
    state.serialize_field("version", &self.version)?;
    state.end()
  }
}

fn replay_item_state(item: &Item) -> ReplayItemState {
  ReplayItemState { parent_id: item.parent_id.clone(), relationship_to_parent: item.relationship_to_parent.clone() }
}

fn maybe_container_id_for_child_item(item: &Item) -> Option<Uid> {
  if item.relationship_to_parent == RelationshipToParent::Child { item.parent_id.clone() } else { None }
}

async fn initialize_item_log(path: &PathBuf, epoch: u64) -> InfuResult<()> {
  let file = File::create(path).await?;
  let mut writer = BufWriter::new(file);
  let descriptor =
    ItemLogDescriptorRecord { version: CURRENT_ITEM_LOG_VERSION, value_type: Item::value_type_identifier(), epoch };
  writer.write_all(serde_json::to_string(&descriptor)?.as_bytes()).await?;
  writer.write_all("\n".as_bytes()).await?;
  writer.flush().await?;
  Ok(())
}

/// Prepare current-schema output without loading temporary data into live indexes or advancing live epochs.
pub(crate) async fn write_compacted_item_log(source: &Path, candidate: &Path, user: &User) -> InfuResult<()> {
  info!("Replaying item log '{}' for account '{}' before compaction.", source.display(), user.id);
  let mut replay = ContainerVersionReplayState::new();
  let store = KVStore::<Item>::init_with_observer(
    source.to_str().ok_or("Item log path must be valid UTF-8.")?,
    CURRENT_ITEM_LOG_VERSION,
    &mut replay,
  )
  .await?;
  validate_stored_fields(&store, CURRENT_ITEM_LOG_VERSION)?;
  let (epoch, versions) = replay.into_loaded_sync_state();
  info!(
    "Replayed item log '{}' for account '{}': {} live items, epoch {}, {} container versions; candidate '{}'.",
    source.display(),
    user.id,
    store.get_iter().len(),
    epoch,
    versions.len(),
    candidate.display()
  );
  let file = OpenOptions::new().write(true).truncate(true).open(candidate).await?;
  write_compacted_items(&store, epoch, &versions, user, file, candidate).await
}

fn compacted_item_json(item: &Item, orphaned_ids: &HashSet<Uid>, home_id: &Uid) -> InfuResult<Map<String, Value>> {
  if !orphaned_ids.contains(&item.id) {
    return item.to_json();
  }
  let mut repaired = item.clone();
  repaired.parent_id = Some(home_id.clone());
  repaired.relationship_to_parent = RelationshipToParent::Child;
  repaired.field = None;
  // Placeholder records forbid spatial coordinates; preserving that absence keeps orphan repair replayable.
  if is_positionable_type(repaired.item_type) {
    repaired.spatial_position_gr = Some(Vector { x: 0, y: 0 });
  }
  repaired.pinned_to = None;
  repaired.to_json()
}

async fn write_compacted_items(
  store: &KVStore<Item>,
  epoch: u64,
  container_versions: &HashMap<Uid, u64>,
  user: &User,
  file: File,
  candidate: &Path,
) -> InfuResult<()> {
  // The increment belongs only to the candidate. Discarding it leaves the active log and client epoch unchanged.
  // Replay accepts signed JSON integers, so reject an increment it would not be able to load.
  let next_epoch = epoch.checked_add(1).filter(|epoch| *epoch <= i64::MAX as u64).ok_or("Item log epoch overflow.")?;
  let roots = [&user.home_page_id, &user.trash_page_id, &user.dock_page_id, &user.queries_page_id];
  let mut descendants: HashMap<&str, Vec<&str>> = HashMap::new();
  for (_, item) in store.get_iter() {
    if matches!(item.relationship_to_parent, RelationshipToParent::Child | RelationshipToParent::Attachment) {
      if let Some(parent) = &item.parent_id {
        descendants.entry(parent.as_str()).or_default().push(item.id.as_str());
      }
    }
  }
  // Stable sibling order makes repeated candidate generation deterministic.
  for ids in descendants.values_mut() {
    ids.sort();
  }
  let mut visited = HashSet::new();
  let mut ordered_ids = Vec::new();
  for root in roots {
    let before = visited.len();
    store.get(root).ok_or_else(|| format!("Root item '{}' does not exist.", root))?;
    let mut stack = vec![root.as_str()];
    while let Some(id) = stack.pop() {
      if !visited.insert(id) {
        continue;
      }
      ordered_ids.push(id);
      if let Some(ids) = descendants.get(id) {
        stack.extend(ids.iter().rev().copied());
      }
    }
    debug!(
      "Compaction traversal for account '{}': root '{}', {} newly visited items ({} total).",
      user.id,
      root,
      visited.len() - before,
      visited.len()
    );
  }
  // Only persisted roots confer reachability. Queries includes Skills and its descendants.
  // Virtual search-status pages are not roots, and detached parentless items still need repair.
  let orphaned_ids: HashSet<Uid> =
    store.get_iter().filter(|(id, _)| !visited.contains(id.as_str())).map(|(id, _)| id.clone()).collect();
  let mut orphan_order: Vec<&str> = orphaned_ids.iter().map(String::as_str).collect();
  orphan_order.sort();
  for id in &orphan_order {
    warn!("Compaction candidate '{}' reparents unreachable item '{}' to Home as a child.", candidate.display(), id);
  }

  let mut writer = BufWriter::new(file);
  let descriptor = ItemLogDescriptorRecord {
    version: CURRENT_ITEM_LOG_VERSION,
    value_type: Item::value_type_identifier(),
    epoch: next_epoch,
  };
  writer.write_all(serde_json::to_string(&descriptor)?.as_bytes()).await?;
  writer.write_all(b"\n").await?;
  for id in ordered_ids.into_iter().chain(orphan_order) {
    let item = store.get(id).ok_or_else(|| format!("Item '{}' disappeared during compaction.", id))?;
    let record = compacted_item_json(item, &orphaned_ids, &user.home_page_id)?;
    writer.write_all(serde_json::to_string(&record)?.as_bytes()).await?;
    writer.write_all(b"\n").await?;
  }
  // Preserve the loaded versions, including records for deleted containers. Live containers without
  // a recorded version need an explicit zero so entry replay cannot invent new versions after compaction.
  let mut expected_versions = container_versions.clone();
  for (_, item) in store.get_iter().filter(|(_, item)| holds_children_item_type(item.item_type)) {
    expected_versions.entry(item.id.clone()).or_insert(0);
  }
  let mut version_ids: Vec<&Uid> = expected_versions.keys().collect();
  version_ids.sort();
  for id in version_ids {
    let record = ContainerVersionRecord { container_id: id.clone(), version: expected_versions[id] };
    writer.write_all(serde_json::to_string(&record)?.as_bytes()).await?;
    writer.write_all(b"\n").await?;
  }
  writer.flush().await?;
  writer.into_inner().sync_all().await?;

  info!(
    "Replaying item compaction candidate '{}' for account '{}': verifying {} live values, {} container versions, epoch {} -> {}.",
    candidate.display(),
    user.id,
    store.get_iter().len(),
    expected_versions.len(),
    epoch,
    next_epoch
  );
  let mut replay = ContainerVersionReplayState::new();
  let compacted = KVStore::<Item>::init_with_observer(
    candidate.to_str().ok_or("Compaction candidate path must be valid UTF-8.")?,
    CURRENT_ITEM_LOG_VERSION,
    &mut replay,
  )
  .await?;
  if compacted.get_iter().count() != store.get_iter().count() {
    return Err("Compaction changed the number of live items.".into());
  }
  for (id, original) in store.get_iter() {
    let actual = compacted.get(id).ok_or_else(|| format!("Compaction lost item '{}'.", id))?;
    if actual.to_json()? != compacted_item_json(original, &orphaned_ids, &user.home_page_id)? {
      return Err(format!("Compaction unexpectedly changed item '{}'.", id).into());
    }
  }
  let (actual_epoch, actual_versions) = replay.into_loaded_sync_state();
  if actual_epoch != next_epoch || actual_versions != expected_versions {
    return Err("Compaction changed container versions or produced an incorrect epoch.".into());
  }
  info!(
    "Validated compaction candidate '{}': {} items, {} orphan repairs, epoch {} -> {}.",
    candidate.display(),
    store.get_iter().count(),
    orphaned_ids.len(),
    epoch,
    next_epoch
  );
  Ok(())
}

impl ItemDb {
  pub fn init(data_dir: &str) -> ItemDb {
    ItemDb {
      data_dir: String::from(data_dir),
      store_by_user_id: HashMap::new(),
      dirty_user_ids: HashSet::new(),
      loaded_log_epoch_by_user_id: HashMap::new(),
      loaded_container_versions_by_user_id: HashMap::new(),
      owner_id_by_item_id: HashMap::new(),
      children_of: HashMap::new(),
      attachments_of: HashMap::new(),
      linked_from: HashMap::new(),
      group_members: HashMap::new(),
      field_readers: HashMap::new(),
    }
  }

  pub fn data_dir(&self) -> &str {
    &self.data_dir
  }

  /// Write a compacted candidate, leaving installation to the operator.
  pub async fn compact(&self, user: &User) -> InfuResult<()> {
    let store = self.store_by_user_id.get(&user.id).ok_or(format!("no item store for user: {}", &user.id))?;
    let log_epoch = self.loaded_log_epoch_for_user(&user.id);
    let container_versions = self.loaded_container_versions_for_user(&user.id);
    let log_path = self.log_path(&user.id)?.with_file_name("items.json.compacted");
    // Keep the manual command's existing output path and refusal to overwrite a previous candidate.
    let file = OpenOptions::new().write(true).create_new(true).open(&log_path).await?;
    write_compacted_items(store, log_epoch, &container_versions, user, file, &log_path).await
  }

  pub async fn load_user_items(&mut self, user_id: &str, creating: bool) -> InfuResult<()> {
    info!("Loading items for user {}{}.", user_id, if creating { " (creating)" } else { "" });

    let log_path = self.log_path(user_id)?;
    let log_path_str = log_path.as_path().to_str().unwrap();

    if creating {
      if path_exists(&log_path).await {
        return Err(format!("Items log file '{}' already exists for user '{}'.", log_path_str, user_id).into());
      }
      initialize_item_log(&log_path, 0).await?;
    } else {
      if !path_exists(&log_path).await {
        return Err(format!("Items log file '{}' does not exist for user '{}'.", log_path_str, user_id).into());
      }
    }

    let mut container_version_state = ContainerVersionReplayState::new();
    let store: KVStore<Item> =
      KVStore::init_with_observer(log_path_str, CURRENT_ITEM_LOG_VERSION, &mut container_version_state).await?;
    validate_stored_fields(&store, CURRENT_ITEM_LOG_VERSION)?;
    for (_id, item) in store.get_iter() {
      self.add_to_indexes(item)?;
    }
    self.store_by_user_id.insert(String::from(user_id), store);
    let (loaded_log_epoch, loaded_container_versions) = container_version_state.into_loaded_sync_state();
    self.loaded_log_epoch_by_user_id.insert(String::from(user_id), loaded_log_epoch);
    self.loaded_container_versions_by_user_id.insert(String::from(user_id), loaded_container_versions);

    info!(
      "Loaded items for account '{}': {} live items, epoch {}, {} recorded container versions.",
      user_id,
      self.store_by_user_id.get(user_id).map(|store| store.get_iter().len()).unwrap_or(0),
      loaded_log_epoch,
      self.loaded_container_versions_by_user_id.get(user_id).map(HashMap::len).unwrap_or(0)
    );

    Ok(())
  }

  fn add_to_indexes(&mut self, item: &Item) -> InfuResult<()> {
    self.owner_id_by_item_id.insert(item.id.clone(), item.owner_id.clone());
    match &item.parent_id {
      Some(parent_id) => match item.relationship_to_parent {
        RelationshipToParent::Child => match self.children_of.get_mut(parent_id) {
          Some(children) => {
            children.push(item.id.clone());
          }
          None => {
            self.children_of.insert(parent_id.clone(), vec![item.id.clone()]);
          }
        },
        RelationshipToParent::Attachment => match self.attachments_of.get_mut(parent_id) {
          Some(attachments) => {
            attachments.push(item.id.clone());
          }
          None => {
            self.attachments_of.insert(parent_id.clone(), vec![item.id.clone()]);
          }
        },
        RelationshipToParent::NoParent => {
          return Err(
            format!(
              "'no-parent' relationship to parent for item '{}' is not valid because it is not a root item.",
              item.id
            )
            .into(),
          );
        }
      },
      None => {
        if item.relationship_to_parent != RelationshipToParent::NoParent {
          return Err(
            format!(
              "Relationship to parent for root page item '{}' must be 'no-parent', not '{}'.",
              item.id,
              item.relationship_to_parent.as_str()
            )
            .into(),
          );
        }
      }
    }
    self.index_references(item);
    for id in Self::field_sources(item) {
      self.field_readers.entry(id.clone()).or_default().insert(item.id.clone());
    }
    if let Some(group_id) = item.group_id.as_ref() {
      self.group_members.entry(group_id.clone()).or_default().push(item.id.clone());
    }
    Ok(())
  }

  fn index_references(&mut self, item: &Item) {
    for target_id in referenced_item_ids(item) {
      self.linked_from.entry(target_id).or_default().push(item.id.clone());
    }
  }

  // Check the old indexes before writing, but leave them intact until the log append succeeds.
  // Otherwise a failed save makes get-items report "Unknown item" when the client tries to revert it.
  fn prepare_index_removal(&self, item: &Item) -> InfuResult<Vec<Uid>> {
    if self.owner_id_by_item_id.get(&item.id) != Some(&item.owner_id) {
      return Err(format!("Item '{}' has no matching owner index.", item.id).into());
    }
    match (&item.parent_id, &item.relationship_to_parent) {
      (Some(parent), RelationshipToParent::Child) => {
        if !self.children_of.contains_key(parent) {
          return Err(format!("Item '{}' parent '{}' is missing a children_of index.", item.id, parent).into());
        }
      }
      (Some(parent), RelationshipToParent::Attachment) => {
        if !self.attachments_of.contains_key(parent) {
          return Err(format!("Item '{}' parent '{}' is missing an attachments_of index.", item.id, parent).into());
        }
      }
      (None, RelationshipToParent::NoParent) => {}
      _ => return Err(format!("Invalid parent relationship for item '{}'.", item.id).into()),
    }
    let targets = referenced_item_ids(item);
    for target in &targets {
      if !self.linked_from.contains_key(target) {
        return Err(format!("Item '{}' reference to '{}' is missing a linked_from index.", item.id, target).into());
      }
    }
    if let Some(group) = &item.group_id
      && !self.group_members.contains_key(group)
    {
      return Err(format!("Item '{}' group '{}' is missing a group_members index.", item.id, group).into());
    }
    Ok(targets)
  }

  fn remove_from_indexes(&mut self, item: &Item, targets: Vec<Uid>) {
    let remove_member = |index: &mut HashMap<Uid, Vec<Uid>>, key: &Uid| {
      if let Some(members) = index.get_mut(key) {
        members.retain(|id| id != &item.id);
        if members.is_empty() {
          index.remove(key);
        }
      }
    };

    self.owner_id_by_item_id.remove(&item.id);
    if let Some(parent) = &item.parent_id {
      match item.relationship_to_parent {
        RelationshipToParent::Child => remove_member(&mut self.children_of, parent),
        RelationshipToParent::Attachment => remove_member(&mut self.attachments_of, parent),
        RelationshipToParent::NoParent => unreachable!(),
      }
    }
    self.remove_field_reader(item);
    for target in targets {
      remove_member(&mut self.linked_from, &target);
    }
    if let Some(group) = &item.group_id {
      remove_member(&mut self.group_members, group);
    }
  }

  /// The container whose snapshot includes an attachment of the item with id parent_id. Container snapshots include
  /// the attachments of children and the attachments of those attachments.
  fn maybe_container_id_for_attachment_parent(&self, parent_id: &Uid) -> InfuResult<Option<Uid>> {
    let parent_item = self.get(parent_id)?;
    match parent_item.relationship_to_parent {
      RelationshipToParent::Child => Ok(parent_item.parent_id.clone()),
      RelationshipToParent::Attachment => {
        let Some(grandparent_item) = parent_item.parent_id.as_ref().and_then(|id| self.get(id).ok()) else {
          return Ok(None);
        };
        if grandparent_item.relationship_to_parent == RelationshipToParent::Child {
          Ok(grandparent_item.parent_id.clone())
        } else {
          Ok(None)
        }
      }
      _ => Ok(None),
    }
  }

  fn bump_loaded_container_versions(&mut self, user_id: &Uid, container_ids: HashSet<Uid>) {
    let versions_by_container = self.loaded_container_versions_by_user_id.entry(user_id.clone()).or_default();
    for container_id in container_ids {
      let version = versions_by_container.entry(container_id).or_insert(0);
      *version += 1;
    }
  }

  fn record_loaded_container_versions_for_item_add(&mut self, item: &Item) -> InfuResult<()> {
    let mut touched_container_ids = HashSet::new();
    if let Some(container_id) = maybe_container_id_for_child_item(item) {
      touched_container_ids.insert(container_id);
    }
    if item.relationship_to_parent == RelationshipToParent::Attachment {
      if let Some(parent_id) = &item.parent_id {
        if let Some(container_id) = self.maybe_container_id_for_attachment_parent(parent_id)? {
          touched_container_ids.insert(container_id);
        }
      }
    }
    self.bump_loaded_container_versions(&item.owner_id, touched_container_ids);
    Ok(())
  }

  fn record_loaded_container_versions_for_item_update(&mut self, old_item: &Item, new_item: &Item) -> InfuResult<()> {
    let mut touched_container_ids = HashSet::new();
    if let Some(container_id) = maybe_container_id_for_child_item(old_item) {
      touched_container_ids.insert(container_id);
    }
    if let Some(container_id) = maybe_container_id_for_child_item(new_item) {
      touched_container_ids.insert(container_id);
    }
    if old_item.relationship_to_parent == RelationshipToParent::Attachment {
      if let Some(parent_id) = &old_item.parent_id {
        if let Some(container_id) = self.maybe_container_id_for_attachment_parent(parent_id)? {
          touched_container_ids.insert(container_id);
        }
      }
    }
    if new_item.relationship_to_parent == RelationshipToParent::Attachment {
      if let Some(parent_id) = &new_item.parent_id {
        if let Some(container_id) = self.maybe_container_id_for_attachment_parent(parent_id)? {
          touched_container_ids.insert(container_id);
        }
      }
    }
    self.bump_loaded_container_versions(&new_item.owner_id, touched_container_ids);
    Ok(())
  }

  fn record_loaded_container_versions_for_item_delete(&mut self, item: &Item) -> InfuResult<()> {
    let mut touched_container_ids = HashSet::new();
    if let Some(container_id) = maybe_container_id_for_child_item(item) {
      touched_container_ids.insert(container_id);
    }
    if item.relationship_to_parent == RelationshipToParent::Attachment {
      if let Some(parent_id) = &item.parent_id {
        if let Some(container_id) = self.maybe_container_id_for_attachment_parent(parent_id)? {
          touched_container_ids.insert(container_id);
        }
      }
    }
    self.bump_loaded_container_versions(&item.owner_id, touched_container_ids);
    Ok(())
  }

  /// Call before the first mutation of a multi-item plan while holding the write lock.
  /// An attachment's holder may itself be added by the plan and have no index entry yet.
  pub(crate) fn validate_field_writes<'a>(&'a self, items: impl IntoIterator<Item = &'a Item>) -> InfuResult<()> {
    let mut claims = FieldClaims::default();
    let mut checked = HashSet::new();
    let mut written = HashSet::new();
    for item in items {
      item.validate_fields()?;
      // Mirror write order. A move can release a name used by a later move
      // (including reverse-order undo). Never free a field ahead of its move.
      if !checked.is_empty() && self.owner_id_by_item_id.contains_key(&item.id) {
        let old = self.get(&item.id)?;
        if let (Some(parent), Some(name)) = (&old.parent_id, &old.field)
          && checked.contains(parent)
        {
          claims.0.remove(&(parent, name.to_ascii_lowercase()));
        }
      }
      written.insert(&item.id);
      if item.field.is_none() {
        continue;
      }
      let parent = item.parent_id.as_ref().ok_or("A named attachment needs a parent.")?;
      if checked.insert(parent)
        && let Some(ids) = self.attachments_of.get(parent)
      {
        for id in ids {
          if !written.contains(id) {
            claims.claim(self.get(id)?)?;
          }
        }
      }
      claims.claim(item)?;
    }
    Ok(())
  }

  pub async fn add(&mut self, item: Item) -> InfuResult<()> {
    if item.object_version_id.is_some() {
      return Err("A new item cannot already own a published transcript.".into());
    }
    validate_work_definition(&item)?;
    if item.field.is_some() {
      self.validate_new_parent(&item)?;
      self.validate_field_writes([&item])?;
    }
    self.dirty_user_ids.insert(item.owner_id.clone());
    self
      .store_by_user_id
      .get_mut(&item.owner_id)
      .ok_or(format!("Item store has not been loaded for user '{}'.", item.owner_id))?
      .add(item.clone())
      .await?;
    self.add_to_indexes(&item)?;
    self.record_loaded_container_versions_for_item_add(&item)
  }

  pub async fn remove(&mut self, id: &Uid) -> InfuResult<Item> {
    let owner_id = self
      .owner_id_by_item_id
      .get(id)
      .ok_or(format!("Unknown item '{}' - corresponding user item store may not be loaded.", id))?;

    if let Some(children) = self.children_of.get(id) {
      if children.len() > 0 {
        return Err(
          format!("Cannot remove item '{}' because it has child items. {} of them.", id, children.len()).into(),
        );
      }
    }

    if let Some(attachments) = self.attachments_of.get(id) {
      if attachments.len() > 0 {
        return Err(
          format!("Cannot remove item '{}' because it has attachment items. {} of them.", id, attachments.len()).into(),
        );
      }
    }

    let store =
      self.store_by_user_id.get(owner_id).ok_or(format!("Item store is not loaded for user '{}'.", owner_id))?;
    let item_to_check = store.get(id).ok_or(format!("Item with id '{}' is missing.", id))?;

    if item_to_check.relationship_to_parent == RelationshipToParent::NoParent {
      return Err(format!("Cannot remove item '{}' because it is a root page for user '{}'.", id, owner_id).into());
    }

    let targets = self.prepare_index_removal(item_to_check)?;
    let store =
      self.store_by_user_id.get_mut(owner_id).ok_or(format!("Item store is not loaded for user '{}'.", owner_id))?;
    let item = store
      .remove(id)
      .await
      .map_err(|e| e.with_context(format!("Failed to append deletion of item '{id}' to items.json")))?;

    self.dirty_user_ids.insert(owner_id.clone());
    self.remove_from_indexes(&item, targets);
    self.record_loaded_container_versions_for_item_delete(&item)?;
    Ok(item)
  }

  /// Commit a completed upload while holding the database lock. A retry, a competing publication or
  /// a deletion can make the result stale. False means no write, including when this key is already live.
  pub(crate) async fn advance_query_object_version(
    &mut self,
    owner_id: &Uid,
    item_id: &Uid,
    expected: Option<u32>,
    version: u32,
  ) -> InfuResult<bool> {
    let Some(owner) = self.owner_id_by_item_id.get(item_id) else {
      return Ok(false);
    };
    if owner != owner_id {
      return Err("Query owner mismatch.".into());
    }
    let store = self.store_by_user_id.get_mut(owner_id).ok_or("Query item store is not loaded.")?;
    let current = store.get(item_id).ok_or("Indexed query is missing from its item store.")?;
    if current.item_type != ItemType::Search || &current.owner_id != owner_id {
      return Err("Expected a query owned by the publishing user.".into());
    }
    if current.object_version_id != expected {
      return Ok(false);
    }
    let minimum = expected.unwrap_or(0).checked_add(1).ok_or("Query object versions exhausted.")?;
    if version < minimum {
      return Err("A published object version must advance.".into());
    }

    // Start from the latest item so edits made during the upload survive. No indexed or client-visible
    // field changes, so only the item log and backup tracking need updating.
    let mut updated = current.clone();
    updated.object_version_id = Some(version);
    store.update(updated).await.map_err(|e| e.with_context(format!("Failed to publish query '{item_id}'")))?;
    self.dirty_user_ids.insert(owner_id.clone());
    Ok(true)
  }

  pub async fn update(&mut self, item: &Item) -> InfuResult<()> {
    validate_work_definition(item)?;
    let old_item = self
      .store_by_user_id
      .get(&item.owner_id)
      .ok_or(format!("Item store has not been loaded for user '{}'.", item.owner_id))?
      .get(&item.id)
      .ok_or(format!("Request was made to update item '{}', but it does not exist.", item.id))?
      .clone();

    if old_item.object_version_id != item.object_version_id {
      return Err("Ordinary item edits cannot change objectVersionId.".into());
    }
    let update_json_map = Item::create_json_update(&old_item, item)?;
    if update_json_map.len() == 2 {
      // "__recordType" and "id" and nothing else.
      debug!("Request was made to update item '{}', but nothing has changed.", item.id);
      return Ok(());
    }

    // Paranoid validation of circumstances which should never occur unless there is a bug on the client. It must
    // finish before anything is mutated: a failure in add_to_indexes after the store update leaves the item
    // persisted but missing from the indexes.
    if old_item.parent_id != item.parent_id || old_item.relationship_to_parent != item.relationship_to_parent {
      self.validate_new_parent(item)?;
    }
    if item.field.is_some() && (old_item.field != item.field || old_item.parent_id != item.parent_id) {
      self.validate_field_writes([item])?;
    }

    let targets = self.prepare_index_removal(&old_item)?;
    self
      .store_by_user_id
      .get_mut(&item.owner_id)
      .ok_or(format!("Item store has not been loaded for user '{}'.", item.owner_id))?
      .update(item.clone())
      .await
      .map_err(|e| e.with_context(format!("Failed to append update of item '{}' to items.json", item.id)))?;
    self.dirty_user_ids.insert(item.owner_id.clone());
    self.remove_from_indexes(&old_item, targets);
    self.add_to_indexes(item)?;
    self.record_loaded_container_versions_for_item_update(&old_item, item)
  }

  /// A field rename never changes an indexed relationship, link or work definition.
  /// Reject any other edit here because this path deliberately leaves those indexes intact.
  pub(crate) async fn rename_fields(&mut self, owner: &Uid, changes: &[(Item, Item)]) -> InfuResult<()> {
    self.validate_field_writes(changes.iter().map(|(_, item)| item))?;
    for (_, item) in changes {
      let old = self.get(&item.id)?;
      if &old.owner_id != owner
        || &item.owner_id != owner
        || Item::create_json_update(old, item)?
          .keys()
          .any(|key| !matches!(key.as_str(), "__recordType" | "id" | "field" | "tableColumns" | "lastModifiedDate"))
      {
        return Err("Unexpected change during field rename.".into());
      }
      if item.relationship_to_parent == RelationshipToParent::Attachment {
        self.maybe_container_id_for_attachment_parent(item.parent_id.as_ref().ok_or("Missing holder.")?)?;
      }
    }
    self.persist_field_changes(owner, changes).await
  }

  /// The heading and the moves to Trash must survive a failed write together. Unlike a
  /// rename, the moves replace attachment indexes with child indexes.
  pub(crate) async fn delete_table_column(&mut self, owner: &Uid, changes: &[(Item, Item)]) -> InfuResult<()> {
    self.validate_field_writes(changes.iter().map(|(_, item)| item))?;
    let mut removals = Vec::new();
    for (old, item) in changes {
      if &old.owner_id != owner || &item.owner_id != owner || old.id != item.id {
        return Err("Unexpected item during column deletion.".into());
      }
      if old.parent_id != item.parent_id || old.relationship_to_parent != item.relationship_to_parent {
        self.validate_new_parent(item)?;
      }
      if old.relationship_to_parent == RelationshipToParent::Attachment {
        self.maybe_container_id_for_attachment_parent(old.parent_id.as_ref().ok_or("Missing holder.")?)?;
      }
      removals.push(self.prepare_index_removal(old)?);
    }
    self.persist_field_changes(owner, changes).await?;
    for ((old, item), targets) in changes.iter().zip(removals) {
      self.remove_from_indexes(old, targets);
      self.add_to_indexes(item)?;
    }
    Ok(())
  }

  async fn persist_field_changes(&mut self, owner: &Uid, changes: &[(Item, Item)]) -> InfuResult<()> {
    self
      .store_by_user_id
      .get_mut(owner)
      .ok_or("Missing item store.")?
      .update_atomically(changes.iter().map(|(_, item)| item.clone()).collect())
      .await?;
    self.dirty_user_ids.insert(owner.clone());
    for (old, item) in changes {
      self.record_loaded_container_versions_for_item_update(old, item)?;
    }
    Ok(())
  }

  /// Checks the parent and relationship an update moves an item to. Root pages never move, so a parentless
  /// result is always rejected.
  fn validate_new_parent(&self, item: &Item) -> InfuResult<()> {
    let store = self
      .store_by_user_id
      .get(&item.owner_id)
      .ok_or(format!("Item store has not been loaded for user '{}'.", item.owner_id))?;
    let parent_id =
      item.parent_id.as_ref().ok_or(format!("Request was made to update item '{}' to have no parent.", item.id))?;
    if parent_id == &item.id {
      return Err(format!("Request was made to update the parent of item '{}' to be itself.", item.id).into());
    }
    let parent_item = store.get(parent_id).ok_or(format!(
      "Request was made to update the parent of item '{}' to an item '{}' that doesn't exist.",
      item.id, parent_id
    ))?;
    match item.relationship_to_parent {
      RelationshipToParent::Child => {
        // A work item holds its answer. That nothing else goes in it is for the command handlers to check: the
        // runner and Detach write here directly.
        if !holds_children_item_type(parent_item.item_type) {
          return Err(format!("Request was made to update the parent of item '{}' to '{}' (relationship to parent 'child'), but it is not a container item.", item.id, parent_id).into());
        }
      }
      RelationshipToParent::Attachment => {
        if !is_attachments_item_type(parent_item.item_type) {
          return Err(format!("Request was made to update the parent of item '{}' to '{}' (relationship to parent 'attachment'), but it is not an attachments item.", item.id, parent_id).into());
        }
      }
      RelationshipToParent::NoParent => {
        return Err(
          format!(
            "Request was made to update item '{}' to have relationship 'no-parent', but it is not a root item.",
            item.id
          )
          .into(),
        );
      }
    }
    // Child and attachment relationships both set parent_id, so one walk covers moves into either kind of
    // descendant. The seen set stops an existing cycle from looping forever; such data is rejected too.
    let mut seen = HashSet::from([parent_id]);
    let mut current = parent_item;
    // Like the other ancestor walks, treat an empty-uid parent as the top rather than as a missing item.
    while let Some(ancestor_id) = current.parent_id.as_ref().filter(|id| !is_empty_uid(id)) {
      if ancestor_id == &item.id {
        return Err(
          format!("Request was made to move item '{}' into '{}', which is one of its descendants.", item.id, parent_id)
            .into(),
        );
      }
      if !seen.insert(ancestor_id) {
        return Err(format!("The ancestors of item '{}' contain a cycle at '{}'.", parent_id, ancestor_id).into());
      }
      current = store.get(ancestor_id).ok_or(format!(
        "Ancestor '{}' of item '{}' is missing, so the move of item '{}' cannot be checked.",
        ancestor_id, parent_id, item.id
      ))?;
    }
    Ok(())
  }

  /// Replace an item's stored type while retaining its placement.
  /// The underlying store writes the entire new item as a single log record.
  pub async fn replace_type(&mut self, item: &Item) -> InfuResult<()> {
    validate_work_definition(item)?;
    let old_item = self
      .store_by_user_id
      .get(&item.owner_id)
      .ok_or(format!("Item store has not been loaded for user '{}'.", item.owner_id))?
      .get(&item.id)
      .ok_or(format!("Request was made to replace item '{}', but it does not exist.", item.id))?
      .clone();
    if !matches!(
      (old_item.item_type, item.item_type),
      (ItemType::Page, ItemType::Table)
        | (ItemType::Table, ItemType::Page)
        | (ItemType::Page, ItemType::Composite)
        | (ItemType::Composite, ItemType::Page)
        // A work item replaced by its answer (Detach), which takes its place and id.
        | (ItemType::Work, ItemType::Note)
        | (ItemType::Work, ItemType::Text)
        | (ItemType::Work, ItemType::Composite)
        | (ItemType::Work, ItemType::Table)
        | (ItemType::Work, ItemType::Rating)
    ) || old_item.owner_id != item.owner_id
      || old_item.parent_id != item.parent_id
      || old_item.relationship_to_parent != item.relationship_to_parent
      || old_item.field != item.field
    {
      return Err(
        format!("Replacement of item '{}' must change only its type and non-indexed fields.", item.id).into(),
      );
    }
    self
      .store_by_user_id
      .get_mut(&item.owner_id)
      .ok_or(format!("Item store has not been loaded for user '{}'.", item.owner_id))?
      .replace(item.clone())
      .await?;
    self.remove_field_reader(&old_item);
    // None of the allowed source types have outgoing references. A detached note can
    // have its own hyperlinks, which were removed from the index with the old answer.
    self.index_references(item);
    self.dirty_user_ids.insert(item.owner_id.clone());
    self.record_loaded_container_versions_for_item_update(&old_item, item)
  }

  pub fn get(&self, id: &Uid) -> InfuResult<&Item> {
    let owner_id = self
      .owner_id_by_item_id
      .get(id)
      .ok_or(format!("Unknown item '{}' - corresponding user item store might not be loaded.", id))?;
    let store =
      self.store_by_user_id.get(owner_id).ok_or(format!("Item store is not loaded for user '{}'.", owner_id))?;
    Ok(store.get(id).ok_or(format!("Item with id '{}' is missing.", id))?)
  }

  pub fn get_children(&self, parent_id: &Uid) -> InfuResult<Vec<&Item>> {
    let owner_id = self
      .owner_id_by_item_id
      .get(parent_id)
      .ok_or(format!("Unknown item '{}' - corresponding user item store might not be loaded.", parent_id))?;
    let store =
      self.store_by_user_id.get(owner_id).ok_or(format!("Item store is not loaded for user '{}'.", owner_id))?;
    let children = self
      .children_of
      .get(parent_id)
      .unwrap_or(&vec![])
      .iter()
      .map(|id| store.get(&id))
      .collect::<Option<Vec<&Item>>>()
      .ok_or(format!("One or more children of '{}' are missing.", parent_id))?;
    Ok(children)
  }

  pub fn get_children_ids(&self, parent_id: &Uid) -> InfuResult<Vec<String>> {
    let children = self.children_of.get(parent_id).unwrap_or(&vec![]).iter().map(|c| (*c).clone()).collect();
    Ok(children)
  }

  pub fn get_attachments(&self, parent_id: &Uid) -> InfuResult<Vec<&Item>> {
    let owner_id = self
      .owner_id_by_item_id
      .get(parent_id)
      .ok_or(format!("Unknown item '{}' - corresponding user item store may not be loaded.", parent_id))?;
    let store =
      self.store_by_user_id.get(owner_id).ok_or(format!("Item store is not loaded for user '{}'.", owner_id))?;
    let attachments = self
      .attachments_of
      .get(parent_id)
      .unwrap_or(&vec![])
      .iter()
      .map(|id| store.get(&id))
      .collect::<Option<Vec<&Item>>>()
      .ok_or(format!("One or more attachments of '{}' are missing.", parent_id))?;
    Ok(attachments)
  }

  pub fn get_attachment_ids(&self, parent_id: &Uid) -> InfuResult<Vec<String>> {
    let children = self.attachments_of.get(parent_id).unwrap_or(&vec![]).iter().map(|a| (*a).clone()).collect();
    Ok(children)
  }

  fn field_sources(item: &Item) -> impl Iterator<Item = &Uid> {
    item.work.as_ref().and_then(|w| w.inputs.as_ref()).into_iter().flatten().filter_map(|input| match input {
      WorkInput::ChildrenField { container_id, .. } => Some(container_id),
      _ => None,
    })
  }

  fn remove_field_reader(&mut self, item: &Item) {
    for id in Self::field_sources(item) {
      if let Some(readers) = self.field_readers.get_mut(id) {
        readers.remove(&item.id);
        if readers.is_empty() {
          self.field_readers.remove(id);
        }
      }
    }
  }

  pub fn field_readers(&self, container_id: &Uid) -> impl Iterator<Item = &Item> {
    self.field_readers.get(container_id).into_iter().flatten().filter_map(|id| self.get(id).ok())
  }

  /// The ids of the links and notes that refer to the item, from all loaded users.
  pub fn get_linked_from_ids(&self, target_id: &Uid) -> Vec<Uid> {
    self.linked_from.get(target_id).cloned().unwrap_or_default()
  }

  /// The container holding the group: the parent of at least two of the children carrying `group_id`. A group id
  /// left on a single child is not a group.
  pub fn group_container_id(&self, group_id: &Uid) -> Option<Uid> {
    let mut counts = HashMap::<&Uid, usize>::new();
    for member_id in self.group_members.get(group_id)? {
      let Some(member) = self.get(member_id).ok() else {
        continue;
      };
      if member.relationship_to_parent != RelationshipToParent::Child {
        continue;
      }
      let Some(parent_id) = member.parent_id.as_ref() else {
        continue;
      };
      let count = counts.entry(parent_id).or_default();
      *count += 1;
      if *count == 2 {
        return Some(parent_id.clone());
      }
    }
    None
  }

  pub fn all_loaded_items(&self) -> Vec<ItemAndUserId> {
    // TODO (LOW): Proper use of iterators...
    let mut result = vec![];
    for v in self.owner_id_by_item_id.iter() {
      result.push(ItemAndUserId { item_id: v.0.clone(), user_id: v.1.clone() });
    }
    result
  }

  /// All items owned by the user, in no particular order. Empty if the user's item store is not loaded.
  pub fn user_items(&self, user_id: &Uid) -> impl Iterator<Item = &Item> {
    self.store_by_user_id.get(user_id).into_iter().flat_map(|store| store.get_iter().map(|(_, item)| item))
  }

  /// The number of pages the user has made, not counting their home, trash, dock and queries pages, counted only up
  /// to `limit`. This runs on every session validation, and callers only need to know whether there are few.
  pub fn user_page_count_up_to(&self, user: &User, limit: usize) -> usize {
    let Some(store) = self.store_by_user_id.get(&user.id) else { return 0 };
    let system_page_ids = [&user.home_page_id, &user.trash_page_id, &user.dock_page_id, &user.queries_page_id];
    store
      .get_iter()
      .filter(|(id, item)| item.item_type == ItemType::Page && !system_page_ids.contains(id))
      .take(limit)
      .count()
  }

  /// Include account preference updates in the next user backup, even without an item edit.
  pub fn mark_user_dirty(&mut self, user_id: &Uid) {
    self.dirty_user_ids.insert(user_id.clone());
  }

  pub fn all_dirty_user_ids(&mut self) -> Vec<String> {
    let result = self
      .store_by_user_id
      .iter()
      .filter(|kv| self.dirty_user_ids.contains(kv.0))
      .map(|s| s.0.clone())
      .collect::<Vec<String>>();
    self.dirty_user_ids.clear();
    result
  }

  pub(super) fn log_path(&self, user_id: &str) -> InfuResult<PathBuf> {
    let mut log_path = expand_tilde(&self.data_dir).ok_or("Could not interpret path.")?;
    log_path.push(String::from("user_") + user_id);
    log_path.push("items.json");
    Ok(log_path)
  }

  pub fn loaded_container_versions_for_user(&self, user_id: &Uid) -> HashMap<Uid, u64> {
    self.loaded_container_versions_by_user_id.get(user_id).cloned().unwrap_or_default()
  }

  pub fn loaded_log_epoch_for_user(&self, user_id: &Uid) -> u64 {
    self.loaded_log_epoch_by_user_id.get(user_id).copied().unwrap_or(0)
  }
}

fn migrate_descriptor(kvs: &Map<String, Value>, expected_version: i64) -> InfuResult<Map<String, Value>> {
  let descriptor_version =
    json::get_integer_field(kvs, "version")?.ok_or("Descriptor 'version' field is not present.")?;
  if descriptor_version != expected_version {
    return Err(format!("Descriptor version is {}, but {} was expected.", descriptor_version, expected_version).into());
  }
  let value_type = json::get_string_field(kvs, "valueType")?.ok_or("Descriptor 'valueType' field is not present.")?;
  if value_type != Item::value_type_identifier() {
    return Err(
      format!("Descriptor value_type is '{}', expecting '{}'.", &value_type, Item::value_type_identifier()).into(),
    );
  }
  let mut result = kvs.clone();
  result.insert(String::from("version"), Value::Number(((expected_version + 1) as i64).into()));
  return Ok(result);
}

pub fn migrate_record_v1_to_v2(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      let descriptor_version =
        json::get_integer_field(kvs, "version")?.ok_or("Descriptor 'version' field is not present.")?;
      if descriptor_version != 1 {
        return Err(format!("Descriptor version is {}, but 1 was expected.", descriptor_version).into());
      }
      let value_type =
        json::get_string_field(kvs, "valueType")?.ok_or("Descriptor 'valueType' field is not present.")?;
      if value_type != Item::value_type_identifier() {
        return Err(
          format!("Descriptor value_type is '{}', expecting '{}'.", &value_type, Item::value_type_identifier()).into(),
        );
      }
      let mut result = kvs.clone();
      result.insert(String::from("version"), Value::Number((2 as i64).into()));
      return Ok(result);
    }

    "entry" => {
      let mut result = kvs.clone();
      result.remove(&String::from("__version"));
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "table" {
        let existing = result.insert(
          String::from("tableColumns"),
          json::table_columns_to_array(&vec![TableColumn {
            name: String::from("Title"),
            width_gr: 8 * GRID_SIZE,
            align: None,
          }]),
        );
        if existing.is_some() {
          return Err("tableColumns field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      let mut result = kvs.clone();
      result.remove(&String::from("__version"));
      return Ok(result);
    }

    "delete" => {
      let mut result = kvs.clone();
      result.remove(&String::from("__version"));
      return Ok(result);
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

pub fn migrate_record_v2_to_v3(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 2);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "page" {
        let existing = result.insert(String::from("gridNumberOfColumns"), Value::Number((10 as i64).into()));
        if existing.is_some() {
          return Err("gridNumberOfColumns field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

pub fn migrate_record_v3_to_v4(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 3);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "page" || item_type == "table" {
        let existing = result.insert(String::from("orderChildrenBy"), Value::String(("").into()));
        if existing.is_some() {
          return Err("orderChildrenBy field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add linkToBaseUrl field to link items.
 */
pub fn migrate_record_v4_to_v5(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 4);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "link" {
        let existing = result.insert(String::from("linkToBaseUrl"), Value::String(("").into()));
        if existing.is_some() {
          return Err("linkToBaseUrl field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Rename linkToId -> linkTo.
 */
pub fn migrate_record_v5_to_v6(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 5);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "link" {
        let existing = result.remove("linkToId");
        match existing {
          None => return Err("linkToId missing".into()),
          Some(s) => {
            let existing_new = result.insert(String::from("linkTo"), s);
            if existing_new.is_some() {
              return Err("linkTo field already exists.".into());
            }
          }
        }
      }
      return Ok(result);
    }

    "update" => {
      let mut result = kvs.clone();
      let existing = result.remove("linkToId");
      match existing {
        None => {}
        Some(s) => {
          let existing_new = result.insert(String::from("linkTo"), s);
          if existing_new.is_some() {
            return Err("linkTo field already exists.".into());
          }
        }
      }
      return Ok(result);
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add showHeader field to table items.
 */
pub fn migrate_record_v6_to_v7(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 6);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "table" {
        let existing = result.insert(String::from("showHeader"), Value::Bool(false));
        if existing.is_some() {
          return Err("showHeader field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add 'flags' field to table and note item types and remove table showHeader field, converting it to be flag = 0x0001.
 */
pub fn migrate_record_v7_to_v8(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 7);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "table" {
        let existing = result.remove("showHeader");
        match existing {
          None => return Err("showHeader missing".into()),
          Some(s) => {
            let v = match s {
              Value::Bool(b) => b,
              _ => return Err("showHeader has unexpected type".into()),
            };
            let existing_new = result.insert(String::from("flags"), Value::Number((if v { 1 } else { 0 }).into()));
            if existing_new.is_some() {
              return Err("flags field already exists.".into());
            }
          }
        }
      } else if item_type == "note" {
        let existing_new = result.insert(String::from("flags"), Value::Number(0.into()));
        if existing_new.is_some() {
          return Err("flags field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      let mut result = kvs.clone();
      let existing = result.remove("showHeader");
      match existing {
        None => return Ok(result),
        Some(s) => {
          let v = match s {
            Value::Bool(b) => b,
            _ => return Err("showHeader has unexpected type".into()),
          };
          let existing_new = result.insert(String::from("flags"), Value::Number((if v { 1 } else { 0 }).into()));
          if existing_new.is_some() {
            return Err("flags field already exists.".into());
          }
        }
      }
      return Ok(result);
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add permissionFlags field to page items.
 */
pub fn migrate_record_v8_to_v9(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 8);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "page" {
        let existing = result.insert(String::from("permissionFlags"), Value::Number(0.into()));
        if existing.is_some() {
          return Err("permissionFlags field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add flags field to composite items.
 */
pub fn migrate_record_v9_to_v10(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 9);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "composite" {
        let existing = result.insert(String::from("flags"), Value::Number(0.into()));
        if existing.is_some() {
          return Err("flags field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add format field to note items.
 */
pub fn migrate_record_v10_to_v11(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 10);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "note" {
        let existing = result.insert(String::from("format"), Value::String(("").into()));
        if existing.is_some() {
          return Err("format field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add docWidthBl field to page items.
 */
pub fn migrate_record_v11_to_v12(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 11);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "page" {
        let existing = result.insert(String::from("docWidthBl"), Value::Number((36 as i64).into()));
        if existing.is_some() {
          return Err("docWidthBl field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add docWidthBl field to page items.
 */
pub fn migrate_record_v12_to_v13(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 12);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "page" {
        let existing = result.insert(
          String::from("justifiedRowAspect"),
          Value::Number(Number::from_f64(7.0 as f64).ok_or("invalid justifiedRowAspect")?),
        );
        if existing.is_some() {
          return Err("justifiedRowAspect field already exists.".into());
        }
      }
      if item_type == "page" {
        let existing = result.insert(
          String::from("gridCellAspect"),
          Value::Number(Number::from_f64(1.5 as f64).ok_or("invalid gridCellAspect")?),
        );
        if existing.is_some() {
          return Err("gridCellAspect field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add flags field to page items.
 */
pub fn migrate_record_v13_to_v14(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 13);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "page" {
        let existing = result.insert(String::from("flags"), Value::Number(0.into()));
        if existing.is_some() {
          return Err("flags field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Combine linkTo and linkToBaseUrl
 */
pub fn migrate_record_v14_to_v15(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 14);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "link" {
        let existing = result.remove("linkToBaseUrl");
        // if not specified, linkToBaseUrl is "".
        if existing.is_none() {
          return Err("link item entry does not have linkToBaseUrl field.".into());
        }
        let existing = existing.unwrap();
        let existing = existing.as_str().unwrap().to_owned();
        let existing = if !existing.ends_with("/") { format!("{}/", existing) } else { existing };
        let link_to = result.remove("linkTo");
        if link_to.is_none() {
          return Err("link item entry does not have linkTo field.".into());
        }
        let link_to = link_to.unwrap().as_str().unwrap().to_owned();
        let new_link_to = format!("{}{}", existing, link_to);
        result.insert("linkTo".to_owned(), Value::String(new_link_to).into());
      }
      return Ok(result);
    }

    "update" => {
      let mut result = kvs.clone();
      let existing = result.remove("linkToBaseUrl");
      if existing.is_some() {
        let link_to = result.remove("linkTo");
        if link_to.is_none() {
          warn!("link item update had linkToBaseUrl and no linkTo - throwing away linkToBaseUrl.");
        } else {
          let existing = existing.unwrap();
          let existing = existing.as_str().unwrap().to_owned();
          let existing = if !existing.ends_with("/") { format!("{}/", existing) } else { existing };
          let link_to = link_to.unwrap().as_str().unwrap().to_owned();
          let new_link_to = format!("{}{}", existing, link_to);
          result.insert("linkTo".to_owned(), Value::String(new_link_to).into());
        }
      }
      return Ok(result);
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add flags field to image items.
 */
pub fn migrate_record_v15_to_v16(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 15);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "image" {
        let existing = result.insert(String::from("flags"), Value::Number(0.into()));
        if existing.is_some() {
          return Err("flags field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add numberOfVisibleColumns field to table items.
 */
pub fn migrate_record_v16_to_v17(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 16);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "table" {
        let tc = kvs.get("tableColumns").ok_or("tableColumns field is not present")?;
        let tca = tc.as_array().ok_or("tableColumns field is not an array")?;
        // actual tca.len will always be one.
        let existing = result.insert(String::from("numberOfVisibleColumns"), Value::Number(tca.len().into()));
        if existing.is_some() {
          return Err("numberOfVisibleColumns field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      let mut result = kvs.clone();
      match kvs.get("tableColumns") {
        None => {}
        Some(tc) => {
          let tca = tc.as_array().ok_or("tableColumns field is not an array")?;
          let existing = result.insert(String::from("numberOfVisibleColumns"), Value::Number(tca.len().into()));
          if existing.is_some() {
            return Err("numberOfVisibleColumns field already exists.".into());
          }
        }
      }
      return Ok(result);
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add flags field to expression items.
 */
pub fn migrate_record_v17_to_v18(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 17);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "expression" {
        let existing = result.insert(String::from("flags"), Value::Number(0.into()));
        if existing.is_some() {
          return Err("flags field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add format field to expression items.
 */
pub fn migrate_record_v18_to_v19(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 18);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "expression" {
        let existing = result.insert(String::from("format"), Value::String(("").into()));
        if existing.is_some() {
          return Err("format field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add table related fields to page items.
 */
pub fn migrate_record_v19_to_v20(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 19);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "page" {
        let existing = result.insert(String::from("numberOfVisibleColumns"), Value::Number(1.into()));
        if existing.is_some() {
          return Err("numberOfVisibleColumns field already exists.".into());
        }
        let table_columns = vec![TableColumn { width_gr: 480, name: "Title".to_owned(), align: None }];
        let existing = result.insert(String::from("tableColumns"), json::table_columns_to_array(&table_columns));
        if existing.is_some() {
          return Err("tableColumns field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add scale field to flipcard items.
 */
pub fn migrate_record_v20_to_v21(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 20);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "flipcard" {
        let existing =
          result.insert(String::from("scale"), Value::Number(Number::from_f64(1.0 as f64).ok_or("invalid scale")?));
        if existing.is_some() {
          return Err("scale field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add datetime field to all items.
 */
pub fn migrate_record_v21_to_v22(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 21);
    }

    "entry" => {
      let mut result = kvs.clone();
      let creation_date = match json::get_integer_field(kvs, "creationDate")? {
        Some(date) => date,
        None => {
          warn!(
            "Entry record missing 'creationDate' field during v21 to v22 migration, using current time as fallback"
          );
          unix_now_secs_i64()?
        }
      };
      let existing = result.insert(String::from("dateTime"), Value::Number(creation_date.into()));
      if existing.is_some() {
        return Err("dateTime field already exists.".into());
      }

      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type != "placeholder" {
        let existing =
          result.insert(String::from("calendarPositionGr"), json::vector_to_object(&Vector { x: 0, y: 0 }));
        if existing.is_some() {
          return Err("calendarPositionGr field already exists.".into());
        }
      }

      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add calendarDayRowHeightBl field to page items with default value 1.0.
 */
pub fn migrate_record_v22_to_v23(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 22);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "page" {
        let existing = result.insert(
          String::from("calendarDayRowHeightBl"),
          Value::Number(Number::from_f64(1.0 as f64).ok_or("invalid calendarDayRowHeightBl")?),
        );
        if existing.is_some() {
          return Err("calendarDayRowHeightBl field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

pub fn migrate_record_v23_to_v24(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 23);
    }

    "entry" => {
      let mut result = kvs.clone();
      result.remove("calendarPositionGr");
      return Ok(result);
    }

    "update" => {
      let mut result = kvs.clone();
      result.remove("calendarPositionGr");
      return Ok(result);
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

/**
 * Add ratingType field to rating items, defaulting to "Star".
 */
pub fn migrate_record_v24_to_v25(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 24);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "rating" {
        let existing = result.insert(String::from("ratingType"), Value::String(("Star").into()));
        if existing.is_some() {
          return Err("ratingType field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      return Ok(kvs.clone());
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

pub fn migrate_record_v25_to_v26(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 25);
    }

    "entry" => {
      let mut result = kvs.clone();
      result.remove("popupAlignmentPoint");
      return Ok(result);
    }

    "update" => {
      let mut result = kvs.clone();
      result.remove("popupAlignmentPoint");
      return Ok(result);
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

pub fn migrate_record_v26_to_v27(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 26);
    }

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "page" {
        let pos = result.remove("popupPositionGr").ok_or("popupPositionGr field missing")?;
        let existing = result.insert(String::from("defaultPopupPositionGr"), pos);
        if existing.is_some() {
          return Err("defaultPopupPositionGr field already exists.".into());
        }

        let width = result.remove("popupWidthGr").ok_or("popupWidthGr field missing")?;
        let existing = result.insert(String::from("defaultPopupWidthGr"), width);
        if existing.is_some() {
          return Err("defaultPopupWidthGr field already exists.".into());
        }
      }
      return Ok(result);
    }

    "update" => {
      let mut result = kvs.clone();
      if let Some(pos) = result.remove("popupPositionGr") {
        result.insert(String::from("defaultPopupPositionGr"), pos);
      }
      if let Some(width) = result.remove("popupWidthGr") {
        result.insert(String::from("defaultPopupWidthGr"), width);
      }
      return Ok(result);
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

pub fn migrate_record_v27_to_v28(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => {
      return migrate_descriptor(kvs, 27);
    }

    "entry" => {
      let mut result = kvs.clone();
      migrate_mime_type_field(&mut result)?;
      return Ok(result);
    }

    "update" => {
      let mut result = kvs.clone();
      migrate_mime_type_field(&mut result)?;
      return Ok(result);
    }

    "delete" => {
      return Ok(kvs.clone());
    }

    unexpected_record_type => {
      return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
    }
  }
}

fn migrate_mime_type_field(kvs: &mut Map<String, Value>) -> InfuResult<()> {
  if let Some(mime_type) = json::get_string_field(kvs, "mimeType")? {
    kvs.insert(String::from("mimeType"), Value::String(normalized_mime_type(&mime_type)));
  }
  Ok(())
}

pub fn migrate_record_v28_to_v29(
  kvs: &Map<String, Value>,
  state_by_id: &mut HashMap<String, MimeTypeMigrationState>,
  stats: &mut MimeTypeMigrationStats,
) -> InfuResult<Map<String, Value>> {
  stats.scanned_records += 1;

  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 28),
    "entry" => {
      let mut result = kvs.clone();
      let item_id = json::get_string_field(&result, "id")?.ok_or("Entry record is missing id.")?;
      let item_type =
        json::get_string_field(&result, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      let is_data_item = item_type == "file" || item_type == "text" || item_type == "image";
      if is_data_item {
        maybe_fix_mime_type_from_title(&mut result, None, None, stats, "entry")?;
      }
      state_by_id.insert(item_id, mime_type_migration_state_from_entry(&result, is_data_item)?);
      Ok(result)
    }
    "update" => {
      let mut result = kvs.clone();
      let item_id = json::get_string_field(kvs, "id")?.ok_or("Update record does not have 'id' field.")?;
      let previous_state =
        state_by_id.get(&item_id).ok_or(format!("Update record has id '{}', but this is unknown.", item_id))?.clone();
      if previous_state.is_data_item {
        maybe_fix_mime_type_from_title(
          &mut result,
          previous_state.title.as_deref(),
          previous_state.mime_type.as_deref(),
          stats,
          "update",
        )?;
      }
      let updated_state = apply_mime_type_migration_update(&previous_state, &result)?;
      state_by_id.insert(item_id, updated_state);
      Ok(result)
    }
    "delete" => {
      let item_id = json::get_string_field(kvs, "id")?.ok_or("Delete record does not have 'id' field.")?;
      state_by_id.remove(&item_id);
      Ok(kvs.clone())
    }
    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

fn maybe_fix_mime_type_from_title(
  kvs: &mut Map<String, Value>,
  previous_title_maybe: Option<&str>,
  previous_mime_type_maybe: Option<&str>,
  stats: &mut MimeTypeMigrationStats,
  record_type: &str,
) -> InfuResult<()> {
  let item_id =
    json::get_string_field(kvs, "id")?.ok_or(format!("{} record does not have 'id' field.", record_type))?;
  let title_maybe = json::get_string_field(kvs, "title")?;
  let title = title_maybe.as_deref().or(previous_title_maybe);
  let derived_mime_type = match title.and_then(|title| mime_type_from_title_extension(title)) {
    Some(mime_type) => mime_type,
    None => return Ok(()),
  };
  let current_mime_type = json::get_string_field(kvs, "mimeType")?
    .or_else(|| previous_mime_type_maybe.map(|s| s.to_owned()))
    .map(|mime_type| normalized_mime_type(&mime_type));
  if let Some(current_mime_type) = current_mime_type.as_deref() {
    if current_mime_type.starts_with("image/") && derived_mime_type.starts_with("image/") {
      return Ok(());
    }
  }
  if current_mime_type.as_deref() != Some(derived_mime_type.as_str()) {
    kvs.insert("mimeType".to_owned(), Value::String(derived_mime_type.clone()));
    stats.record_change(&item_id, record_type, current_mime_type.as_deref(), &derived_mime_type);
  }
  Ok(())
}

fn mime_type_migration_state_from_entry(
  kvs: &Map<String, Value>,
  is_data_item: bool,
) -> InfuResult<MimeTypeMigrationState> {
  Ok(MimeTypeMigrationState {
    is_data_item,
    title: json::get_string_field(kvs, "title")?,
    mime_type: json::get_string_field(kvs, "mimeType")?.map(|mime_type| normalized_mime_type(&mime_type)),
  })
}

fn apply_mime_type_migration_update(
  previous_state: &MimeTypeMigrationState,
  kvs: &Map<String, Value>,
) -> InfuResult<MimeTypeMigrationState> {
  let mut next_state = previous_state.clone();
  if let Some(title) = json::get_string_field(kvs, "title")? {
    next_state.title = Some(title);
  }
  if let Some(mime_type) = json::get_string_field(kvs, "mimeType")? {
    next_state.mime_type = Some(normalized_mime_type(&mime_type));
  }
  Ok(next_state)
}

#[derive(Clone)]
struct ItemRemovalMigrationState {
  item_type: String,
  parent_id: Option<String>,
}

pub fn migrate_records_v29_to_v30(records: &[Map<String, Value>]) -> InfuResult<Vec<Map<String, Value>>> {
  let mut final_state_by_id = HashMap::<String, ItemRemovalMigrationState>::new();

  for kvs in records {
    match json::get_string_field(kvs, "__recordType")?
      .ok_or("'__recordType' field is missing from log record.")?
      .as_str()
    {
      "entry" => {
        let item_id = json::get_string_field(kvs, "id")?.ok_or("Entry record is missing id.")?;
        let item_type =
          json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
        let parent_id = json::get_string_field(kvs, "parentId")?;
        final_state_by_id.insert(item_id, ItemRemovalMigrationState { item_type, parent_id });
      }
      "update" => {
        let item_id = json::get_string_field(kvs, "id")?.ok_or("Update record does not have 'id' field.")?;
        let state = final_state_by_id
          .get_mut(&item_id)
          .ok_or(format!("Update record has id '{}', but this is unknown.", item_id))?;
        if kvs.contains_key("parentId") {
          state.parent_id = json::get_string_field(kvs, "parentId")?;
        }
      }
      "delete" => {
        let item_id = json::get_string_field(kvs, "id")?.ok_or("Delete record does not have 'id' field.")?;
        final_state_by_id.remove(&item_id);
      }
      unexpected_record_type => {
        return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
      }
    }
  }

  let mut removed_ids = HashSet::<String>::new();
  let mut changed = true;
  while changed {
    changed = false;
    for (item_id, state) in &final_state_by_id {
      let parent_removed = state.parent_id.as_ref().map(|parent_id| removed_ids.contains(parent_id)).unwrap_or(false);
      if (state.item_type == "flipcard" || parent_removed) && removed_ids.insert(item_id.clone()) {
        changed = true;
      }
    }
  }

  let mut migrated = Vec::with_capacity(records.len());
  for kvs in records {
    let item_id = json::get_string_field(kvs, "id")?;
    if item_id.as_ref().map(|item_id| removed_ids.contains(item_id)).unwrap_or(false) {
      continue;
    }
    migrated.push(kvs.clone());
  }

  Ok(migrated)
}

/**
 * Rewrite expression items to note items.
 */
pub fn migrate_record_v30_to_v31(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 30),

    "entry" => {
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type != "expression" {
        return Ok(kvs.clone());
      }

      let mut result = kvs.clone();
      result.insert(String::from("itemType"), Value::String(String::from("note")));
      result.entry(String::from("url")).or_insert_with(|| Value::String(String::new()));
      Ok(result)
    }

    "update" => Ok(kvs.clone()),

    "delete" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

pub fn migrate_records_v31_to_v32(
  updated_descriptor: &Map<String, Value>,
  records: &[Map<String, Value>],
) -> InfuResult<(Map<String, Value>, Vec<Map<String, Value>>)> {
  let mut epoch: u64 = 0;
  let mut saw_log_epoch = false;
  let mut migrated_records = Vec::with_capacity(records.len());

  for kvs in records {
    match json::get_string_field(kvs, "__recordType")?
      .ok_or("'__recordType' field is missing from log record.")?
      .as_str()
    {
      "entry" | "update" | "delete" | "containerVersion" => migrated_records.push(kvs.clone()),

      "logEpoch" => {
        let record_epoch = json::get_integer_field(kvs, "epoch")?.ok_or("Log epoch record missing 'epoch'.")?;
        if record_epoch < 0 {
          return Err(format!("Log epoch record had negative epoch {}.", record_epoch).into());
        }
        if saw_log_epoch {
          return Err("Version 31 item log had multiple logEpoch records.".into());
        }
        epoch = record_epoch as u64;
        saw_log_epoch = true;
      }

      unexpected_record_type => {
        return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
      }
    }
  }

  let mut migrated_descriptor = updated_descriptor.clone();
  migrated_descriptor.insert(String::from("epoch"), Value::Number(Number::from(epoch)));
  Ok((migrated_descriptor, migrated_records))
}

pub fn migrate_record_v32_to_v33(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 32),

    "entry" => {
      let mut result = kvs.clone();
      if is_legacy_text_file_entry(&result)? {
        result.insert(String::from("itemType"), Value::String(String::from("text")));
      }
      Ok(result)
    }

    "update" | "delete" | "containerVersion" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

pub fn migrate_record_v33_to_v34(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 33),

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "note" {
        let existing = result.insert(String::from("inlineMarks"), Value::Array(vec![]));
        if existing.is_some() {
          return Err("inlineMarks field already exists.".into());
        }
      }
      Ok(result)
    }

    "update" | "delete" | "containerVersion" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

pub fn migrate_record_v34_to_v35(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 34),

    "entry" | "update" => {
      let mut result = kvs.clone();
      result.remove("format");
      Ok(result)
    }

    "delete" | "containerVersion" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

#[derive(Clone, Default)]
struct NoteUrlsMigrationState {
  item_type: String,
  title: Option<String>,
  url: Option<String>,
}

fn note_urls_migration_value(title: Option<&str>, url: Option<&str>) -> Value {
  let title = title.unwrap_or("");
  let url = url.unwrap_or("");
  if title.is_empty() || url.trim().is_empty() {
    return Value::Array(vec![]);
  }

  let mut url_entry = Map::new();
  url_entry.insert(String::from("start"), Value::Number(0.into()));
  url_entry.insert(String::from("end"), Value::Number((title.encode_utf16().count() as i64).into()));
  url_entry.insert(String::from("url"), Value::String(url.to_owned()));
  Value::Array(vec![Value::Object(url_entry)])
}

pub fn migrate_records_v35_to_v36(
  updated_descriptor: &Map<String, Value>,
  records: &[Map<String, Value>],
) -> InfuResult<(Map<String, Value>, Vec<Map<String, Value>>)> {
  let mut state_by_id = HashMap::<String, NoteUrlsMigrationState>::new();
  let mut migrated_records = Vec::with_capacity(records.len());

  for kvs in records {
    match json::get_string_field(kvs, "__recordType")?
      .ok_or("'__recordType' field is missing from log record.")?
      .as_str()
    {
      "entry" => {
        let mut result = kvs.clone();
        let item_id = json::get_string_field(kvs, "id")?.ok_or("Entry record is missing id.")?;
        let item_type =
          json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
        let title = json::get_string_field(kvs, "title")?;
        let url = json::get_string_field(kvs, "url")?;
        if item_type == "note" {
          result.remove("url");
          result.insert(String::from("urls"), note_urls_migration_value(title.as_deref(), url.as_deref()));
        }
        state_by_id.insert(item_id, NoteUrlsMigrationState { item_type, title, url });
        migrated_records.push(result);
      }

      "update" => {
        let mut result = kvs.clone();
        let item_id = json::get_string_field(kvs, "id")?.ok_or("Update record does not have id.")?;
        let previous =
          state_by_id.get(&item_id).ok_or(format!("Update record has id '{}', but this is unknown.", item_id))?.clone();
        let mut next = previous.clone();
        if let Some(title) = json::get_string_field(kvs, "title")? {
          next.title = Some(title);
        }
        if kvs.contains_key("url") {
          next.url = json::get_string_field(kvs, "url")?;
        }
        if previous.item_type == "note" && (kvs.contains_key("title") || kvs.contains_key("url")) {
          result.remove("url");
          result.insert(String::from("urls"), note_urls_migration_value(next.title.as_deref(), next.url.as_deref()));
        }
        state_by_id.insert(item_id, next);
        migrated_records.push(result);
      }

      "delete" => {
        let item_id = json::get_string_field(kvs, "id")?.ok_or("Delete record does not have id.")?;
        state_by_id.remove(&item_id);
        migrated_records.push(kvs.clone());
      }

      "containerVersion" => migrated_records.push(kvs.clone()),

      unexpected_record_type => {
        return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
      }
    }
  }

  Ok((updated_descriptor.clone(), migrated_records))
}

fn remove_obsolete_query_fields(kvs: &mut Map<String, Value>) {
  kvs.remove("catalogPathOverride");
  kvs.remove("searchResultPathSnapshot");
  kvs.remove("catalogFragmentMatch");
}

pub fn migrate_record_v36_to_v37(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 36),

    "entry" => {
      let mut result = kvs.clone();
      let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
      if item_type == "search" {
        result.insert(String::from("itemType"), Value::String(String::from("query")));
      }
      remove_obsolete_query_fields(&mut result);
      Ok(result)
    }

    "update" => {
      let mut result = kvs.clone();
      remove_obsolete_query_fields(&mut result);
      Ok(result)
    }

    "delete" | "containerVersion" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

pub fn migrate_record_v37_to_v38(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 37),

    "entry" | "update" => {
      let mut result = kvs.clone();
      remove_obsolete_query_fields(&mut result);
      Ok(result)
    }

    "delete" | "containerVersion" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

pub fn migrate_record_v38_to_v39(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 38),

    "entry" | "update" => {
      let mut result = kvs.clone();
      remove_obsolete_query_fields(&mut result);
      Ok(result)
    }

    "delete" | "containerVersion" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

/// Flag bits that pinned a child to the top / bottom of a list page before version 40, when this moved to the
/// pinnedTo field. They meant the same for every flags item type, unlike the other bits.
const V39_LIST_PAGE_PIN_TOP_FLAG: i64 = 0x100000;
const V39_LIST_PAGE_PIN_BOTTOM_FLAG: i64 = 0x200000;

/// What migrate_record_v39_to_v40 needs to know about an item from its earlier records.
#[derive(Clone, Default)]
pub struct PinnedToMigrationState {
  is_child: bool,
  /// The pin the item's flag bits give it.
  flags_pin: Option<&'static str>,
  /// The pin the migrated records give it: flags_pin while it is a child.
  pinned_to: Option<&'static str>,
}

/// Takes the pin flag bits out of flags, into pinnedTo. An update record setting flags sets the item's pin, as the
/// bits did. pinnedTo is only valid for a child, where the bits were allowed on any item (and only meant something for
/// a child), so the item is unpinned while it is not a child, and pinned again by its bits if it becomes one again.
/// This needs each item's state from its earlier records.
pub fn migrate_record_v39_to_v40(
  kvs: &Map<String, Value>,
  state_by_id: &mut HashMap<String, PinnedToMigrationState>,
) -> InfuResult<Map<String, Value>> {
  fn take_pin_from_flags(result: &mut Map<String, Value>) -> InfuResult<Option<Option<&'static str>>> {
    let Some(flags) = json::get_integer_field(result, "flags")? else { return Ok(None) };
    let pinned_to = if flags & V39_LIST_PAGE_PIN_TOP_FLAG != 0 {
      Some("top")
    } else if flags & V39_LIST_PAGE_PIN_BOTTOM_FLAG != 0 {
      Some("bottom")
    } else {
      None
    };
    let flags = flags & !(V39_LIST_PAGE_PIN_TOP_FLAG | V39_LIST_PAGE_PIN_BOTTOM_FLAG);
    result.insert(String::from("flags"), Value::Number(flags.into()));
    Ok(Some(pinned_to))
  }

  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 39),

    // A replace record is a complete value, as an entry record is.
    "entry" | "replace" => {
      let mut result = kvs.clone();
      let item_id = json::get_string_field(kvs, "id")?.ok_or("Entry or replace record is missing id.")?;
      let is_child = json::get_string_field(kvs, "relationshipToParent")?.as_deref() == Some("child");
      let flags_pin = take_pin_from_flags(&mut result)?.flatten();
      let pinned_to = flags_pin.filter(|_| is_child);
      if let Some(pinned_to) = pinned_to {
        result.insert(String::from("pinnedTo"), Value::String(pinned_to.to_owned()));
      }
      state_by_id.insert(item_id, PinnedToMigrationState { is_child, flags_pin, pinned_to });
      Ok(result)
    }

    "update" => {
      let mut result = kvs.clone();
      let item_id = json::get_string_field(kvs, "id")?.ok_or("Update record is missing id.")?;
      let state =
        state_by_id.get_mut(&item_id).ok_or(format!("Update record has id '{}', but this is unknown.", item_id))?;
      if let Some(relationship_to_parent) = json::get_string_field(kvs, "relationshipToParent")? {
        state.is_child = relationship_to_parent == "child";
      }
      if let Some(flags_pin) = take_pin_from_flags(&mut result)? {
        state.flags_pin = flags_pin;
      }
      let pinned_to = state.flags_pin.filter(|_| state.is_child);
      if pinned_to != state.pinned_to {
        result.insert(String::from("pinnedTo"), pinned_to.map(|p| Value::String(p.to_owned())).unwrap_or(Value::Null));
        state.pinned_to = pinned_to;
      }
      Ok(result)
    }

    "delete" => {
      let item_id = json::get_string_field(kvs, "id")?.ok_or("Delete record is missing id.")?;
      state_by_id.remove(&item_id);
      Ok(kvs.clone())
    }

    "containerVersion" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

/// Renames the "title" sort key "value": it sorts by what an item shows, which for a rating is its number. The other
/// values orderChildrenBy had before version 41 are kept. Any it shouldn't have had meant manual order, so become "".
pub fn migrate_record_v40_to_v41(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 40),

    "entry" | "replace" | "update" => {
      let mut result = kvs.clone();
      if let Some(order_children_by) = json::get_string_field(kvs, "orderChildrenBy")? {
        let migrated = match order_children_by.as_str() {
          "title[ASC]" => "value[ASC]",
          "title[DESC]" => "value[DESC]",
          "type[ASC]" => "type[ASC]",
          _ => "",
        };
        result.insert(String::from("orderChildrenBy"), Value::String(migrated.to_owned()));
      }
      Ok(result)
    }

    "delete" | "containerVersion" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

/// Page colour index before version 42 -> after. Indices 0 (the default) and 1 were both the same blue, so the picker
/// showed it twice. They are merged, and the freed slot goes to a new teal at 5, between green and purple, so purple (6)
/// and gray (7) keep their indices. Indices outside the old range are left alone.
fn page_color_index_v41_to_v42(index: i64) -> i64 {
  match index {
    1 => 0,
    2..=5 => index - 1,
    _ => index,
  }
}

/// Remaps page colour indices for the teal page colour. A page carries one in backgroundColorIndex, and a table that was
/// a page carries one in its savedPageSettings.
pub fn migrate_record_v41_to_v42(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 41),

    "entry" | "replace" | "update" => {
      let mut result = kvs.clone();
      if let Some(index) = json::get_integer_field(kvs, "backgroundColorIndex")? {
        result.insert(String::from("backgroundColorIndex"), Value::from(page_color_index_v41_to_v42(index)));
      }
      if let Some(Value::Object(settings)) = result.get_mut("savedPageSettings") {
        if let Some(index) = json::get_integer_field(settings, "backgroundColorIndex")? {
          settings.insert(String::from("backgroundColorIndex"), Value::from(page_color_index_v41_to_v42(index)));
        }
      }
      Ok(result)
    }

    "delete" | "containerVersion" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

/// Work items' answers became items of their own: `workShape` ("text" or "list") became `workAnswer`, an item type
/// ("note" or "composite"), and `workRun` lost its `result`. A run kept without its answer would claim one that isn't
/// there, so runs are dropped, and work items show as never run until they run again.
pub fn migrate_record_v42_to_v43(kvs: &Map<String, Value>) -> InfuResult<Map<String, Value>> {
  match json::get_string_field(kvs, "__recordType")?.ok_or("'__recordType' field is missing from log record.")?.as_str()
  {
    "descriptor" => migrate_descriptor(kvs, 42),

    "entry" | "replace" | "update" => {
      let mut result = kvs.clone();
      result.remove("workRun");
      if let Some(shape) = result.remove("workShape") {
        let answer = match shape {
          Value::Null => Value::Null,
          Value::Object(shape) => {
            let answer_type = match shape.get("kind").and_then(Value::as_str) {
              Some("text") => "note",
              Some("list") => "composite",
              other => return Err(format!("Unexpected work shape kind {:?}.", other).into()),
            };
            let allow_irrelevant = shape.get("allowIrrelevant").and_then(Value::as_bool).unwrap_or(false);
            serde_json::json!({ "type": answer_type, "allowIrrelevant": allow_irrelevant })
          }
          other => return Err(format!("Unexpected work shape {}.", other).into()),
        };
        result.insert(String::from("workAnswer"), answer);
      }
      Ok(result)
    }

    "delete" | "containerVersion" => Ok(kvs.clone()),

    unexpected_record_type => Err(format!("Unknown log record type '{}'.", unexpected_record_type).into()),
  }
}

/// v43 -> v44: only a recipe (`workRecipe`) may be an archetype now, and a recipe never runs. Every work item used as
/// an archetype is split in two: a new recipe with its recipe fields and title, attached to the table or page it is
/// in (where recipes go by convention), and the work item itself, now an instance of that recipe that keeps its run
/// and its answer. Its inheritors point at the recipe. Their effective recipes, and so their staleness, are unchanged.
///
/// The records are replayed as items to find archetypes and where they are, and the changes appended: an entry for
/// each recipe, then an update for each archetype and inheritor.
pub fn migrate_records_v43_to_v44(
  updated_descriptor: &Map<String, Value>,
  records: &[Map<String, Value>],
) -> InfuResult<(Map<String, Value>, Vec<Map<String, Value>>)> {
  use infusdk::db::kv_store::JsonLogSerializable;
  use infusdk::item::ArrangeAlgorithm;
  use infusdk::item::work::WorkFields;

  // The recipe migration uses the final relationships, and copies the original
  // records verbatim so the next migration can still reconstruct every column.
  let mut log = legacy_tables::LegacyLog::new();
  for record in records {
    log.apply(record)?;
  }
  let items = log.items;

  let archetype_of = |item: &Item| item.work.as_ref().and_then(|work| work.archetype_id.clone());
  let mut inheritors_by_archetype = BTreeMap::<String, Vec<String>>::new();
  for item in items.values() {
    if let Some(archetype_id) = archetype_of(item).filter(|id| items.get(id).is_some_and(|a| a.work.is_some())) {
      inheritors_by_archetype.entry(archetype_id).or_default().push(item.id.clone());
    }
  }
  if inheritors_by_archetype.is_empty() {
    return Ok((updated_descriptor.clone(), records.to_vec()));
  }

  // A row of a table, or of a page with the table layout: its attachments are that table's cells, not its own.
  let is_row = |item: &Item| {
    item.relationship_to_parent == RelationshipToParent::Child
      && item.parent_id.as_ref().and_then(|id| items.get(id)).is_some_and(|parent| {
        parent.item_type == ItemType::Table
          || (parent.item_type == ItemType::Page && parent.arrange_algorithm == Some(ArrangeAlgorithm::Table))
      })
  };
  // Where a recipe goes: the table or page the archetype's place is in. An archetype attached to an item is about that
  // item, so the search starts from the container the item is in, not the item; composites are passed through.
  let holder = |archetype: &Item| -> Option<String> {
    let mut current = items.get(archetype.parent_id.as_ref()?)?;
    if archetype.relationship_to_parent == RelationshipToParent::Attachment {
      current = items.get(current.parent_id.as_ref()?)?;
    }
    for _ in 0..1000 {
      if matches!(current.item_type, ItemType::Page | ItemType::Table) && !is_row(current) {
        return Some(current.id.clone());
      }
      current = items.get(current.parent_id.as_ref()?)?;
    }
    None
  };
  let root_page = items
    .values()
    .filter(|item| item.parent_id.is_none() && item.item_type == ItemType::Page)
    .map(|item| item.id.clone())
    .min();

  let mut attachment_orderings = HashMap::<String, Vec<Vec<u8>>>::new();
  for item in items.values().filter(|item| item.relationship_to_parent == RelationshipToParent::Attachment) {
    if let Some(parent_id) = &item.parent_id {
      attachment_orderings.entry(parent_id.clone()).or_default().push(item.ordering.clone());
    }
  }

  let mut recipe_ids = HashMap::<String, String>::new();
  let mut recipes = Vec::new();
  for archetype_id in inheritors_by_archetype.keys() {
    let archetype = &items[archetype_id];
    let Some(holder_id) = holder(archetype).or_else(|| root_page.clone()) else {
      return Err(format!("Archetype '{}' has nowhere for its recipe to go.", archetype_id).into());
    };
    let orderings = attachment_orderings.entry(holder_id.clone()).or_default();
    let ordering = crate::util::ordering::new_ordering_at_end(orderings.clone());
    orderings.push(ordering.clone());
    let work = archetype.work.as_ref().unwrap();
    let mut recipe = Item::new_work(
      &holder_id,
      ordering,
      Vector { x: 0, y: 0 },
      archetype.spatial_width_gr.unwrap_or(8 * GRID_SIZE),
      RelationshipToParent::Attachment,
      WorkFields { run: None, recipe: true, ..work.clone() },
    );
    recipe.owner_id = archetype.owner_id.clone();
    // An archetype's title names the recipe, which is what's picked as an archetype now.
    recipe.title = archetype.title.clone();
    recipe_ids.insert(archetype_id.clone(), recipe.id.clone());
    recipes.push(recipe);
  }
  // A recipe takes its archetype's archetype as its own, which is a recipe now too.
  for recipe in &mut recipes {
    let work = recipe.work.as_mut().unwrap();
    if let Some(mapped) = work.archetype_id.as_ref().and_then(|id| recipe_ids.get(id)) {
      work.archetype_id = Some(mapped.clone());
    }
  }

  let mut migrated = records.to_vec();
  for recipe in &recipes {
    migrated.push(recipe.to_json()?);
  }
  let mut ids = inheritors_by_archetype.keys().cloned().collect::<BTreeSet<_>>();
  ids.extend(inheritors_by_archetype.values().flatten().cloned());
  for id in ids {
    let old = &items[&id];
    let mut new = old.clone();
    let work = new.work.as_mut().unwrap();
    if let Some(recipe_id) = recipe_ids.get(&id) {
      // The archetype: its recipe moved to the new recipe, which it now uses. What it inherited from comes with it.
      *work = WorkFields { archetype_id: Some(recipe_id.clone()), run: work.run.clone(), ..WorkFields::default() };
      new.title = Some(String::new());
    } else if let Some(recipe_id) = archetype_of(old).and_then(|archetype_id| recipe_ids.get(&archetype_id)) {
      work.archetype_id = Some(recipe_id.clone());
    }
    let update = Item::create_json_update(old, &new)?;
    if update.keys().any(|key| key != "__recordType" && key != "id") {
      migrated.push(update);
    }
  }
  Ok((updated_descriptor.clone(), migrated))
}

fn is_legacy_text_file_entry(kvs: &Map<String, Value>) -> InfuResult<bool> {
  let item_type = json::get_string_field(kvs, "itemType")?.ok_or("Entry record does not have 'itemType' field.")?;
  if item_type != "file" {
    return Ok(false);
  }

  let mime_type_matches = json::get_string_field(kvs, "mimeType")?
    .map(|mime_type| is_text_item_mime_type(&normalized_mime_type(&mime_type)))
    .unwrap_or(false);
  if mime_type_matches {
    return Ok(true);
  }

  Ok(
    json::get_string_field(kvs, "title")?
      .as_deref()
      .and_then(mime_type_from_title_extension)
      .map(|mime_type| is_text_item_mime_type(&mime_type))
      .unwrap_or(false),
  )
}

fn is_text_item_mime_type(mime_type: &str) -> bool {
  matches!(mime_type, "text/plain" | "text/markdown")
}

/// The local items the item refers to: a link's target, or the targets of a note's infumap:// urls.
/// Remote link targets are urls, not uids, and are not included. Sorted, without duplicates or the
/// item itself.
fn referenced_item_ids(item: &Item) -> Vec<Uid> {
  let mut ids: Vec<Uid> = match item.item_type {
    ItemType::Link => {
      item.link_to.iter().filter(|link_to| is_uid(link_to) && !is_empty_uid(link_to)).cloned().collect()
    }
    ItemType::Note => item.urls.iter().flatten().filter_map(|url| item_id_from_infumap_url(&url.url)).collect(),
    _ => vec![],
  };
  ids.retain(|id| *id != item.id);
  ids.sort();
  ids.dedup();
  ids
}

/// The item id in an "infumap://<item_id>" url, read the same way as the client's itemIdFromInfumapUrl.
pub(crate) fn item_id_from_infumap_url(url: &str) -> Option<Uid> {
  const SCHEME: &str = "infumap://";
  let url = url.trim();
  if !url.get(..SCHEME.len())?.eq_ignore_ascii_case(SCHEME) {
    return None;
  }
  let rest = &url[SCHEME.len()..];
  let id = rest.strip_suffix('/').unwrap_or(rest).to_ascii_lowercase();
  (is_uid(&id) && !is_empty_uid(&id)).then_some(id)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn v35_to_v36_converts_note_urls_before_replay() {
    let mut note = Item::new_note(
      &new_uid(),
      vec![128],
      Vector { x: 0, y: 0 },
      GRID_SIZE,
      RelationshipToParent::Child,
      "Page",
      NoteFlags::None,
    );
    note.owner_id = new_uid();
    let mut entry = note.to_json().unwrap();
    entry.remove("urls");
    entry.insert("url".into(), "https://example.org/".into());
    let rename = serde_json::json!({"__recordType": "update", "id": note.id, "title": "Page 🌎"});
    let clear = serde_json::json!({"__recordType": "update", "id": note.id, "url": ""});
    let records = [entry, rename.as_object().unwrap().clone(), clear.as_object().unwrap().clone()];
    let (_, migrated) = migrate_records_v35_to_v36(&Map::new(), &records).unwrap();
    assert!(migrated.iter().all(|record| !record.contains_key("url")));
    let mut replay = Item::from_json(&migrated[0]).unwrap();
    assert_eq!(replay.urls.as_ref().unwrap()[0].end, 4);
    replay.apply_json_update(&migrated[1]).unwrap();
    assert_eq!(replay.urls, Some(vec![NoteUrl { start: 0, end: 7, url: "https://example.org/".into() }]));
    replay.apply_json_update(&migrated[2]).unwrap();
    assert_eq!(replay.urls, Some(vec![]));
  }

  #[test]
  fn v40_to_v41_renames_title_sort_key() {
    let migrated = |record_type: &str, order: &str| {
      let mut record = Map::new();
      record.insert(String::from("__recordType"), Value::String(record_type.to_owned()));
      record.insert(String::from("orderChildrenBy"), Value::String(order.to_owned()));
      migrate_record_v40_to_v41(&record).unwrap().get("orderChildrenBy").unwrap().as_str().unwrap().to_owned()
    };
    assert_eq!(migrated("entry", "title[ASC]"), "value[ASC]");
    assert_eq!(migrated("replace", "title[DESC]"), "value[DESC]");
    assert_eq!(migrated("update", "type[ASC]"), "type[ASC]");
    assert_eq!(migrated("update", ""), "");
    assert_eq!(migrated("entry", "title[DESC],creation date[ASC]"), "");

    let mut retitled = Map::new();
    retitled.insert(String::from("__recordType"), Value::String(String::from("update")));
    retitled.insert(String::from("title"), Value::String(String::from("x")));
    assert!(!migrate_record_v40_to_v41(&retitled).unwrap().contains_key("orderChildrenBy"));
  }

  #[test]
  fn v42_to_v43_turns_work_shapes_into_answer_types_and_drops_runs() {
    let migrated = |record: Value| migrate_record_v42_to_v43(record.as_object().unwrap()).unwrap();
    let entry = migrated(serde_json::json!({
      "__recordType": "entry", "itemType": "work", "instruction": "List them.",
      "workShape": { "kind": "list", "allowIrrelevant": true },
      "workRun": { "status": "done", "result": ["a"], "ranAt": 5 }
    }));
    assert_eq!(entry["workAnswer"], serde_json::json!({ "type": "composite", "allowIrrelevant": true }));
    assert!(!entry.contains_key("workShape") && !entry.contains_key("workRun"));
    assert_eq!(entry["instruction"], serde_json::json!("List them."));

    let update = migrated(serde_json::json!({ "__recordType": "update", "workShape": { "kind": "text" } }));
    assert_eq!(update["workAnswer"], serde_json::json!({ "type": "note", "allowIrrelevant": false }));
    let cleared = migrated(serde_json::json!({ "__recordType": "update", "workShape": null, "workRun": null }));
    assert_eq!(cleared["workAnswer"], Value::Null);
    assert!(!cleared.contains_key("workRun"));

    let retitled = serde_json::json!({ "__recordType": "update", "title": "x" });
    assert_eq!(migrate_record_v42_to_v43(retitled.as_object().unwrap()).unwrap(), *retitled.as_object().unwrap());
    let odd = serde_json::json!({ "__recordType": "update", "workShape": { "kind": "table" } });
    assert!(migrate_record_v42_to_v43(odd.as_object().unwrap()).is_err());
  }

  #[test]
  fn v41_to_v42_remaps_page_color_indices() {
    let migrated = |record_type: &str, index: i64| {
      let mut record = Map::new();
      record.insert(String::from("__recordType"), Value::String(record_type.to_owned()));
      record.insert(String::from("backgroundColorIndex"), Value::from(index));
      migrate_record_v41_to_v42(&record).unwrap().get("backgroundColorIndex").unwrap().as_i64().unwrap()
    };
    let expected = [(0, 0), (1, 0), (2, 1), (3, 2), (4, 3), (5, 4), (6, 6), (7, 7), (8, 8)];
    for (before, after) in expected {
      assert_eq!(migrated("entry", before), after, "entry {}", before);
      assert_eq!(migrated("update", before), after, "update {}", before);
      assert_eq!(migrated("replace", before), after, "replace {}", before);
    }

    let table = serde_json::json!({
      "__recordType": "entry", "itemType": "table",
      "savedPageSettings": { "backgroundColorIndex": 3, "flags": 0 }
    });
    let migrated_table = migrate_record_v41_to_v42(table.as_object().unwrap()).unwrap();
    assert_eq!(migrated_table["savedPageSettings"]["backgroundColorIndex"], serde_json::json!(2));
    assert_eq!(migrated_table["savedPageSettings"]["flags"], serde_json::json!(0));
    assert!(!migrated_table.contains_key("backgroundColorIndex"));

    let retitled = serde_json::json!({ "__recordType": "update", "title": "x" });
    assert_eq!(migrate_record_v41_to_v42(retitled.as_object().unwrap()).unwrap(), *retitled.as_object().unwrap());
  }
  use crate::web::routes::default_home_page;
  use infusdk::item::{NoteFlags, NoteUrl};
  use infusdk::util::uid::{EMPTY_UID, new_uid};

  #[test]
  fn v43_to_v44_puts_each_archetype_s_recipe_on_its_table_or_page() {
    use infusdk::db::kv_store::JsonLogSerializable;
    use infusdk::item::TableFlags;
    use infusdk::item::work::{WorkFields, WorkInput, WorkRun, WorkStatus};
    let owner = new_uid();
    let owned = |mut item: Item| {
      item.owner_id = owner.clone();
      item
    };
    let at = Vector { x: 0, y: 0 };
    let home = default_home_page(&owner, "Home", new_uid(), 60, 2.0);
    let table = owned(Item::new_table(
      &home.id,
      vec![128],
      at.clone(),
      600,
      300,
      RelationshipToParent::Child,
      "Releases",
      TableFlags::None,
      vec![TableColumn { width_gr: 480, name: "Title".to_owned(), align: None }],
      2,
      "",
    ));
    let row = |ordering: u8| {
      owned(Item::new_note(
        &table.id,
        vec![ordering],
        at.clone(),
        240,
        RelationshipToParent::Child,
        "r",
        NoteFlags::None,
      ))
    };
    let (row1, row2, row3) = (row(128), row(129), row(130));
    let cell = |row: &Item, work: WorkFields| {
      owned(Item::new_work(&row.id, vec![128], at.clone(), 240, RelationshipToParent::Attachment, work))
    };
    let ran = WorkRun {
      status: WorkStatus::Done,
      error: None,
      ran_at: Some(5),
      ran_with: None,
      recipe: Some("x".into()),
      model: None,
    };
    let mut archetype = cell(
      &row1,
      WorkFields {
        instruction: Some("Summarize.".into()),
        inputs: Some(vec![WorkInput::Attached]),
        run: Some(ran.clone()),
        ..WorkFields::default()
      },
    );
    archetype.title = Some("Summary".into());
    let inherits = |id: &Uid| WorkFields { archetype_id: Some(id.clone()), ..WorkFields::default() };
    let plain = cell(&row2, inherits(&archetype.id));
    let overriding = cell(&row3, WorkFields { instruction: Some("Own.".into()), ..inherits(&archetype.id) });
    // Attached to a note on a page, its recipe goes on the page, not the note.
    let note =
      owned(Item::new_note(&home.id, vec![129], at.clone(), 240, RelationshipToParent::Child, "n", NoteFlags::None));
    let on_page = cell(&note, WorkFields { instruction: Some("Tag.".into()), ..WorkFields::default() });
    let other_note =
      owned(Item::new_note(&home.id, vec![130], at.clone(), 240, RelationshipToParent::Child, "m", NoteFlags::None));
    let page_inheritor = cell(&other_note, inherits(&on_page.id));
    // A standalone work item no one inherits from is left as it is.
    let standalone = owned(Item::new_work(
      &home.id,
      vec![131],
      at.clone(),
      240,
      RelationshipToParent::Child,
      WorkFields { instruction: Some("Alone.".into()), ..WorkFields::default() },
    ));

    let items = [
      &home,
      &table,
      &row1,
      &row2,
      &row3,
      &archetype,
      &plain,
      &overriding,
      &note,
      &on_page,
      &other_note,
      &page_inheritor,
      &standalone,
    ];
    let mut records = items.iter().map(|item| item.to_json().unwrap()).collect::<Vec<_>>();
    // Replayed, not read from the entries: the instruction set by an update is the one the recipe takes.
    let mut edited = archetype.clone();
    edited.work.as_mut().unwrap().instruction = Some("Summarize briefly.".into());
    records.push(Item::create_json_update(&archetype, &edited).unwrap());

    let descriptor = serde_json::json!({ "__recordType": "descriptor", "version": 44, "valueType": "item" });
    let (_, migrated) = migrate_records_v43_to_v44(descriptor.as_object().unwrap(), &records).unwrap();
    assert_eq!(migrated[..records.len()], records[..], "the existing records are kept as they are");

    let mut state = HashMap::<String, Item>::new();
    for record in &migrated {
      match record["__recordType"].as_str().unwrap() {
        "entry" => {
          let item = Item::from_json(record).unwrap();
          state.insert(item.id.clone(), item);
        }
        "update" => state.get_mut(record["id"].as_str().unwrap()).unwrap().apply_json_update(record).unwrap(),
        other => panic!("unexpected {other}"),
      }
    }
    let work = |id: &Uid| state[id].work.clone().unwrap();
    let recipe_of = |id: &Uid| work(id).archetype_id.unwrap();

    let recipe = &state[&recipe_of(&archetype.id)];
    assert_eq!(recipe.parent_id.as_ref(), Some(&table.id));
    assert_eq!(recipe.relationship_to_parent, RelationshipToParent::Attachment);
    assert_eq!(recipe.title.as_deref(), Some("Summary"));
    assert_eq!(recipe.owner_id, owner);
    let recipe_work = recipe.work.clone().unwrap();
    assert!(recipe_work.recipe && recipe_work.run.is_none());
    assert_eq!(recipe_work.instruction.as_deref(), Some("Summarize briefly."));
    assert_eq!(recipe_work.inputs, Some(vec![WorkInput::Attached]));

    // The archetype is an instance now: nothing of its own, its run kept, its title gone to the recipe.
    assert_eq!(
      work(&archetype.id),
      WorkFields { archetype_id: Some(recipe.id.clone()), run: Some(ran), ..WorkFields::default() }
    );
    assert_eq!(state[&archetype.id].title.as_deref(), Some(""));
    assert_eq!(recipe_of(&plain.id), recipe.id);
    assert_eq!(work(&overriding.id).instruction.as_deref(), Some("Own."));
    assert_eq!(recipe_of(&overriding.id), recipe.id);

    let page_recipe = &state[&recipe_of(&on_page.id)];
    assert_eq!(page_recipe.parent_id.as_ref(), Some(&home.id));
    assert_eq!(recipe_of(&page_inheritor.id), page_recipe.id);
    assert_eq!(work(&standalone.id), standalone.work.clone().unwrap());
    assert_eq!(migrated.len(), records.len() + 2 + 5, "two recipes, then five work items changed");

    // A log without archetypes is left alone.
    let (_, untouched) = migrate_records_v43_to_v44(descriptor.as_object().unwrap(), &records[..1]).unwrap();
    assert_eq!(untouched, records[..1]);
  }

  fn v39_record(record: Value) -> Map<String, Value> {
    record.as_object().unwrap().clone()
  }

  #[test]
  fn v39_to_v40_moves_pin_flag_bits_into_pinned_to() {
    let mut state = HashMap::new();
    let pinned_entry = v39_record(serde_json::json!({
      "__recordType": "entry", "id": "a", "relationshipToParent": "child", "flags": 0x100000 | 0x2
    }));
    let migrated = migrate_record_v39_to_v40(&pinned_entry, &mut state).unwrap();
    assert_eq!(migrated.get("flags"), Some(&Value::from(0x2)));
    assert_eq!(migrated.get("pinnedTo"), Some(&Value::from("top")));

    let unpinned_entry = v39_record(serde_json::json!({
      "__recordType": "entry", "id": "b", "relationshipToParent": "child", "flags": 0
    }));
    assert!(!migrate_record_v39_to_v40(&unpinned_entry, &mut state).unwrap().contains_key("pinnedTo"));

    // Setting flags sets the pin, as the bits did.
    let repin = v39_record(serde_json::json!({ "__recordType": "update", "id": "a", "flags": 0x200000 }));
    let migrated = migrate_record_v39_to_v40(&repin, &mut state).unwrap();
    assert_eq!(migrated.get("flags"), Some(&Value::from(0)));
    assert_eq!(migrated.get("pinnedTo"), Some(&Value::from("bottom")));

    let unpin = v39_record(serde_json::json!({ "__recordType": "update", "id": "a", "flags": 0 }));
    assert_eq!(migrate_record_v39_to_v40(&unpin, &mut state).unwrap().get("pinnedTo"), Some(&Value::Null));

    // An update leaving the pin as it was does not mention it.
    let restyle = v39_record(serde_json::json!({ "__recordType": "update", "id": "b", "flags": 0x4 }));
    assert!(!migrate_record_v39_to_v40(&restyle, &mut state).unwrap().contains_key("pinnedTo"));
  }

  #[test]
  fn v39_to_v40_migrates_replace_records_as_complete_values() {
    let mut state = HashMap::new();
    let entry = v39_record(serde_json::json!({
      "__recordType": "entry", "id": "a", "relationshipToParent": "child", "flags": 0x200000
    }));
    migrate_record_v39_to_v40(&entry, &mut state).unwrap();
    let pinned = v39_record(serde_json::json!({
      "__recordType": "replace", "id": "a", "relationshipToParent": "child", "flags": 0x100000 | 0x4
    }));
    let migrated = migrate_record_v39_to_v40(&pinned, &mut state).unwrap();
    assert_eq!(migrated.get("__recordType"), Some(&Value::from("replace")));
    assert_eq!(migrated.get("flags"), Some(&Value::from(0x4)));
    assert_eq!(migrated.get("pinnedTo"), Some(&Value::from("top")));

    // Unpinned by a replace record without the bits, so a later update leaving flags alone leaves it unpinned.
    let unpinned = v39_record(serde_json::json!({
      "__recordType": "replace", "id": "a", "relationshipToParent": "child", "flags": 0
    }));
    assert!(!migrate_record_v39_to_v40(&unpinned, &mut state).unwrap().contains_key("pinnedTo"));
    let retitled = v39_record(serde_json::json!({ "__recordType": "update", "id": "a", "title": "x" }));
    assert!(!migrate_record_v39_to_v40(&retitled, &mut state).unwrap().contains_key("pinnedTo"));
  }

  #[test]
  fn v39_to_v40_drops_pins_of_items_that_are_not_children() {
    let mut state = HashMap::new();
    let attachment = v39_record(serde_json::json!({
      "__recordType": "entry", "id": "a", "relationshipToParent": "attachment", "flags": 0x100000
    }));
    let migrated = migrate_record_v39_to_v40(&attachment, &mut state).unwrap();
    assert_eq!(migrated.get("flags"), Some(&Value::from(0)));
    assert!(!migrated.contains_key("pinnedTo"));

    let child = v39_record(serde_json::json!({
      "__recordType": "entry", "id": "b", "relationshipToParent": "child", "flags": 0x200000
    }));
    migrate_record_v39_to_v40(&child, &mut state).unwrap();
    let attached = v39_record(serde_json::json!({
      "__recordType": "update", "id": "b", "relationshipToParent": "attachment"
    }));
    assert_eq!(migrate_record_v39_to_v40(&attached, &mut state).unwrap().get("pinnedTo"), Some(&Value::Null));
    let child_again = v39_record(serde_json::json!({
      "__recordType": "update", "id": "b", "relationshipToParent": "child"
    }));
    let migrated = migrate_record_v39_to_v40(&child_again, &mut state).unwrap();
    assert_eq!(migrated.get("pinnedTo"), Some(&Value::from("bottom")));
  }

  /// Removes the data directory when dropped.
  struct TempDir(PathBuf);

  impl Drop for TempDir {
    fn drop(&mut self) {
      let _ = std::fs::remove_dir_all(&self.0);
    }
  }

  async fn load(dir: &TempDir, user_id: &Uid, creating: bool) -> ItemDb {
    let mut db = ItemDb::init(dir.0.to_str().unwrap());
    db.load_user_items(user_id, creating).await.unwrap();
    db
  }

  async fn add_link(db: &mut ItemDb, user_id: &Uid, parent_id: &Uid, link_to: &str) -> Uid {
    let mut item = Item::new_link(
      parent_id,
      vec![128],
      Vector { x: 0, y: 0 },
      GRID_SIZE,
      GRID_SIZE,
      RelationshipToParent::Child,
      &link_to.to_owned(),
    );
    item.owner_id = user_id.clone();
    let id = item.id.clone();
    db.add(item).await.unwrap();
    id
  }

  async fn add_page(db: &mut ItemDb, user_id: &Uid, parent_id: &Uid, relationship: RelationshipToParent) -> Uid {
    let mut item = default_home_page(user_id, "page", new_uid(), 60, 2.0);
    item.parent_id = Some(parent_id.clone());
    item.relationship_to_parent = relationship;
    let id = item.id.clone();
    db.add(item).await.unwrap();
    id
  }

  async fn moved(db: &mut ItemDb, id: &Uid, parent_id: &Uid, relationship: RelationshipToParent) -> InfuResult<()> {
    let mut item = db.get(id).unwrap().clone();
    item.parent_id = Some(parent_id.clone());
    item.relationship_to_parent = relationship;
    db.update(&item).await
  }

  fn sorted(mut ids: Vec<Uid>) -> Vec<Uid> {
    ids.sort();
    ids
  }

  #[tokio::test]
  async fn query_publication_checks_the_previous_version_and_never_recreates_an_item() {
    let (mut db, owner, file, _dir) = crate::web::routes::command::test_pdf_db().await;
    let queries = &db.user.get(&owner).unwrap().queries_page_id;
    let mut query = Item::new_query(queries, vec![128], Vector { x: 0, y: 0 }, GRID_SIZE, RelationshipToParent::Child);
    query.owner_id = owner.clone();
    let id = query.id.clone();
    let items = &mut db.item;
    items.add(query.clone()).await.unwrap();
    items.all_dirty_user_ids();
    assert!(items.advance_query_object_version(&owner, &file, None, 1).await.is_err());
    assert!(items.advance_query_object_version(&new_uid(), &id, None, 1).await.is_err());
    assert!(items.advance_query_object_version(&owner, &id, None, 0).await.is_err());
    assert!(items.all_dirty_user_ids().is_empty());
    assert!(items.advance_query_object_version(&owner, &id, None, 1).await.unwrap());
    assert_eq!(items.all_dirty_user_ids(), [owner.clone()]);
    let path = items.log_path(&owner).unwrap();
    let published = std::fs::read(&path).unwrap();
    assert!(!items.advance_query_object_version(&owner, &id, None, 1).await.unwrap());
    assert!(!items.advance_query_object_version(&owner, &id, None, 2).await.unwrap());
    assert!(items.advance_query_object_version(&owner, &id, Some(1), 1).await.is_err());
    assert!(items.update(&query).await.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), published);
    assert!(items.all_dirty_user_ids().is_empty());

    // Both uploads started with version 1. Only the first completion may change the reference.
    assert!(items.advance_query_object_version(&owner, &id, Some(1), 3).await.unwrap());
    assert!(!items.advance_query_object_version(&owner, &id, Some(1), 4).await.unwrap());
    assert!(items.advance_query_object_version(&owner, &id, Some(3), u32::MAX).await.unwrap());
    assert!(items.advance_query_object_version(&owner, &id, Some(u32::MAX), 1).await.is_err());
    assert_eq!(items.get(&id).unwrap().object_version_id, Some(u32::MAX));
    items.remove(&id).await.unwrap();
    assert!(!items.advance_query_object_version(&owner, &id, Some(3), 5).await.unwrap());
    assert!(items.get(&id).is_err());
  }

  #[tokio::test]
  async fn published_query_survives_replay_and_compaction_without_changing_client_versions() {
    use crate::storage::object::object_refs;
    let (mut db, owner, _, _dir) = crate::web::routes::command::test_pdf_db().await;
    let user = db.user.get(&owner).unwrap();
    let mut query =
      Item::new_query(&user.queries_page_id, vec![128], Vector { x: 0, y: 0 }, GRID_SIZE, RelationshipToParent::Child);
    query.owner_id = owner.clone();
    let id = query.id.clone();
    db.item.add(query.clone()).await.unwrap();
    assert!(db.item.advance_query_object_version(&owner, &id, None, 1).await.unwrap());
    let mut renamed = db.item.get(&id).unwrap().clone();
    renamed.title = Some("Renamed during upload".into());
    db.item.update(&renamed).await.unwrap();
    let versions = db.item.loaded_container_versions_for_user(&owner);
    assert!(db.item.advance_query_object_version(&owner, &id, Some(1), 2).await.unwrap());
    assert_eq!(db.item.loaded_container_versions_for_user(&owner), versions);
    let expected = format!("{owner}_{id}_2");
    let check = |item: &Item| {
      assert_eq!(item.title, renamed.title);
      assert_eq!(item.last_modified_date, renamed.last_modified_date);
      assert_eq!(item.object_version_id, Some(2));
      assert_eq!(object_refs(item).map(|key| key.to_string()).collect::<Vec<_>>(), [expected.clone()]);
    };
    check(db.item.get(&id).unwrap());
    let mut replay = ItemDb::init(db.item.data_dir());
    replay.load_user_items(&owner, false).await.unwrap();
    check(replay.get(&id).unwrap());
    assert_eq!(replay.loaded_container_versions_for_user(&owner), versions);
    replay.compact(user).await.unwrap();
    let path = replay.log_path(&owner).unwrap().with_file_name("items.json.compacted");
    let mut observer = ContainerVersionReplayState::new();
    let compacted =
      KVStore::<Item>::init_with_observer(path.to_str().unwrap(), CURRENT_ITEM_LOG_VERSION, &mut observer)
        .await
        .unwrap();
    check(compacted.get(&id).unwrap());
    assert_eq!(observer.version_by_container[&user.queries_page_id], versions[&user.queries_page_id]);
  }

  #[tokio::test]
  async fn linked_from_index_follows_link_changes() {
    let dir = TempDir(std::env::temp_dir().join(format!("infumap-item-db-test-{}", new_uid())));
    let user_id = new_uid();
    std::fs::create_dir_all(dir.0.join(format!("user_{}", user_id))).unwrap();
    let home_id = new_uid();
    let mut db = load(&dir, &user_id, true).await;
    db.add(default_home_page(&user_id, "test", home_id.clone(), 60, 2.0)).await.unwrap();
    let mut note = Item::new_note(
      &home_id,
      vec![128],
      Vector { x: 0, y: 0 },
      GRID_SIZE,
      RelationshipToParent::Child,
      "note",
      NoteFlags::None,
    );
    note.owner_id = user_id.clone();
    let note_id = note.id.clone();
    db.add(note).await.unwrap();

    let link_a = add_link(&mut db, &user_id, &home_id, &home_id).await;
    let link_b = add_link(&mut db, &user_id, &home_id, &home_id).await;
    add_link(&mut db, &user_id, &home_id, &format!("https://example.com/{}", new_uid())).await;
    add_link(&mut db, &user_id, &home_id, "").await;
    assert_eq!(sorted(db.get_linked_from_ids(&home_id)), sorted(vec![link_a.clone(), link_b.clone()]));
    assert_eq!(db.linked_from.len(), 1, "remote and empty targets are not indexed");

    let mut retargeted = db.get(&link_b).unwrap().clone();
    retargeted.link_to = Some(note_id.clone());
    db.update(&retargeted).await.unwrap();
    assert_eq!(db.get_linked_from_ids(&home_id), vec![link_a.clone()]);
    assert_eq!(db.get_linked_from_ids(&note_id), vec![link_b.clone()]);

    db.remove(&link_a).await.unwrap();
    assert!(db.get_linked_from_ids(&home_id).is_empty());
    assert!(!db.linked_from.contains_key(&home_id), "empty entries are removed");

    db.remove(&note_id).await.unwrap();
    assert_eq!(db.get_linked_from_ids(&note_id), vec![link_b.clone()], "a link to a removed item stays indexed");

    let reloaded = load(&dir, &user_id, false).await;
    assert_eq!(reloaded.linked_from, db.linked_from);
  }

  #[tokio::test]
  async fn update_rejects_moves_into_descendants() {
    let dir = TempDir(std::env::temp_dir().join(format!("infumap-item-db-test-{}", new_uid())));
    let user_id = new_uid();
    std::fs::create_dir_all(dir.0.join(format!("user_{}", user_id))).unwrap();
    let home_id = new_uid();
    let mut db = load(&dir, &user_id, true).await;
    db.add(default_home_page(&user_id, "test", home_id.clone(), 60, 2.0)).await.unwrap();
    let a = add_page(&mut db, &user_id, &home_id, RelationshipToParent::Child).await;
    let b = add_page(&mut db, &user_id, &a, RelationshipToParent::Child).await;
    let c = add_page(&mut db, &user_id, &b, RelationshipToParent::Attachment).await;

    // Descendants reached through child and attachment relationships are both rejected, in either role.
    assert!(moved(&mut db, &a, &b, RelationshipToParent::Child).await.is_err());
    assert!(moved(&mut db, &a, &c, RelationshipToParent::Child).await.is_err());
    assert!(moved(&mut db, &a, &c, RelationshipToParent::Attachment).await.is_err());
    assert!(moved(&mut db, &b, &c, RelationshipToParent::Attachment).await.is_err());
    assert!(moved(&mut db, &a, &a, RelationshipToParent::Child).await.is_err());
    assert_eq!(db.get(&a).unwrap().parent_id, Some(home_id.clone()));
    assert_eq!(db.get_children(&home_id).unwrap().iter().map(|i| i.id.clone()).collect::<Vec<_>>(), vec![a.clone()]);

    // Once c is out of b's subtree, the same move is fine.
    moved(&mut db, &c, &home_id, RelationshipToParent::Child).await.unwrap();
    moved(&mut db, &b, &c, RelationshipToParent::Attachment).await.unwrap();
    assert_eq!(db.get(&b).unwrap().parent_id, Some(c.clone()));
  }

  #[tokio::test]
  async fn update_validates_relationship_changes_without_a_parent_change() {
    let dir = TempDir(std::env::temp_dir().join(format!("infumap-item-db-test-{}", new_uid())));
    let user_id = new_uid();
    std::fs::create_dir_all(dir.0.join(format!("user_{}", user_id))).unwrap();
    let home_id = new_uid();
    let mut db = load(&dir, &user_id, true).await;
    db.add(default_home_page(&user_id, "test", home_id.clone(), 60, 2.0)).await.unwrap();
    let mut note = Item::new_note(
      &home_id,
      vec![128],
      Vector { x: 0, y: 0 },
      GRID_SIZE,
      RelationshipToParent::Child,
      "note",
      NoteFlags::None,
    );
    note.owner_id = user_id.clone();
    let note_id = note.id.clone();
    db.add(note).await.unwrap();
    let attached = add_page(&mut db, &user_id, &note_id, RelationshipToParent::Attachment).await;

    // A note holds attachments but is not a container.
    assert!(moved(&mut db, &attached, &note_id, RelationshipToParent::Child).await.is_err());
    assert!(moved(&mut db, &attached, &note_id, RelationshipToParent::NoParent).await.is_err());
    assert_eq!(db.get(&attached).unwrap().relationship_to_parent, RelationshipToParent::Attachment);
    assert_eq!(db.get_attachments(&note_id).unwrap().len(), 1, "a rejected update leaves the indexes alone");

    let mut parentless = db.get(&attached).unwrap().clone();
    parentless.parent_id = None;
    parentless.relationship_to_parent = RelationshipToParent::NoParent;
    assert!(db.update(&parentless).await.is_err());
  }

  #[tokio::test]
  async fn group_index_finds_the_container_of_two_or_more_members() {
    let dir = TempDir(std::env::temp_dir().join(format!("infumap-item-db-test-{}", new_uid())));
    let user_id = new_uid();
    std::fs::create_dir_all(dir.0.join(format!("user_{}", user_id))).unwrap();
    let home_id = new_uid();
    let mut db = load(&dir, &user_id, true).await;
    db.add(default_home_page(&user_id, "test", home_id.clone(), 60, 2.0)).await.unwrap();
    let group_id = new_uid();
    let mut members = Vec::new();
    for title in ["a", "b"] {
      let mut note = Item::new_note(
        &home_id,
        vec![128],
        Vector { x: 0, y: 0 },
        GRID_SIZE,
        RelationshipToParent::Child,
        title,
        NoteFlags::None,
      );
      note.owner_id = user_id.clone();
      note.group_id = Some(group_id.clone());
      members.push(note.id.clone());
      db.add(note).await.unwrap();
    }
    assert_eq!(db.group_container_id(&group_id), Some(home_id.clone()));
    assert_eq!(db.group_container_id(&new_uid()), None);

    let mut ungrouped = db.get(&members[0]).unwrap().clone();
    ungrouped.group_id = None;
    db.update(&ungrouped).await.unwrap();
    assert_eq!(db.group_container_id(&group_id), None, "one member left is not a group");

    let reloaded = load(&dir, &user_id, false).await;
    assert_eq!(reloaded.group_members, db.group_members);
    db.remove(&members[1]).await.unwrap();
    assert!(db.group_members.is_empty(), "empty entries are removed");
  }

  #[tokio::test]
  async fn linked_from_index_includes_note_infumap_urls() {
    let dir = TempDir(std::env::temp_dir().join(format!("infumap-item-db-test-{}", new_uid())));
    let user_id = new_uid();
    std::fs::create_dir_all(dir.0.join(format!("user_{}", user_id))).unwrap();
    let home_id = new_uid();
    let other_id = new_uid();
    let mut db = load(&dir, &user_id, true).await;
    db.add(default_home_page(&user_id, "test", home_id.clone(), 60, 2.0)).await.unwrap();

    let mut note = Item::new_note(
      &home_id,
      vec![128],
      Vector { x: 0, y: 0 },
      GRID_SIZE,
      RelationshipToParent::Child,
      "abcde",
      NoteFlags::None,
    );
    note.owner_id = user_id.clone();
    let note_id = note.id.clone();
    let url = |start: i64, url: String| NoteUrl { start, end: start + 1, url };
    note.urls = Some(vec![
      url(0, format!("infumap://{}", home_id)),
      url(1, format!(" INFUMAP://{}/ ", home_id.to_uppercase())),
      url(2, format!("infumap://{}", other_id)),
      url(3, format!("https://example.com/{}", home_id)),
      url(4, format!("infumap://{}", note_id)),
    ]);
    db.add(note).await.unwrap();
    assert_eq!(db.get_linked_from_ids(&home_id), vec![note_id.clone()], "once, however many urls refer to it");
    assert_eq!(db.get_linked_from_ids(&other_id), vec![note_id.clone()]);
    assert!(db.get_linked_from_ids(&note_id).is_empty(), "a note's url to itself is not indexed");
    assert_eq!(db.linked_from.len(), 2);

    let mut edited = db.get(&note_id).unwrap().clone();
    edited.urls = Some(vec![url(0, format!("infumap://{}", other_id))]);
    db.update(&edited).await.unwrap();
    assert!(db.get_linked_from_ids(&home_id).is_empty());
    assert_eq!(db.get_linked_from_ids(&other_id), vec![note_id.clone()]);

    let reloaded = load(&dir, &user_id, false).await;
    assert_eq!(reloaded.linked_from, db.linked_from);
  }

  #[test]
  fn infumap_url_parsing() {
    let id = new_uid();
    assert_eq!(item_id_from_infumap_url(&format!("infumap://{}", id)), Some(id.clone()));
    assert_eq!(item_id_from_infumap_url(&format!("Infumap://{}/", id.to_uppercase())), Some(id.clone()));
    assert_eq!(item_id_from_infumap_url(&format!("infumap:{}", id)), None);
    assert_eq!(item_id_from_infumap_url(&format!("infumap://{}/x", id)), None);
    assert_eq!(item_id_from_infumap_url(&format!("infumap://{}?a=b", id)), None);
    assert_eq!(item_id_from_infumap_url(&format!("infumap://{}", EMPTY_UID)), None);
    assert_eq!(item_id_from_infumap_url("infumap://"), None);
    assert_eq!(item_id_from_infumap_url("ü"), None);
  }
}

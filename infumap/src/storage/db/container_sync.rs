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

use infusdk::util::time::unix_now_secs_u64;
use infusdk::util::uid::{Uid, new_uid};
use log::warn;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};

const RECENT_DELTA_LIMIT_PER_CONTAINER: usize = 64;
const DELTA_TTL_SECS: u64 = 24 * 60 * 60;
const DELTA_GC_INTERVAL_SECS: u64 = 15 * 60;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContainerSyncVersion {
  pub id: Uid,
  pub epoch: u64,
  pub version: u64,
}

#[derive(Clone, Default)]
pub struct ContainerSyncDelta {
  child_upserts: HashMap<Uid, Map<String, Value>>,
  child_deletes: HashSet<Uid>,
  attachment_snapshots: HashMap<Uid, Vec<Map<String, Value>>>,
}

impl ContainerSyncDelta {
  pub fn is_empty(&self) -> bool {
    self.child_upserts.is_empty() && self.child_deletes.is_empty() && self.attachment_snapshots.is_empty()
  }

  pub fn add_child_upsert(&mut self, item_json: Map<String, Value>) {
    if let Some(id) = json_item_id(&item_json) {
      self.child_deletes.remove(&id);
      self.child_upserts.insert(id, item_json);
    }
  }

  pub fn add_child_delete(&mut self, child_id: &Uid) {
    self.child_upserts.remove(child_id);
    self.child_deletes.insert(child_id.clone());
    self.attachment_snapshots.remove(child_id);
  }

  pub fn set_attachment_snapshot(&mut self, parent_id: &Uid, attachment_json: Vec<Map<String, Value>>) {
    self.attachment_snapshots.insert(parent_id.clone(), attachment_json);
  }

  pub fn merge(&mut self, other: &ContainerSyncDelta) {
    for (child_id, item_json) in &other.child_upserts {
      self.child_deletes.remove(child_id);
      self.child_upserts.insert(child_id.clone(), item_json.clone());
    }

    for child_id in &other.child_deletes {
      self.child_upserts.remove(child_id);
      self.child_deletes.insert(child_id.clone());
      self.attachment_snapshots.remove(child_id);
    }

    for (parent_id, attachment_json) in &other.attachment_snapshots {
      self.attachment_snapshots.insert(parent_id.clone(), attachment_json.clone());
    }
  }

  pub fn child_upserts(&self) -> Vec<Map<String, Value>> {
    let mut child_ids = self.child_upserts.keys().cloned().collect::<Vec<_>>();
    child_ids.sort();
    child_ids.into_iter().filter_map(|child_id| self.child_upserts.get(&child_id).cloned()).collect::<Vec<_>>()
  }

  pub fn child_deletes(&self) -> Vec<Uid> {
    let mut child_ids = self.child_deletes.iter().cloned().collect::<Vec<_>>();
    child_ids.sort();
    child_ids
  }

  pub fn attachment_snapshots_json(&self) -> Map<String, Value> {
    let mut parent_ids = self.attachment_snapshots.keys().cloned().collect::<Vec<_>>();
    parent_ids.sort();

    let mut result = Map::new();
    for parent_id in parent_ids {
      let attachment_json = self
        .attachment_snapshots
        .get(&parent_id)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(Value::from)
        .collect::<Vec<_>>();
      result.insert(parent_id, Value::Array(attachment_json));
    }
    result
  }
}

pub enum ContainerSyncLookup {
  UpToDate,
  Delta { version: u64, delta: ContainerSyncDelta },
  Snapshot { version: u64 },
}

#[derive(Default)]
struct UserContainerSyncState {
  log_epoch: u64,
  trash_revision: Uid,
  version_by_container: HashMap<Uid, u64>,
  recent_entries_by_container: HashMap<Uid, VecDeque<ContainerSyncLogEntry>>,
  last_client_hit_by_container: HashMap<Uid, u64>,
}

struct ContainerSyncLogEntry {
  version: u64,
  kind: ContainerSyncLogEntryKind,
}

enum ContainerSyncLogEntryKind {
  Delta(ContainerSyncDelta),
  SnapshotRequired,
}

pub struct ContainerSyncState {
  by_user_id: HashMap<Uid, UserContainerSyncState>,
  last_gc_unix_secs: u64,
}

impl ContainerSyncState {
  pub fn new() -> Self {
    Self { by_user_id: HashMap::new(), last_gc_unix_secs: 0 }
  }

  pub fn version_for_container(&self, user_id: &Uid, container_id: &Uid) -> u64 {
    self
      .by_user_id
      .get(user_id)
      .and_then(|user_state| user_state.version_by_container.get(container_id))
      .copied()
      .unwrap_or(0)
  }

  pub fn epoch_for_user(&self, user_id: &Uid) -> u64 {
    self.by_user_id.get(user_id).map(|user_state| user_state.log_epoch).unwrap_or(0)
  }

  // The trash page's own version misses restores from inside a trashed container. A fresh token on
  // load also invalidates clients that were open across a server restart without persisting a counter.
  pub fn trash_revision(&self, user_id: &Uid) -> Uid {
    self.by_user_id.get(user_id).map(|state| state.trash_revision.clone()).unwrap_or_default()
  }

  pub fn record_trash_change(&mut self, user_id: &Uid) {
    self.by_user_id.entry(user_id.clone()).or_default().trash_revision = new_uid();
  }

  pub fn initialize_user_versions(&mut self, user_id: &Uid, epoch: u64, versions: HashMap<Uid, u64>) {
    let user_state = self.by_user_id.entry(user_id.clone()).or_default();
    user_state.log_epoch = epoch;
    user_state.trash_revision = new_uid();
    user_state.version_by_container = versions;
    user_state.recent_entries_by_container.clear();
    user_state.last_client_hit_by_container.clear();
  }

  pub fn versions_for_containers<I>(&self, user_id: &Uid, container_ids: I) -> Vec<ContainerSyncVersion>
  where
    I: IntoIterator<Item = Uid>,
  {
    let mut versions = container_ids
      .into_iter()
      .map(|container_id| ContainerSyncVersion {
        epoch: self.epoch_for_user(user_id),
        version: self.version_for_container(user_id, &container_id),
        id: container_id,
      })
      .collect::<Vec<_>>();
    versions.sort_by(|a, b| a.id.cmp(&b.id));
    versions
  }

  pub fn record_delta(&mut self, user_id: &Uid, container_id: &Uid, delta: ContainerSyncDelta) -> u64 {
    self.record_delta_at(user_id, container_id, delta, unix_now_secs())
  }

  pub fn record_snapshot_required(&mut self, user_id: &Uid, container_id: &Uid) -> u64 {
    self.record_snapshot_required_at(user_id, container_id, unix_now_secs())
  }

  pub fn mark_client_access(&mut self, user_id: &Uid, container_id: &Uid) {
    self.mark_client_access_at(user_id, container_id, unix_now_secs());
  }

  pub fn sync_lookup(
    &mut self,
    user_id: &Uid,
    container_id: &Uid,
    known_epoch: Option<u64>,
    known_version: Option<u64>,
  ) -> ContainerSyncLookup {
    self.sync_lookup_at(user_id, container_id, known_epoch, known_version, unix_now_secs())
  }

  fn record_delta_at(
    &mut self,
    user_id: &Uid,
    container_id: &Uid,
    delta: ContainerSyncDelta,
    now_unix_secs: u64,
  ) -> u64 {
    if delta.is_empty() {
      return self.version_for_container(user_id, container_id);
    }

    self.maybe_gc(now_unix_secs);
    let version = self.next_version(user_id, container_id);
    if self.should_retain_recent_entries(user_id, container_id, now_unix_secs) {
      self.append_entry(
        user_id,
        container_id,
        ContainerSyncLogEntry { version, kind: ContainerSyncLogEntryKind::Delta(delta) },
      );
    } else {
      self.clear_recent_entries(user_id, container_id);
    }
    version
  }

  fn record_snapshot_required_at(&mut self, user_id: &Uid, container_id: &Uid, now_unix_secs: u64) -> u64 {
    self.maybe_gc(now_unix_secs);
    let version = self.next_version(user_id, container_id);
    if self.should_retain_recent_entries(user_id, container_id, now_unix_secs) {
      self.append_entry(
        user_id,
        container_id,
        ContainerSyncLogEntry { version, kind: ContainerSyncLogEntryKind::SnapshotRequired },
      );
    } else {
      self.clear_recent_entries(user_id, container_id);
    }
    version
  }

  fn mark_client_access_at(&mut self, user_id: &Uid, container_id: &Uid, now_unix_secs: u64) {
    self.maybe_gc(now_unix_secs);
    if self.container_hit_has_expired(user_id, container_id, now_unix_secs) {
      self.clear_recent_entries(user_id, container_id);
    }
    let user_state = self.by_user_id.entry(user_id.clone()).or_default();
    user_state.last_client_hit_by_container.insert(container_id.clone(), now_unix_secs);
  }

  fn sync_lookup_at(
    &mut self,
    user_id: &Uid,
    container_id: &Uid,
    known_epoch: Option<u64>,
    known_version: Option<u64>,
    now_unix_secs: u64,
  ) -> ContainerSyncLookup {
    self.mark_client_access_at(user_id, container_id, now_unix_secs);
    self.sync_lookup_after_access(user_id, container_id, known_epoch, known_version)
  }

  fn sync_lookup_after_access(
    &self,
    user_id: &Uid,
    container_id: &Uid,
    known_epoch: Option<u64>,
    known_version: Option<u64>,
  ) -> ContainerSyncLookup {
    let current_epoch = self.epoch_for_user(user_id);
    let current_version = self.version_for_container(user_id, container_id);

    if known_epoch == Some(current_epoch) && known_version == Some(current_version) {
      return ContainerSyncLookup::UpToDate;
    }

    if known_epoch != Some(current_epoch) {
      return ContainerSyncLookup::Snapshot { version: current_version };
    }

    let Some(known_version) = known_version else {
      return ContainerSyncLookup::Snapshot { version: current_version };
    };

    if known_version > current_version {
      warn!(
        "Container sync client version ahead of server version for user '{}' container '{}': client epoch/version {}/{} server epoch/version {}/{}; forcing snapshot.",
        user_id, container_id, current_epoch, known_version, current_epoch, current_version,
      );
      return ContainerSyncLookup::Snapshot { version: current_version };
    }

    let Some(user_state) = self.by_user_id.get(user_id) else {
      return ContainerSyncLookup::Snapshot { version: current_version };
    };
    let Some(entries) = user_state.recent_entries_by_container.get(container_id) else {
      return ContainerSyncLookup::Snapshot { version: current_version };
    };

    let mut merged_delta = ContainerSyncDelta::default();
    let mut expected_version = known_version + 1;

    for entry in entries {
      if entry.version < expected_version {
        continue;
      }

      if entry.version != expected_version {
        return ContainerSyncLookup::Snapshot { version: current_version };
      }

      match &entry.kind {
        ContainerSyncLogEntryKind::Delta(delta) => merged_delta.merge(delta),
        ContainerSyncLogEntryKind::SnapshotRequired => {
          return ContainerSyncLookup::Snapshot { version: current_version };
        }
      }

      expected_version += 1;
    }

    if expected_version != current_version + 1 || merged_delta.is_empty() {
      return ContainerSyncLookup::Snapshot { version: current_version };
    }

    ContainerSyncLookup::Delta { version: current_version, delta: merged_delta }
  }

  fn next_version(&mut self, user_id: &Uid, container_id: &Uid) -> u64 {
    let user_state = self.by_user_id.entry(user_id.clone()).or_default();
    let version = user_state.version_by_container.entry(container_id.clone()).or_insert(0);
    *version += 1;
    *version
  }

  fn append_entry(&mut self, user_id: &Uid, container_id: &Uid, entry: ContainerSyncLogEntry) {
    let user_state = self.by_user_id.entry(user_id.clone()).or_default();
    let entries = user_state.recent_entries_by_container.entry(container_id.clone()).or_default();
    entries.push_back(entry);
    while entries.len() > RECENT_DELTA_LIMIT_PER_CONTAINER {
      entries.pop_front();
    }
  }

  fn clear_recent_entries(&mut self, user_id: &Uid, container_id: &Uid) {
    if let Some(user_state) = self.by_user_id.get_mut(user_id) {
      user_state.recent_entries_by_container.remove(container_id);
    }
  }

  fn should_retain_recent_entries(&self, user_id: &Uid, container_id: &Uid, now_unix_secs: u64) -> bool {
    self
      .by_user_id
      .get(user_id)
      .and_then(|user_state| user_state.last_client_hit_by_container.get(container_id))
      .map(|last_hit| now_unix_secs.saturating_sub(*last_hit) <= DELTA_TTL_SECS)
      .unwrap_or(false)
  }

  fn container_hit_has_expired(&self, user_id: &Uid, container_id: &Uid, now_unix_secs: u64) -> bool {
    self
      .by_user_id
      .get(user_id)
      .and_then(|user_state| user_state.last_client_hit_by_container.get(container_id))
      .map(|last_hit| now_unix_secs.saturating_sub(*last_hit) > DELTA_TTL_SECS)
      .unwrap_or(false)
  }

  fn maybe_gc(&mut self, now_unix_secs: u64) {
    if self.last_gc_unix_secs != 0 && now_unix_secs.saturating_sub(self.last_gc_unix_secs) < DELTA_GC_INTERVAL_SECS {
      return;
    }

    for user_state in self.by_user_id.values_mut() {
      let stale_container_ids = user_state
        .last_client_hit_by_container
        .iter()
        .filter(|(_, last_hit)| now_unix_secs.saturating_sub(**last_hit) > DELTA_TTL_SECS)
        .map(|(container_id, _)| container_id.clone())
        .collect::<Vec<_>>();

      for container_id in stale_container_ids {
        user_state.last_client_hit_by_container.remove(&container_id);
        user_state.recent_entries_by_container.remove(&container_id);
      }
    }

    self.last_gc_unix_secs = now_unix_secs;
  }
}

fn json_item_id(item_json: &Map<String, Value>) -> Option<Uid> {
  item_json.get("id").and_then(|value| value.as_str()).map(|value| value.to_owned())
}

fn unix_now_secs() -> u64 {
  unix_now_secs_u64().unwrap_or(0)
}

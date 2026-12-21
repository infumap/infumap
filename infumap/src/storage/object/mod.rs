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

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use async_trait::async_trait;
use futures_util::future::join_all;
use infusdk::item::{Item, ItemType};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use log::{info, warn};

use crate::storage::file as storage_file;
use crate::storage::s3 as storage_s3;
use crate::util::crypto::{decrypt_file_data, encrypt_file_data};

mod key;
#[cfg(test)]
mod version_tests;
pub use key::{ObjectKey, object_refs};
#[cfg(test)]
pub(crate) use version_tests::Bucket as TestBucket;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ObjectStoreName {
  S3_1,
  S3_2,
  Local,
}

impl ObjectStoreName {
  pub fn as_str(&self) -> &'static str {
    match self {
      ObjectStoreName::S3_1 => "s3_1",
      ObjectStoreName::S3_2 => "s3_2",
      ObjectStoreName::Local => "local",
    }
  }

  pub fn from_str(s: &str) -> InfuResult<ObjectStoreName> {
    match s {
      "s3_1" => Ok(ObjectStoreName::S3_1),
      "s3_2" => Ok(ObjectStoreName::S3_2),
      "local" => Ok(ObjectStoreName::Local),
      other => Err(format!("Unknown object store '{}', expected one of: local, s3_1, s3_2.", other).into()),
    }
  }
}

pub struct ObjectStore {
  file_store: Option<Arc<Mutex<storage_file::FileStore>>>,
  s3_1_data_store: Option<Arc<storage_s3::S3Store>>,
  s3_2_data_store: Option<Arc<storage_s3::S3Store>>,
  read_from: Vec<ObjectStoreName>,
  next_read: AtomicUsize,
}

impl ObjectStore {
  fn new(
    data_dir: &str,
    enable_local_object_storage: bool,
    enable_s3_1_object_storage: bool,
    s3_1_region: Option<String>,
    s3_1_endpoint: Option<String>,
    s3_1_bucket: Option<String>,
    s3_1_key: Option<String>,
    s3_1_secret: Option<String>,
    enable_s3_2_object_storage: bool,
    s3_2_region: Option<String>,
    s3_2_endpoint: Option<String>,
    s3_2_bucket: Option<String>,
    s3_2_key: Option<String>,
    s3_2_secret: Option<String>,
    read_from: Option<String>,
  ) -> InfuResult<ObjectStore> {
    let file_store = if enable_local_object_storage {
      Some(match storage_file::new(&data_dir) {
        Ok(file_store) => file_store,
        Err(e) => {
          return Err(e);
        }
      })
    } else {
      None
    };

    let s3_1_data_store = if enable_s3_1_object_storage {
      let s3_1_key = s3_1_key.as_ref().ok_or("s3_1_key field is required when primary s3 store is enabled.")?.clone();
      let s3_1_secret =
        s3_1_secret.as_ref().ok_or("s3_1_secret field is required when primary s3 store is enabled.")?.clone();
      let s3_1_bucket = s3_1_bucket.ok_or("s3_1_bucket field is required when primary s3 store is enabled.")?;
      Some(
        match storage_s3::new(
          "s3_1",
          s3_1_region.as_ref(),
          s3_1_endpoint.as_ref(),
          &s3_1_bucket,
          &s3_1_key,
          &s3_1_secret,
        ) {
          Ok(s3_store) => s3_store,
          Err(e) => {
            return Err(e);
          }
        },
      )
    } else {
      None
    };

    let s3_2_data_store = if enable_s3_2_object_storage {
      let s3_2_key = s3_2_key.as_ref().ok_or("s3_2_key field is required when secondary s3 store is enabled.")?.clone();
      let s3_2_secret =
        s3_2_secret.as_ref().ok_or("s3_2_secret field is required when secondary s3 store is enabled.")?.clone();
      let s3_2_bucket = s3_2_bucket.ok_or("s3_2_bucket field is required when secondary s3 store is enabled.")?;
      Some(
        match storage_s3::new(
          "s3_2",
          s3_2_region.as_ref(),
          s3_2_endpoint.as_ref(),
          &s3_2_bucket,
          &s3_2_key,
          &s3_2_secret,
        ) {
          Ok(s3_store) => s3_store,
          Err(e) => {
            return Err(e);
          }
        },
      )
    } else {
      None
    };

    let mut object_store =
      ObjectStore { file_store, s3_1_data_store, s3_2_data_store, read_from: vec![], next_read: AtomicUsize::new(0) };
    object_store.read_from = object_store.parse_read_from(read_from.as_deref())?;
    Ok(object_store)
  }

  fn store(&self, name: ObjectStoreName) -> Option<&dyn IndividualObjectStore> {
    match name {
      ObjectStoreName::Local => self.file_store.as_ref().map(|s| s as &dyn IndividualObjectStore),
      ObjectStoreName::S3_1 => self.s3_1_data_store.as_ref().map(|s| s as &dyn IndividualObjectStore),
      ObjectStoreName::S3_2 => self.s3_2_data_store.as_ref().map(|s| s as &dyn IndividualObjectStore),
    }
  }

  fn stores(&self) -> impl Iterator<Item = (ObjectStoreName, &dyn IndividualObjectStore)> {
    [ObjectStoreName::Local, ObjectStoreName::S3_1, ObjectStoreName::S3_2]
      .into_iter()
      .filter_map(|name| self.store(name).map(|store| (name, store)))
  }

  /// When not configured, reads go to the first enabled store in the order local, s3_1, s3_2, which is the policy that
  /// predates object_storage_read_from.
  fn parse_read_from(&self, read_from: Option<&str>) -> InfuResult<Vec<ObjectStoreName>> {
    let read_from = read_from.map(|v| v.trim()).unwrap_or("");
    if read_from.is_empty() {
      return Ok(self.stores().map(|(name, _)| name).take(1).collect());
    }
    let mut result = vec![];
    for part in read_from.split(',').map(|p| p.trim()).filter(|p| !p.is_empty()) {
      let name = ObjectStoreName::from_str(part)?;
      if self.store(name).is_none() {
        return Err(
          format!("object_storage_read_from lists '{}', but that object store is not enabled.", name.as_str()).into(),
        );
      }
      if result.contains(&name) {
        return Err(format!("object_storage_read_from lists '{}' more than once.", name.as_str()).into());
      }
      result.push(name);
    }
    Ok(result)
  }

  /// The configured stores, rotated so successive reads start at successive stores, followed by any other enabled store
  /// as a last resort. Falling back to unlisted stores means a store missing an object costs egress elsewhere rather
  /// than failing the read.
  fn read_order(&self) -> Vec<ObjectStoreName> {
    let mut order = vec![];
    if !self.read_from.is_empty() {
      let start = self.next_read.fetch_add(1, Ordering::Relaxed) % self.read_from.len();
      order.extend_from_slice(&self.read_from[start..]);
      order.extend_from_slice(&self.read_from[..start]);
    }
    for (name, _) in self.stores() {
      if !order.contains(&name) {
        order.push(name);
      }
    }
    order
  }
}

pub fn from_config(config: &config::Config, data_dir: &str) -> InfuResult<Arc<ObjectStore>> {
  use crate::config::{
    CONFIG_ENABLE_LOCAL_OBJECT_STORAGE, CONFIG_ENABLE_S3_1_OBJECT_STORAGE, CONFIG_ENABLE_S3_2_OBJECT_STORAGE,
    CONFIG_OBJECT_STORAGE_READ_FROM, CONFIG_S3_1_BUCKET, CONFIG_S3_1_ENDPOINT, CONFIG_S3_1_KEY, CONFIG_S3_1_REGION,
    CONFIG_S3_1_SECRET, CONFIG_S3_2_BUCKET, CONFIG_S3_2_ENDPOINT, CONFIG_S3_2_KEY, CONFIG_S3_2_REGION,
    CONFIG_S3_2_SECRET,
  };
  new(
    data_dir,
    config.get_bool(CONFIG_ENABLE_LOCAL_OBJECT_STORAGE).map_err(|e| e.to_string())?,
    config.get_bool(CONFIG_ENABLE_S3_1_OBJECT_STORAGE).map_err(|e| e.to_string())?,
    config.get_string(CONFIG_S3_1_REGION).ok(),
    config.get_string(CONFIG_S3_1_ENDPOINT).ok(),
    config.get_string(CONFIG_S3_1_BUCKET).ok(),
    config.get_string(CONFIG_S3_1_KEY).ok(),
    config.get_string(CONFIG_S3_1_SECRET).ok(),
    config.get_bool(CONFIG_ENABLE_S3_2_OBJECT_STORAGE).map_err(|e| e.to_string())?,
    config.get_string(CONFIG_S3_2_REGION).ok(),
    config.get_string(CONFIG_S3_2_ENDPOINT).ok(),
    config.get_string(CONFIG_S3_2_BUCKET).ok(),
    config.get_string(CONFIG_S3_2_KEY).ok(),
    config.get_string(CONFIG_S3_2_SECRET).ok(),
    config.get_string(CONFIG_OBJECT_STORAGE_READ_FROM).ok(),
  )
  .map_err(|e| format!("Failed to initialize object store: {}", e).into())
}

#[cfg(test)]
pub(crate) fn local_for_test(data_dir: &str) -> Arc<ObjectStore> {
  new(data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None).unwrap()
}

pub fn new(
  data_dir: &str,
  enable_local_object_storage: bool,
  enable_s3_1_object_storage: bool,
  s3_1_region: Option<String>,
  s3_1_endpoint: Option<String>,
  s3_1_bucket: Option<String>,
  s3_1_key: Option<String>,
  s3_1_secret: Option<String>,
  enable_s3_2_object_storage: bool,
  s3_2_region: Option<String>,
  s3_2_endpoint: Option<String>,
  s3_2_bucket: Option<String>,
  s3_2_key: Option<String>,
  s3_2_secret: Option<String>,
  read_from: Option<String>,
) -> InfuResult<Arc<ObjectStore>> {
  Ok(Arc::new(ObjectStore::new(
    data_dir,
    enable_local_object_storage,
    enable_s3_1_object_storage,
    s3_1_region,
    s3_1_endpoint,
    s3_1_bucket,
    s3_1_key,
    s3_1_secret,
    enable_s3_2_object_storage,
    s3_2_region,
    s3_2_endpoint,
    s3_2_bucket,
    s3_2_key,
    s3_2_secret,
    read_from,
  )?))
}

pub async fn get(object_store: Arc<ObjectStore>, user_id: Uid, id: Uid, encryption_key: &str) -> InfuResult<Vec<u8>> {
  get_by_key(&object_store, &ObjectKey::new(&user_id, &id, None)?, encryption_key).await
}

pub async fn get_by_key(store: &ObjectStore, key: &ObjectKey, encryption_key: &str) -> InfuResult<Vec<u8>> {
  key.validate()?;
  // A fetch error permits fallback to another replica of this exact key. A decryption failure is more
  // likely to indicate a wrong key than a bad copy.
  let order = store.read_order();
  let mut last_err = None;
  for (i, name) in order.iter().enumerate() {
    let replica = store.store(*name).ok_or("Object store is disabled.")?;
    match replica.get(key).await {
      Ok(ciphertext) => return decrypt_file_data(encryption_key, &ciphertext, &key.to_string()),
      Err(e) => {
        if let Some(next) = order.get(i + 1) {
          warn!("Object '{key}' get from {} failed ({e}), falling back to {}", name.as_str(), next.as_str());
        }
        last_err = Some(e);
      }
    }
  }
  Err(last_err.unwrap_or_else(|| "No object store configured".into()))
}

pub async fn put(
  object_store: Arc<ObjectStore>,
  user_id: &Uid,
  id: &Uid,
  val: &[u8],
  encryption_key: &str,
) -> InfuResult<()> {
  let key = ObjectKey::new(user_id, id, None)?;
  match write_replicas(&object_store, &key, val, encryption_key).await? {
    PutOutcome::Written => Ok(()),
    PutOutcome::AlreadyExists => Err(format!("Object '{key}' already exists.").into()),
  }
}

/// Store a complete snapshot without changing the item. The publisher must still commit the returned
/// version against the same previous reference under the database lock.
pub(crate) async fn put_next_version(
  store: &ObjectStore,
  query: &Item,
  val: &[u8],
  encryption_key: &str,
) -> InfuResult<u32> {
  if query.item_type != ItemType::Search || query.object_version_id == Some(0) {
    return Err("Expected a query with a valid previous object version.".into());
  }
  let mut version = query.object_version_id.unwrap_or(0);
  loop {
    version = version.checked_add(1).ok_or("Query object versions exhausted.")?;
    let key = ObjectKey::new(&query.owner_id, &query.id, Some(version))?;
    // A different version changes the authenticated name, so even identical bytes must be encrypted again.
    if write_replicas(store, &key, val, encryption_key).await? == PutOutcome::Written {
      return Ok(version);
    }
  }
}

async fn write_replicas(
  store: &ObjectStore,
  key: &ObjectKey,
  val: &[u8],
  encryption_key: &str,
) -> InfuResult<PutOutcome> {
  let started = Instant::now();
  let encrypted = encrypt_file_data(encryption_key, val, &key.to_string())?;
  info!("Object upload '{key}' encrypted {} bytes in {} ms", val.len(), started.elapsed().as_millis());

  // Wait for every result, even after a collision. Only acknowledged writes belong to this attempt.
  let attempts = store.stores().map(|(name, replica)| {
    let bytes = encrypted.as_slice();
    async move {
      let start = Instant::now();
      let result = replica.put(key, bytes).await;
      (name, replica, start.elapsed(), result)
    }
  });
  let mut errors = vec![];
  let mut written = vec![];
  let mut collision = false;
  for (name, replica, elapsed, result) in join_all(attempts).await {
    match result {
      Ok(PutOutcome::Written) => {
        info!("Object upload '{key}' to {} completed in {} ms", name.as_str(), elapsed.as_millis());
        written.push((name, replica));
      }
      Ok(PutOutcome::AlreadyExists) => collision = true,
      Err(error) => {
        warn!("Object upload '{key}' to {} failed after {} ms: {error}", name.as_str(), elapsed.as_millis());
        errors.push(format!("{}: {error}", name.as_str()));
      }
    }
  }

  if errors.is_empty() && !collision {
    if written.is_empty() {
      return Err("No object store configured.".into());
    }
    return Ok(PutOutcome::Written);
  }
  // Never delete a conflicting object or a PUT with an unknown outcome. A transport error can arrive
  // after the provider stored the object. Reconciliation can find such an unreferenced copy later.
  for (name, replica) in written {
    if let Err(e) = replica.delete(key).await {
      errors.push(format!("Could not roll back '{key}' on {}: {e}", name.as_str()));
    }
  }
  if errors.is_empty() { Ok(PutOutcome::AlreadyExists) } else { Err(errors.join(", ").into()) }
}

pub async fn delete(object_store: Arc<ObjectStore>, user_id: &Uid, id: &Uid) -> InfuResult<()> {
  delete_by_key(&object_store, &ObjectKey::new(user_id, id, None)?).await
}

pub async fn delete_by_key(store: &ObjectStore, key: &ObjectKey) -> InfuResult<()> {
  key.validate()?;
  let results = join_all(store.stores().map(|(_, replica)| replica.delete(key))).await;
  let errors = results.into_iter().filter_map(Result::err).map(|e| e.to_string()).collect::<Vec<_>>();
  if errors.is_empty() { Ok(()) } else { Err(errors.join(", ").into()) }
}

/// A first PUT may have succeeded just before a crash or a lost response. Even a query
/// with no recorded version can therefore own snapshots, including after a log restore.
pub async fn delete_item_objects(store: &ObjectStore, item: &Item) -> InfuResult<u64> {
  let mut count = 0;
  if item.item_type == ItemType::Search {
    let key = ObjectKey::new(&item.owner_id, &item.id, item.object_version_id)?;
    count += delete_other_versions(store, &key).await?;
  }
  for key in object_refs(item) {
    delete_by_key(store, &key).await?;
    count += 1;
  }
  Ok(count)
}

async fn delete_other_versions(store: &ObjectStore, current: &ObjectKey) -> InfuResult<u64> {
  current.validate()?;
  // Finish all listings before deleting anything. A failure cleaning up history must leave
  // the referenced snapshot readable. Count each version once even if several stores hold it.
  let listings = join_all(
    store.stores().map(|(name, replica)| async move { (name, replica, replica.list_versions(current).await) }),
  )
  .await;
  if listings.is_empty() && current.is_versioned() {
    return Err("No object store configured.".into());
  }
  let mut versions = HashMap::<ObjectKey, Vec<_>>::new();
  for (name, replica, result) in listings {
    for key in result.map_err(|e| format!("Could not list versions of '{current}' on {}: {e}", name.as_str()))? {
      if key != *current {
        versions.entry(key).or_default().push(replica);
      }
    }
  }
  for (key, copies) in &versions {
    for result in join_all(copies.iter().map(|replica| replica.delete(key))).await {
      result?;
    }
  }
  Ok(versions.len() as u64)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PutOutcome {
  Written,
  AlreadyExists,
}

#[async_trait]
pub trait IndividualObjectStore: Sync {
  async fn get(&self, key: &ObjectKey) -> InfuResult<Vec<u8>>;
  /// Versioned keys must be created exclusively, including during raw replica copies.
  async fn put(&self, key: &ObjectKey, val: &[u8]) -> InfuResult<PutOutcome>;
  async fn delete(&self, key: &ObjectKey) -> InfuResult<()>;
  async fn list(&self) -> InfuResult<Vec<ObjectKey>>;
  /// All versioned keys for this owner and item, excluding the unversioned original.
  async fn list_versions(&self, key: &ObjectKey) -> InfuResult<Vec<ObjectKey>>;
}

#[cfg(test)]
mod tests {
  use super::*;
  use ObjectStoreName::{S3_1, S3_2};

  fn s3_only_store(read_from: Option<&str>) -> InfuResult<ObjectStore> {
    let s3 =
      || (None, Some("s3.example.com".to_owned()), Some("b".to_owned()), Some("k".to_owned()), Some("s".to_owned()));
    let (r1, e1, b1, k1, s1) = s3();
    let (r2, e2, b2, k2, s2) = s3();
    ObjectStore::new("", false, true, r1, e1, b1, k1, s1, true, r2, e2, b2, k2, s2, read_from.map(|v| v.to_owned()))
  }

  #[test]
  fn unset_read_from_keeps_primary_then_secondary() {
    let store = s3_only_store(None).unwrap();
    assert_eq!(store.read_order(), vec![S3_1, S3_2]);
    assert_eq!(store.read_order(), vec![S3_1, S3_2]);
  }

  #[test]
  fn listed_stores_rotate_and_fall_back_to_unlisted() {
    let store = s3_only_store(Some(" s3_1, s3_2 ")).unwrap();
    assert_eq!(store.read_order(), vec![S3_1, S3_2]);
    assert_eq!(store.read_order(), vec![S3_2, S3_1]);
    assert_eq!(store.read_order(), vec![S3_1, S3_2]);

    let store = s3_only_store(Some("s3_2")).unwrap();
    assert_eq!(store.read_order(), vec![S3_2, S3_1]);
    assert_eq!(store.read_order(), vec![S3_2, S3_1]);
  }

  #[test]
  fn read_from_rejects_unknown_disabled_and_duplicate_stores() {
    assert!(s3_only_store(Some("s3_3")).is_err());
    assert!(s3_only_store(Some("local")).is_err());
    assert!(s3_only_store(Some("s3_1,s3_1")).is_err());
  }
}

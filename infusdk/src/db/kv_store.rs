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

use crate::util::infu::{InfuError, InfuResult};
use crate::util::uid::Uid;
use std::any::Any;
use std::collections::HashMap;
use std::collections::hash_map::Iter;
use tokio::fs::{File, OpenOptions};

use serde::Serialize;
use serde::ser::SerializeStruct;
use serde_json::Value::Object;
use serde_json::{self, Map, Value};
use tokio::io::AsyncWriteExt;
use tokio::io::{AsyncBufReadExt, BufReader, BufWriter};

pub trait JsonLogSerializable<T> {
  fn value_type_identifier() -> &'static str;

  fn get_id(&self) -> &Uid;

  fn to_json(&self) -> InfuResult<Map<String, Value>>;
  fn from_json(map: &Map<String, Value>) -> InfuResult<T>;

  fn create_json_update(old: &T, new: &T) -> InfuResult<Map<String, Value>>;
  fn apply_json_update(&mut self, map: &Map<String, Value>) -> InfuResult<()>;
}

pub trait LogReplayObserver<T> {
  fn on_descriptor(
    &mut self,
    _descriptor_record: &Map<String, Value>,
    _version: i64,
    _value_type: &str,
  ) -> InfuResult<()> {
    Ok(())
  }

  fn on_entry(&mut self, _entry: &T) -> InfuResult<()> {
    Ok(())
  }

  fn on_update(&mut self, _old: &T, _new: &T, _update_record: &Map<String, Value>) -> InfuResult<()> {
    Ok(())
  }

  fn on_replace(&mut self, _old: &T, _new: &T) -> InfuResult<()> {
    Ok(())
  }

  fn on_delete(&mut self, _old: &T) -> InfuResult<()> {
    Ok(())
  }

  fn on_custom_record(&mut self, _record: &Map<String, Value>) -> InfuResult<bool> {
    Ok(false)
  }
}

struct DescriptorRecord {
  version: i64,
  value_type: String,
}

impl Serialize for DescriptorRecord {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: serde::Serializer,
  {
    const NUM_FIELDS: usize = 3;
    let mut state = serializer.serialize_struct("Descriptor", NUM_FIELDS)?;
    state.serialize_field("__recordType", "descriptor")?;
    state.serialize_field("version", &self.version)?;
    state.serialize_field("valueType", &self.value_type)?;
    state.end()
  }
}

struct DeleteRecord {
  id: String,
}

impl Serialize for DeleteRecord {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: serde::Serializer,
  {
    const NUM_FIELDS: usize = 2;
    let mut state = serializer.serialize_struct("DeleteRecord", NUM_FIELDS)?;
    state.serialize_field("__recordType", "delete")?;
    state.serialize_field("id", &self.id)?;
    state.end()
  }
}

/// A pretty naive KV store implementation, but it'll probably be good enough indefinitely.
/// TODO (MEDIUM): Lock mechanism to ensure only one KVStore instance is accessing files at any given time.
pub struct KVStore<T>
where
  T: JsonLogSerializable<T>,
{
  log_path: String,
  map: HashMap<String, T>,
}

impl<T> KVStore<T>
where
  T: JsonLogSerializable<T>,
{
  pub async fn init(path: &str, version: i64) -> InfuResult<KVStore<T>> {
    if !std::path::Path::new(path).exists() {
      let file = File::create(path).await?;
      let mut writer = BufWriter::new(file);
      let descriptor = DescriptorRecord { value_type: String::from(T::value_type_identifier()), version };
      writer.write_all(serde_json::to_string(&descriptor)?.as_bytes()).await?;
      writer.write_all("\n".as_bytes()).await?;
      writer.flush().await?;
    }
    let map = Self::read_log(path, version).await?;
    Ok(Self { log_path: String::from(path), map })
  }

  pub async fn init_with_observer<O>(path: &str, version: i64, observer: &mut O) -> InfuResult<KVStore<T>>
  where
    T: Clone,
    O: LogReplayObserver<T>,
  {
    if !std::path::Path::new(path).exists() {
      let file = File::create(path).await?;
      let mut writer = BufWriter::new(file);
      let descriptor = DescriptorRecord { value_type: String::from(T::value_type_identifier()), version };
      writer.write_all(serde_json::to_string(&descriptor)?.as_bytes()).await?;
      writer.write_all("\n".as_bytes()).await?;
      writer.flush().await?;
    }
    let map = Self::read_log_with_observer(path, version, observer).await?;
    Ok(Self { log_path: String::from(path), map })
  }

  pub async fn add(&mut self, entry: T) -> InfuResult<()> {
    if self.map.contains_key(entry.get_id()) {
      return Err(format!("Entry with id {} already exists.", entry.get_id()).into());
    }
    let file = OpenOptions::new().append(true).open(&self.log_path).await?;
    let mut writer = BufWriter::new(file);
    writer.write_all(serde_json::to_string(&entry.to_json()?)?.as_bytes()).await?;
    writer.write_all("\n".as_bytes()).await?;
    writer.flush().await?;
    self.map.insert(entry.get_id().clone(), entry);
    Ok(())
  }

  pub async fn remove(&mut self, id: &str) -> InfuResult<T> {
    if !self.map.contains_key(id) {
      return Err(format!("Entry with id {} does not exist.", id).into());
    }
    let file = OpenOptions::new().append(true).open(&self.log_path).await?;
    let mut writer = BufWriter::new(file);
    let delete_record = DeleteRecord { id: String::from(id) };
    writer.write_all(serde_json::to_string(&delete_record)?.as_bytes()).await?;
    writer.write_all("\n".as_bytes()).await?;
    writer.flush().await?;
    Ok(self.map.remove(id).expect("entry checked before appending delete"))
  }

  pub fn get_iter(&self) -> Iter<'_, String, T> {
    self.map.iter()
  }

  pub fn get(&self, id: &str) -> Option<&T> {
    self.map.get(id)
  }

  pub async fn update(&mut self, updated: T) -> InfuResult<()> {
    let old = self.map.get(updated.get_id()).ok_or(format!("Entry with id {} does not exist.", updated.get_id()))?;
    let update_record = T::create_json_update(old, &updated)?;
    let file = OpenOptions::new().append(true).open(&self.log_path).await?;
    let mut writer = BufWriter::new(file);
    writer.write_all(serde_json::to_string(&update_record)?.as_bytes()).await?;
    writer.write_all("\n".as_bytes()).await?;
    writer.flush().await?;
    self.map.insert(updated.get_id().clone(), updated);
    Ok(())
  }

  /// Commit multiple ordinary update records without exposing a prefix of the batch.
  /// The caller holds the store exclusively. A failed or interrupted copy leaves the
  /// original log authoritative, and replay needs no new record type.
  pub async fn update_atomically(&mut self, updates: Vec<T>) -> InfuResult<()> {
    let mut records = Vec::new();
    let mut ids = std::collections::HashSet::new();
    for item in &updates {
      let id = item.get_id();
      if !ids.insert(id) {
        return Err(format!("Duplicate update for {id}.").into());
      }
      let old = self.map.get(id).ok_or_else(|| format!("Missing entry {id}."))?;
      serde_json::to_writer(&mut records, &T::create_json_update(old, item)?)?;
      records.push(b'\n');
    }

    let path = std::path::Path::new(&self.log_path);
    let temp = path.with_file_name(format!(".{}.pending", crate::util::uid::new_uid()));
    let mut source = File::open(path).await?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut staged = options.open(&temp).await?;
    let result: InfuResult<()> = async {
      tokio::io::copy(&mut source, &mut staged).await?;
      staged.write_all(&records).await?;
      staged.flush().await?;
      staged.set_permissions(source.metadata().await?.permissions()).await?;
      staged.sync_all().await?;
      drop(staged);
      drop(source);
      // No cancellation point between installing the file and publishing the new map.
      std::fs::rename(&temp, path)?;
      Ok(())
    }
    .await;
    if let Err(error) = result {
      let _ = tokio::fs::remove_file(&temp).await;
      return Err(error);
    }
    for item in updates {
      self.map.insert(item.get_id().clone(), item);
    }
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
      if let Err(error) = std::fs::File::open(dir).and_then(|f| f.sync_all()) {
        log::warn!("Committed log update but could not sync directory: {error}");
      }
    }
    Ok(())
  }

  /// Persist a complete value for an existing ID in one log record. This permits
  /// changing fields that incremental updates deliberately cannot change.
  pub async fn replace(&mut self, replacement: T) -> InfuResult<()> {
    if !self.map.contains_key(replacement.get_id()) {
      return Err(format!("Entry with id {} does not exist.", replacement.get_id()).into());
    }
    let mut record = replacement.to_json()?;
    record.insert(String::from("__recordType"), Value::String(String::from("replace")));
    let serialized = serde_json::to_string(&record)?;
    let file = OpenOptions::new().append(true).open(&self.log_path).await?;
    let mut writer = BufWriter::new(file);
    writer.write_all(serialized.as_bytes()).await?;
    writer.write_all("\n".as_bytes()).await?;
    writer.flush().await?;
    self.map.insert(replacement.get_id().clone(), replacement);
    Ok(())
  }

  fn read_log_record(
    result: &mut HashMap<String, T>,
    kvs: &Map<String, Value>,
    expected_version: i64,
  ) -> InfuResult<()> {
    let record_type = kvs
      .get("__recordType")
      .ok_or(InfuError::new("Log record is missing field __recordType."))?
      .as_str()
      .ok_or(InfuError::new("Log record type field is not of type 'string'."))?;

    match record_type {
      "descriptor" => {
        // Subsequent records in the log conform to this descriptor.
        let descriptor_version = kvs
          .get("version")
          .ok_or(InfuError::new("Descriptor log record does not specify a version."))?
          .as_i64()
          .ok_or(InfuError::new("Descriptor version does not have type 'number'."))?;
        if descriptor_version != expected_version {
          return Err(
            format!("Descriptor version is {}, but {} was expected.", descriptor_version, expected_version).into(),
          );
        }
        let value_type = kvs
          .get("valueType")
          .ok_or(InfuError::new("Descriptor log record does not specify a value type."))?
          .as_str()
          .ok_or(InfuError::new("Descriptor value_type field is not of type 'string'."))?;
        if value_type != T::value_type_identifier() {
          return Err(
            format!("Descriptor value_type is '{}', expecting '{}'.", value_type, T::value_type_identifier()).into(),
          );
        }
      }

      "entry" => {
        // Log record is a full specification of an entry value.
        let u = T::from_json(&kvs)?;
        if result.contains_key(u.get_id()) {
          return Err(
            format!("Entry log record has id '{}', but an entry with this id already exists.", u.get_id()).into(),
          );
        }
        result.insert(u.get_id().clone(), u);
      }

      "update" => {
        // Log record specifies an update to an entry value.
        let id = kvs
          .get("id")
          .ok_or(InfuError::new("Update log record does not specify an entry id."))?
          .as_str()
          .ok_or(InfuError::new("Update log record id does not have type 'string'."))?;
        let u = result
          .get_mut(&String::from(id))
          .ok_or(InfuError::new(&format!("Update record has id '{}', but this is unknown.", id)))?;
        u.apply_json_update(&kvs)?;
      }

      "replace" => {
        let u = T::from_json(&kvs)?;
        if !result.contains_key(u.get_id()) {
          return Err(format!("Replace record has id '{}', but this is unknown.", u.get_id()).into());
        }
        result.insert(u.get_id().clone(), u);
      }

      "delete" => {
        // Log record specifies that the entry with the given id should be deleted.
        let id = kvs
          .get("id")
          .ok_or(InfuError::new("Delete log record does not specify an entry id."))?
          .as_str()
          .ok_or(InfuError::new("Delete log record id does not have type 'string'."))?;
        if !result.contains_key(&String::from(id)) {
          return Err(format!("Delete record has id '{}', but this is unknown.", id).into());
        }
        result.remove(&String::from(id));
      }

      unexpected_record_type => {
        return Err(format!("Unknown log record type '{}'.", unexpected_record_type).into());
      }
    }

    Ok(())
  }

  async fn read_log(path: &str, expected_version: i64) -> InfuResult<HashMap<String, T>> {
    let mut result: HashMap<String, T> = HashMap::new();

    let f = BufReader::new(File::open(path).await?);
    let mut lines = f.lines();
    while let Some(line) = lines.next_line().await? {
      let item = serde_json::from_str::<serde_json::Value>(&line);
      match item? {
        Object(kvs) => {
          Self::read_log_record(&mut result, &kvs, expected_version)?;
        }
        unexpected_type => {
          return Err(
            format!("Log record has JSON type '{:?}', but 'Object' was expected.", unexpected_type.type_id()).into(),
          );
        }
      }
    }

    Ok(result)
  }

  async fn read_log_with_observer<O>(
    path: &str,
    expected_version: i64,
    observer: &mut O,
  ) -> InfuResult<HashMap<String, T>>
  where
    T: Clone,
    O: LogReplayObserver<T>,
  {
    let mut result: HashMap<String, T> = HashMap::new();

    let f = BufReader::new(File::open(path).await?);
    let mut lines = f.lines();
    while let Some(line) = lines.next_line().await? {
      let item = serde_json::from_str::<serde_json::Value>(&line);
      match item? {
        Object(kvs) => {
          let record_type = kvs
            .get("__recordType")
            .ok_or(InfuError::new("Log record is missing field __recordType."))?
            .as_str()
            .ok_or(InfuError::new("Log record type field is not of type 'string'."))?;

          match record_type {
            "descriptor" => {
              let descriptor_version = kvs
                .get("version")
                .ok_or(InfuError::new("Descriptor log record does not specify a version."))?
                .as_i64()
                .ok_or(InfuError::new("Descriptor version does not have type 'number'."))?;
              if descriptor_version != expected_version {
                return Err(
                  format!("Descriptor version is {}, but {} was expected.", descriptor_version, expected_version)
                    .into(),
                );
              }
              let value_type = kvs
                .get("valueType")
                .ok_or(InfuError::new("Descriptor log record does not specify a value type."))?
                .as_str()
                .ok_or(InfuError::new("Descriptor value_type field is not of type 'string'."))?;
              if value_type != T::value_type_identifier() {
                return Err(
                  format!("Descriptor value_type is '{}', expecting '{}'.", value_type, T::value_type_identifier())
                    .into(),
                );
              }
              observer.on_descriptor(&kvs, descriptor_version, value_type)?;
            }

            "entry" => {
              let u = T::from_json(&kvs)?;
              if result.contains_key(u.get_id()) {
                return Err(
                  format!("Entry log record has id '{}', but an entry with this id already exists.", u.get_id()).into(),
                );
              }
              observer.on_entry(&u)?;
              result.insert(u.get_id().clone(), u);
            }

            "update" => {
              let id = kvs
                .get("id")
                .ok_or(InfuError::new("Update log record does not specify an entry id."))?
                .as_str()
                .ok_or(InfuError::new("Update log record id does not have type 'string'."))?;
              let u = result
                .get_mut(&String::from(id))
                .ok_or(InfuError::new(&format!("Update record has id '{}', but this is unknown.", id)))?;
              let old = u.clone();
              u.apply_json_update(&kvs)?;
              observer.on_update(&old, u, &kvs)?;
            }

            "replace" => {
              let u = T::from_json(&kvs)?;
              let old = result
                .get(u.get_id())
                .ok_or(format!("Replace record has id '{}', but this is unknown.", u.get_id()))?;
              observer.on_replace(old, &u)?;
              result.insert(u.get_id().clone(), u);
            }

            "delete" => {
              let id = kvs
                .get("id")
                .ok_or(InfuError::new("Delete log record does not specify an entry id."))?
                .as_str()
                .ok_or(InfuError::new("Delete log record id does not have type 'string'."))?;
              let old = result
                .remove(&String::from(id))
                .ok_or(format!("Delete record has id '{}', but this is unknown.", id))?;
              observer.on_delete(&old)?;
            }

            _ => {
              if !observer.on_custom_record(&kvs)? {
                return Err(format!("Unknown log record type '{}'.", record_type).into());
              }
            }
          }
        }
        unexpected_type => {
          return Err(
            format!("Log record has JSON type '{:?}', but 'Object' was expected.", unexpected_type.type_id()).into(),
          );
        }
      }
    }

    Ok(result)
  }
}

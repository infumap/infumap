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

use async_trait::async_trait;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, new_uid, uid_chars};
use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::fs;
use tokio::io::AsyncWriteExt;

use log::{info, warn};

use crate::util::fs::{construct_file_subpath, ensure_256_subdirs, expand_tilde, path_exists};

use super::object::{IndividualObjectStore, ObjectKey, PutOutcome};

pub struct FileStore {
  data_dir: PathBuf,
  user_existence_checked: HashSet<String>,
}

impl FileStore {
  fn new(data_dir: &str) -> InfuResult<FileStore> {
    let data_dir = expand_tilde(data_dir).ok_or(format!("Data path '{}' is not valid.", data_dir))?;
    Ok(FileStore { data_dir, user_existence_checked: HashSet::new() })
  }
}

/// Create a new FileStore instance.
/// One instance is designed to manage files on disk for all users.
/// Assumes the mandated data folder hierarchy.
/// Not thread safe, on a per item basis.
pub fn new(data_dir: &str) -> InfuResult<Arc<Mutex<FileStore>>> {
  Ok(Arc::new(Mutex::new(FileStore::new(data_dir)?)))
}

async fn object_path(store: Arc<Mutex<FileStore>>, key: &ObjectKey) -> InfuResult<PathBuf> {
  let files_dir = ensure_files_dir(store, key.owner_id()).await?;
  construct_file_subpath(&files_dir, &key.local_filename())
}

/// Publish only complete files. A hard link creates the final name exclusively, while a rename
/// could silently replace an existing version. Staging outside the prefix directories keeps partial writes out of listings.
async fn create_version(path: &Path, bytes: &[u8]) -> InfuResult<PutOutcome> {
  let files_dir = path.parent().and_then(Path::parent).ok_or("Invalid object path.")?;
  let temp = files_dir.join(format!(".{}.tmp", new_uid()));
  let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&temp).await?;
  let result = async {
    file.write_all(bytes).await?;
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    match fs::hard_link(&temp, path).await {
      Ok(()) => Ok(PutOutcome::Written),
      Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(PutOutcome::AlreadyExists),
      Err(e) => Err(e.into()),
    }
  }
  .await;
  if let Err(e) = fs::remove_file(&temp).await {
    warn!("Could not remove temporary object '{}': {e}", temp.display());
  }
  result
}

async fn list_subdir(
  files_dir: &Path,
  user_id: &Uid,
  subdir: &str,
  prefix: &str,
  result: &mut Vec<ObjectKey>,
) -> InfuResult<()> {
  let path = files_dir.join(subdir);
  let mut iter = fs::read_dir(&path).await.map_err(|e| format!("Could not list '{}': {e}", path.display()))?;
  while let Some(entry) = iter.next_entry().await? {
    let name = entry.file_name();
    let filename = name.to_str().ok_or_else(|| format!("Unexpected file: {name:?}"))?;
    if !filename.starts_with(prefix) {
      continue;
    }
    if !entry.file_type().await?.is_file() {
      return Err(format!("File directory should only contain files: '{}'", path.display()).into());
    }
    result.push(ObjectKey::from_local_entry(user_id, subdir, filename)?);
  }
  Ok(())
}

async fn ensure_files_dir(file_store: Arc<Mutex<FileStore>>, user_id: &Uid) -> InfuResult<PathBuf> {
  let files_dir = {
    let file_store = file_store.lock().unwrap();
    let mut path = file_store.data_dir.clone();
    path.push(format!("{}{}", String::from("user_"), user_id));
    path.push("files");
    if file_store.user_existence_checked.contains(user_id) {
      return Ok(path);
    }
    path
  };

  // The user is marked checked only once the directories exist: marked before, a concurrent put for the same user
  // skipped ahead and wrote into a sub directory not yet created. Until then, concurrent calls each check, and
  // tolerate the directories the others create.
  if !path_exists(&files_dir).await {
    match tokio::fs::create_dir(files_dir.as_path()).await {
      Ok(()) => info!("Created file store directory: '{}',", files_dir.as_path().to_str().unwrap()),
      Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
      Err(e) => return Err(format!("Could not create files directory: '{e}'").into()),
    }
  }
  let num_created = ensure_256_subdirs(&files_dir).await?;
  if num_created > 0 {
    warn!("Created {} file store sub directories", num_created);
  }
  file_store.lock().unwrap().user_existence_checked.insert(String::from(user_id));

  Ok(files_dir)
}

async fn all_user_data_dirs(path: &Path) -> InfuResult<Vec<String>> {
  let mut result = vec![];
  let mut iter = tokio::fs::read_dir(&path).await?;
  loop {
    let next_entry = iter.next_entry().await?;
    let Some(entry) = next_entry else {
      break;
    };
    let file_type = entry.file_type().await?;
    if !file_type.is_dir() {
      // pending users log is in the data directory as well.
      continue;
    }

    let entry_name = entry.file_name();
    let Some(dirname) = entry_name.to_str() else {
      continue;
    };
    // Ignore leftover metadata from the retired search processing store.
    if dirname == "search_processing" {
      continue;
    }
    let parts = dirname.split('_').collect::<Vec<&str>>();
    if parts.len() != 2 {
      warn!("Unexpected directory in data directory: '{}'.", dirname);
      continue;
    }
    let dir_userid = *parts.get(1).unwrap();
    result.push(dir_userid.to_owned());
  }

  Ok(result)
}

#[async_trait]
impl IndividualObjectStore for Arc<Mutex<FileStore>> {
  async fn get(&self, key: &ObjectKey) -> InfuResult<Vec<u8>> {
    Ok(fs::read(object_path(self.clone(), key).await?).await?)
  }

  async fn put(&self, key: &ObjectKey, val: &[u8]) -> InfuResult<PutOutcome> {
    let path = object_path(self.clone(), key).await?;
    if key.is_versioned() {
      return create_version(&path, val).await;
    }
    fs::write(path, val).await?;
    Ok(PutOutcome::Written)
  }

  async fn delete(&self, key: &ObjectKey) -> InfuResult<()> {
    let path = object_path(self.clone(), key).await?;
    match fs::remove_file(path).await {
      Ok(()) => Ok(()),
      Err(e) if key.is_versioned() && e.kind() == ErrorKind::NotFound => Ok(()),
      Err(e) => Err(e.into()),
    }
  }

  async fn list(&self) -> InfuResult<Vec<ObjectKey>> {
    let path = {
      let file_store = self.lock().unwrap();
      file_store.data_dir.clone()
    };

    let all_users = all_user_data_dirs(&path).await?;
    let mut result = vec![];
    for user_id in all_users {
      let files_dir = path.join(format!("user_{user_id}/files"));
      // A new account or restored log can have no local objects yet.
      if !fs::try_exists(&files_dir).await? {
        continue;
      }
      for i in uid_chars() {
        for j in uid_chars() {
          list_subdir(&files_dir, &user_id, &format!("{i}{j}"), "", &mut result).await?;
        }
      }
    }
    Ok(result)
  }

  async fn list_versions(&self, key: &ObjectKey) -> InfuResult<Vec<ObjectKey>> {
    let files_dir = self.lock().unwrap().data_dir.join(format!("user_{}/files", key.owner_id()));
    let mut result = vec![];
    if fs::try_exists(&files_dir).await? {
      let prefix = format!("{}_", key.item_id());
      list_subdir(&files_dir, key.owner_id(), &key.item_id()[..2], &prefix, &mut result).await?;
    }
    Ok(result)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn concurrent_creates_install_one_complete_version_and_listings_reject_bad_paths() {
    let (db, owner, id, _dir) = crate::web::routes::command::test_pdf_db().await;
    let store = new(db.item.data_dir()).unwrap();
    let key = ObjectKey::new(&owner, &id, Some(1)).unwrap();
    let path = object_path(store.clone(), &key).await.unwrap();
    let (a, b) = tokio::join!(store.put(&key, b"first"), store.put(&key, b"second"));
    let expected: &[u8] = match (a.unwrap(), b.unwrap()) {
      (PutOutcome::Written, PutOutcome::AlreadyExists) => b"first",
      (PutOutcome::AlreadyExists, PutOutcome::Written) => b"second",
      outcomes => panic!("Expected exactly one writer, got {outcomes:?}"),
    };
    assert_eq!(fs::read(&path).await.unwrap(), expected);
    assert_eq!(store.list().await.unwrap(), [key.clone()]);
    let invalid = path.with_file_name(format!("{id}_01"));
    fs::rename(&path, &invalid).await.unwrap();
    assert!(store.list().await.unwrap_err().to_string().contains("Invalid object key"));
    let wrong_prefix = if id.starts_with("00") { "01" } else { "00" };
    let misplaced = path.parent().unwrap().parent().unwrap().join(wrong_prefix).join(key.local_filename());
    fs::rename(&invalid, misplaced).await.unwrap();
    assert!(store.list().await.unwrap_err().to_string().contains("wrong subdirectory"));
  }
}

//! The local working copy is shared by live chat, file routes and search. Only a missing
//! published transcript needs an object read. Publication runs separately from the turn.

mod cleanup;
mod edit;
mod format;
mod history;
pub(crate) mod publication;
mod search;
mod settings;
#[cfg(test)]
mod tests;
pub(crate) mod view;

#[cfg(test)]
use cleanup::remove_orphan_transcripts;
#[cfg(test)]
pub(crate) use cleanup::remove_transcript_unless_locked;
pub(crate) use cleanup::{delete_query_item_transcript, lock_for_deletion, remove_orphan_chat_transcripts};
pub(crate) use edit::LockedTranscript;
pub(crate) use format::*;
pub(crate) use history::ChatHistoryMessage;
pub(crate) use search::read_for_search;
pub(crate) use settings::TurnSettings;

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use infusdk::item::{Item, ItemType, RelationshipToParent};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid, new_uid};
use serde::{Deserialize, Serialize};
use tokio::fs;
use tokio::sync::Mutex as AsyncMutex;

use super::artifact_io::atomic_write;
use crate::storage::db::Db;
use crate::storage::object::{ObjectKey, ObjectStore, get_by_key, object_refs, put_next_version};
use crate::util::fs::expand_tilde;

pub fn transcript_path(data_dir: &str, user_id: &str, query_item_id: &str) -> InfuResult<PathBuf> {
  if !is_uid(user_id) || !is_uid(query_item_id) {
    return Err(format!("Invalid transcript id '{}' for user '{}'.", query_item_id, user_id).into());
  }
  let mut path = expand_tilde(data_dir).ok_or("Could not interpret path.")?;
  path.push(format!("user_{user_id}"));
  path.push("chats");
  path.push(format!("{query_item_id}.chat"));
  Ok(path)
}

pub(crate) fn is_queries_page_query_item(db: &Db, item: &Item) -> bool {
  item.item_type == ItemType::Search
    && item.relationship_to_parent == RelationshipToParent::Child
    && db.user.get(&item.owner_id).is_some_and(|user| item.parent_id.as_ref() == Some(&user.queries_page_id))
}

pub(crate) fn active_query(db: &Db, item: &Item) -> bool {
  // A page can be converted to a table or composite without rewriting its children.
  item.item_type == ItemType::Search
    && item.relationship_to_parent == RelationshipToParent::Child
    && item
      .parent_id
      .as_ref()
      .and_then(|id| db.item.get(id).ok())
      .is_some_and(|parent| parent.owner_id == item.owner_id)
    && !crate::ai::search_eligibility::is_in_trash(db, item)
}

pub(crate) fn authorized_query<'a>(db: &'a Db, owner: &Uid, id: &Uid) -> InfuResult<&'a Item> {
  db.item
    .get(id)
    .ok()
    .filter(|item| &item.owner_id == owner && active_query(db, item))
    .ok_or_else(|| "The chat was not found.".into())
}

/// A query outside Queries can be a search box without a conversation. A published
/// chat still exists if it needs to recover its missing working copy.
pub(crate) struct ChatSource {
  pub data_dir: String,
  key: Option<ObjectKey>,
}

impl ChatSource {
  async fn find(db: &AsyncMutex<Db>, owner: &Uid, id: &Uid) -> InfuResult<Option<Self>> {
    let guard = db.lock().await;
    let item = authorized_query(&guard, owner, id)?;
    let data_dir = guard.item.data_dir().to_owned();
    let key = object_refs(item).next();
    let needs_file = key.is_none() && !is_queries_page_query_item(&guard, item);
    drop(guard);
    if needs_file && !fs::try_exists(transcript_path(&data_dir, owner, id)?).await? {
      return Ok(None);
    }
    Ok(Some(Self { data_dir, key }))
  }

  pub async fn open(db: &AsyncMutex<Db>, owner: &Uid, id: &Uid) -> InfuResult<Self> {
    Self::find(db, owner, id).await?.ok_or_else(|| "The chat was not found.".into())
  }
}

struct Published<'a> {
  db: &'a AsyncMutex<Db>,
  store: &'a ObjectStore,
  key: ObjectKey,
}

/// A recovered object has already passed the full parser. Keep that result for
/// callers that need the transcript. Raw downloads only need the bytes.
#[derive(Default)]
struct WorkingCopy {
  bytes: Vec<u8>,
  recovered: Option<Transcript>,
}

impl WorkingCopy {
  fn local(bytes: Vec<u8>) -> Self {
    Self { bytes, recovered: None }
  }

  fn parse(self, id: &Uid) -> InfuResult<TranscriptSnapshot> {
    let transcript = match self.recovered {
      Some(chat) => Some(chat),
      None => parse_for_query(&self.bytes, id)?,
    };
    Ok(TranscriptSnapshot { bytes: self.bytes, transcript })
  }
}

/// A short-lived read for a single turn startup, never shared across requests.
pub(crate) struct TranscriptSnapshot {
  bytes: Vec<u8>,
  transcript: Option<Transcript>,
}

impl TranscriptSnapshot {
  pub fn setup(&self) -> Option<&ChatSetup> {
    self.transcript.as_ref()?.header.setup.as_ref()
  }

  pub fn transcript(&self) -> Option<&Transcript> {
    self.transcript.as_ref()
  }
}

pub(crate) struct ChatFile<'a> {
  pub owner: &'a Uid,
  pub id: &'a Uid,
  pub path: PathBuf,
  published: Option<Published<'a>>,
}

impl<'a> ChatFile<'a> {
  pub async fn open(db: &'a AsyncMutex<Db>, store: &'a ObjectStore, owner: &'a Uid, id: &'a Uid) -> InfuResult<Self> {
    Self::from_source(db, store, owner, id, ChatSource::open(db, owner, id).await?)
  }

  fn from_source(
    db: &'a AsyncMutex<Db>,
    store: &'a ObjectStore,
    owner: &'a Uid,
    id: &'a Uid,
    source: ChatSource,
  ) -> InfuResult<Self> {
    let published = source.key.map(|key| Published { db, store, key });
    Ok(Self { owner, id, path: transcript_path(&source.data_dir, owner, id)?, published })
  }

  #[cfg(test)]
  pub fn local(dir: &str, owner: &'a Uid, id: &'a Uid) -> InfuResult<Self> {
    Ok(Self { owner, id, path: transcript_path(dir, owner, id)?, published: None })
  }

  pub fn version(&self) -> Option<u32> {
    self.published.as_ref().and_then(|p| p.key.version_id())
  }

  /// An in-progress turn must remain readable without waiting for the writer. Only recovery
  /// needs exclusive access. Recheck the file after waiting for another reader's download.
  async fn load(&self) -> InfuResult<Option<WorkingCopy>> {
    let local = local_bytes(&self.path, self.id, self.version()).await?;
    if local.is_none() && self.published.is_some() {
      let _guard = chat_lock(self.owner, self.id).lock_owned().await;
      return self.load_locked().await;
    }
    Ok(local.map(WorkingCopy::local))
  }

  pub async fn read_bytes(&self) -> InfuResult<Option<Vec<u8>>> {
    Ok(self.load().await?.map(|mut copy| {
      copy.bytes.truncate(complete_len(&copy.bytes));
      copy.bytes
    }))
  }

  pub async fn read(&self) -> InfuResult<Option<Transcript>> {
    Ok(self.load().await?.unwrap_or_default().parse(self.id)?.transcript)
  }

  /// A missing request or an interrupted last turn is authoritative only under
  /// the lock. Older turns and finished replies are immutable even while another
  /// turn runs. Release the lock before provider discovery, which can take seconds.
  pub async fn snapshot_for_request(&self, request_id: &str) -> InfuResult<Option<TranscriptSnapshot>> {
    if let Ok(_guard) = chat_lock(self.owner, self.id).try_lock_owned() {
      return Ok(Some(self.load_locked().await?.unwrap_or_default().parse(self.id)?));
    }

    let Some(copy) = self.load().await? else { return Ok(None) };
    let snapshot = copy.parse(self.id)?;
    let Some(chat) = snapshot.transcript() else { return Ok(None) };
    let Some(index) = chat.request_index(request_id) else { return Ok(None) };
    if chat.turn_status(index, true) == TurnStatus::Running {
      return Ok(None);
    }
    Ok(Some(snapshot))
  }

  /// Caller holds the chat lock. Keep a partial tail here so the writer can repair it.
  async fn load_locked(&self) -> InfuResult<Option<WorkingCopy>> {
    if let Some(bytes) = local_bytes(&self.path, self.id, self.version()).await? {
      return Ok(Some(WorkingCopy::local(bytes)));
    }
    let Some(source) = &self.published else { return Ok(None) };
    let base_version = source.key.version_id().ok_or("Missing transcript version.")?;
    let secret = {
      let db = source.db.lock().await;
      self.check_current(&db)?;
      db.user.get(self.owner).ok_or("Chat owner not found.")?.object_encryption_key.clone()
    };
    let bytes = get_by_key(source.store, &source.key, &secret).await?;
    let transcript = validate_chat_snapshot(&bytes, self.id)?;

    // Stage a complete file outside the DB lock. Install exclusively so a working copy that
    // appeared during the download always wins, even if another process supplied it.
    let temp = self.path.with_file_name(format!(".artifact-{}.tmp", new_uid()));
    atomic_write(&temp, &bytes).await?;
    let result = async {
      let install = {
        let db = source.db.lock().await;
        self.check_current(&db)?;
        fs::hard_link(&temp, &self.path).await
      };
      match install {
        Ok(()) => {
          CopyState { base_version: Some(base_version), dirty: false }.save(&self.path).await?;
          Ok(Some(WorkingCopy { bytes, recovered: Some(transcript) }))
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
          let existing = local_bytes(&self.path, self.id, self.version()).await?;
          Ok(Some(WorkingCopy::local(existing.ok_or("Chat changed during recovery.")?)))
        }
        Err(e) => Err(e.into()),
      }
    }
    .await;
    let _ = fs::remove_file(temp).await;
    result
  }

  fn check_current(&self, db: &Db) -> InfuResult<()> {
    let item = authorized_query(db, self.owner, self.id)?;
    if item.object_version_id != self.version() {
      return Err("The published chat changed during recovery. Retry the request.".into());
    }
    Ok(())
  }
}

async fn local_bytes(path: &Path, id: &Uid, version: Option<u32>) -> InfuResult<Option<Vec<u8>>> {
  let bytes = match fs::read(path).await {
    Ok(bytes) => bytes,
    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
    Err(e) => return Err(e.into()),
  };
  // Raw downloads and search do not parse the entire file. Reject a misplaced working copy
  // here as well as validating complete snapshots with the live transcript parser on recovery.
  #[derive(Deserialize)]
  struct Identity<'a> {
    #[serde(rename = "queryItemId")]
    id: &'a str,
  }
  if let Some(end) = bytes.iter().position(|b| *b == b'\n') {
    match serde_json::from_slice::<Identity>(&bytes[..end]) {
      Ok(header) if header.id != id => return Err("Transcript belongs to a different query.".into()),
      Err(_) if version.is_some() => return Err("Invalid published chat header.".into()),
      _ => {}
    }
  } else if version.is_some() {
    return Err("Published chat has no complete local header.".into());
  }
  Ok(Some(bytes))
}

/// Startup runs before HTTP service begins. A missing published file needs background
/// recovery, not a synchronous remote read or an empty transcript fingerprint.
pub async fn local_for_startup(data_dir: &str, item: &Item) -> InfuResult<Option<Vec<u8>>> {
  let path = transcript_path(data_dir, &item.owner_id, &item.id)?;
  match local_bytes(&path, &item.id, item.object_version_id).await? {
    Some(mut bytes) => {
      bytes.truncate(complete_len(&bytes));
      Ok(Some(bytes))
    }
    None if item.object_version_id.is_none() => Ok(Some(vec![])),
    None => Ok(None),
  }
}

/// A dirty marker with no base version means the first upload is due once this chat
/// is no longer the newest. Pre-upgrade chats stay unmarked until continued.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CopyState {
  pub base_version: Option<u32>,
  pub dirty: bool,
}

impl CopyState {
  async fn read(path: &Path) -> InfuResult<Option<Self>> {
    match fs::read(path.with_extension("storage.json")).await {
      Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
      Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
      Err(e) => Err(e.into()),
    }
  }

  pub async fn load_for_edit(path: &Path, version: Option<u32>) -> InfuResult<Option<Self>> {
    // An upload can finish between opening a chat and getting its lock. Always check the
    // marker under the lock, even if the query had no published version when opened.
    let Some(mut state) = Self::read(path).await? else {
      if version.is_none() {
        return Ok(None);
      }
      let state = Self { base_version: version, dirty: true };
      state.save(path).await?;
      return Ok(Some(state));
    };
    if state.base_version != version {
      state.mark_dirty(path).await?;
    }
    Ok(Some(state))
  }

  async fn save(&self, path: &Path) -> InfuResult<()> {
    atomic_write(&path.with_extension("storage.json"), &serde_json::to_vec(self)?).await
  }

  /// Mark before changing the JSONL. A crash can leave an unnecessary pending snapshot,
  /// but never a clean marker for edits the publisher has yet to see.
  pub async fn mark_dirty(&mut self, path: &Path) -> InfuResult<()> {
    if !self.dirty {
      Self { dirty: true, ..*self }.save(path).await?;
      self.dirty = true;
    }
    Ok(())
  }
}

/// Publish an explicitly selected chat, or retry a previously marked upload at startup.
/// Waiting for the turn and holding the same lock through the PUT keeps the bytes stable.
/// Permanent deletion takes this lock too. Never hold the database across the upload.
pub(crate) async fn publish_chat(
  db: &AsyncMutex<Db>,
  store: &ObjectStore,
  owner: &Uid,
  id: &Uid,
  retry_only: bool,
) -> InfuResult<()> {
  let _guard = chat_lock(owner, id).lock_owned().await;
  let result = publish_locked(db, store, owner, id, retry_only).await;
  // Clear the pending flag before releasing the chat. Otherwise an edit immediately
  // following this upload can mistake it for an upload of the new bytes.
  if let Some(state) = &mut db.lock().await.chat_publications {
    state.finished(id, result.is_ok());
  }
  result
}

async fn publish_locked(
  db: &AsyncMutex<Db>,
  store: &ObjectStore,
  owner: &Uid,
  id: &Uid,
  retry_only: bool,
) -> InfuResult<()> {
  let (query, path, secret) = {
    let db = db.lock().await;
    let query = authorized_query(&db, owner, id)?.clone();
    let path = transcript_path(db.item.data_dir(), owner, id)?;
    let secret = db.user.get(owner).ok_or("Chat owner not found.")?.object_encryption_key.clone();
    (query, path, secret)
  };
  let state = CopyState::read(&path).await?;
  if retry_only && !state.is_some_and(|s| s.dirty) {
    return Ok(());
  }
  let pending = CopyState { base_version: query.object_version_id, dirty: true };
  if state == Some(CopyState { dirty: false, ..pending }) {
    return Ok(());
  }

  // A missing working copy must never cause a previous snapshot to be republished as an edit.
  let bytes = fs::read(&path).await?;
  validate_chat_snapshot(&bytes, id)?;
  if state != Some(pending) {
    pending.save(&path).await?;
  }
  let version = put_next_version(store, &query, &bytes, &secret).await?;
  {
    let mut db = db.lock().await;
    authorized_query(&db, owner, id)?;
    if !db.item.advance_query_object_version(owner, id, query.object_version_id, version).await? {
      return Err("The published chat changed during upload.".into());
    }
  }
  // A crash between the log append and this write can cause one redundant version on retry.
  CopyState { base_version: Some(version), dirty: false }.save(&path).await
}

fn complete_len(bytes: &[u8]) -> usize {
  bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |index| index + 1)
}

type ChatLockKey = (Uid, Uid);

fn chat_locks() -> &'static Mutex<HashMap<ChatLockKey, Weak<tokio::sync::Mutex<()>>>> {
  static LOCKS: OnceLock<Mutex<HashMap<ChatLockKey, Weak<tokio::sync::Mutex<()>>>>> = OnceLock::new();
  LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn chat_lock(user_id: &Uid, query_item_id: &Uid) -> Arc<tokio::sync::Mutex<()>> {
  let mut locks = chat_locks().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
  let key = (user_id.clone(), query_item_id.clone());
  if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
    return lock;
  }
  locks.retain(|_, lock| lock.strong_count() > 0);
  let lock = Arc::new(tokio::sync::Mutex::new(()));
  locks.insert(key, Arc::downgrade(&lock));
  lock
}

/// A running turn, recovery, publication or deletion holds this lock.
pub(crate) fn chat_is_locked(user_id: &Uid, query_item_id: &Uid) -> bool {
  let locks = chat_locks().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
  let key = (user_id.clone(), query_item_id.clone());
  locks.get(&key).and_then(Weak::upgrade).is_some_and(|lock| lock.try_lock().is_err())
}

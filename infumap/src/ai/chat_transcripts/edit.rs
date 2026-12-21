// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

use super::format::*;
use super::{ChatFile, CopyState, TranscriptSnapshot, chat_lock, complete_len};
use crate::ai::artifact_io::atomic_write;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use std::path::PathBuf;
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio::sync::OwnedMutexGuard;

impl ChatFile<'_> {
  /// Never wait on a running turn, publication or deletion. Once acquired, the
  /// lock covers tail repair, request and revision checks, and the entire edit.
  pub async fn try_edit(&self, previous: Option<TranscriptSnapshot>) -> InfuResult<Option<LockedTranscript>> {
    let Ok(guard) = chat_lock(self.owner, self.id).try_lock_owned() else {
      return Ok(None);
    };
    let path = self.path.clone();
    let copy = self.load_locked().await?.unwrap_or_default();
    // Neither revision nor length detects every change: responses and end
    // records don't bump the revision. Only reuse an exact match.
    let snapshot = match previous {
      Some(snapshot) if snapshot.bytes == copy.bytes => snapshot,
      _ => copy.parse(self.id)?,
    };
    let state = CopyState::load_for_edit(&path, self.version()).await?;
    let complete = complete_len(&snapshot.bytes);
    if snapshot.transcript.is_some() && complete < snapshot.bytes.len() {
      let file = fs::OpenOptions::new().write(true).open(&path).await?;
      file.set_len(complete as u64).await?;
      file.sync_all().await?;
    }
    Ok(Some(LockedTranscript {
      _guard: guard,
      id: self.id.clone(),
      path,
      state,
      transcript: snapshot.transcript,
      failed: false,
    }))
  }
}

/// A transcript under the chat lock.
pub(crate) struct LockedTranscript {
  _guard: OwnedMutexGuard<()>,
  id: Uid,
  state: Option<CopyState>,
  path: PathBuf,
  /// None if the file does not exist, or has no complete header line.
  transcript: Option<Transcript>,
  /// Set when a write fails, after which the file may not match `transcript`. Taking the lock again
  /// re-reads and repairs it.
  failed: bool,
}

impl LockedTranscript {
  pub(crate) fn has_storage_marker(&self) -> bool {
    self.state.is_some()
  }

  pub(crate) fn transcript(&self) -> Option<&Transcript> {
    self.transcript.as_ref()
  }

  /// Creates the file with its header, atomically and synced. A file without a complete header line
  /// is replaced.
  pub(crate) async fn create(&mut self, created_at: i64, setup: Option<ChatSetup>) -> InfuResult<()> {
    if self.transcript.is_some() {
      return Err(format!("Transcript '{}' already exists.", self.path.display()).into());
    }
    let header = TranscriptHeader {
      version: TRANSCRIPT_FORMAT_VERSION,
      revision_base: None,
      query_item_id: self.id.clone(),
      created_at,
      server_version: env!("CARGO_PKG_VERSION").to_owned(),
      setup,
    };
    let line = record_line(&TranscriptRecord::Header(header.clone()))?;
    atomic_write(&self.path, line.as_bytes()).await?;
    self.transcript = Some(Transcript { header, turns: vec![] });
    Ok(())
  }

  /// The file's bytes: its complete records, since taking the lock truncated any incomplete last line.
  #[cfg(test)]
  pub(crate) async fn bytes(&self) -> InfuResult<Vec<u8>> {
    Ok(fs::read(&self.path).await?)
  }

  /// Replace the file atomically so unlocked readers see a complete transcript on either side of the edit.
  pub(crate) async fn delete_from(&mut self, request_id: &str, expected_revision: usize) -> InfuResult<bool> {
    let Some(chat) = self.transcript.as_mut() else { return Ok(false) };
    if chat.revision() != expected_revision {
      return Ok(false);
    }
    let Some(index) = chat.request_index(request_id) else { return Ok(false) };
    if index == 0 {
      return Ok(false);
    }
    let mut header = chat.header.clone();
    header.revision_base = Some(expected_revision + 1 - index);
    let mut bytes = record_line(&TranscriptRecord::Header(header.clone()))?.into_bytes();
    // Copy retained records verbatim, including fields from earlier transcript versions.
    let original = fs::read(&self.path).await?;
    let keep = chat.turns[..index].iter().map(|t| 1 + t.entries.len() + usize::from(t.end.is_some())).sum();
    for line in original.split_inclusive(|b| *b == b'\n').skip(1).take(keep) {
      bytes.extend_from_slice(line);
    }
    if let Some(state) = &mut self.state {
      state.mark_dirty(&self.path).await?;
    }
    atomic_write(&self.path, &bytes).await?;
    chat.header = header;
    chat.turns.truncate(index);
    Ok(true)
  }

  pub(crate) async fn append_user(&mut self, mut user: UserRecord) -> InfuResult<&Transcript> {
    user.includes_previous_error = self.transcript().and_then(|t| t.turns.last()).is_some_and(TranscriptTurn::failed);
    self.append(TranscriptRecord::User(user)).await?;
    self.transcript.as_ref().ok_or_else(|| "Transcript does not exist.".into())
  }

  /// Records a model request of the last turn, before it is sent.
  pub(crate) async fn append_request(&mut self, request: RequestRecord) -> InfuResult<()> {
    self.append(TranscriptRecord::Request(request)).await
  }

  pub(crate) async fn append_response(&mut self, response: ResponseRecord) -> InfuResult<()> {
    self.append(TranscriptRecord::Response(response)).await
  }

  pub(crate) async fn append_message(&mut self, message: MessageRecord) -> InfuResult<()> {
    self.append_work_message(message, vec![]).await
  }

  pub(crate) async fn append_work_message(&mut self, record: MessageRecord, made_work: Vec<Uid>) -> InfuResult<()> {
    self.append(TranscriptRecord::Message { record, made_work }).await
  }

  /// Ends the last turn, which must have the same request id and must not have ended.
  pub(crate) async fn append_end(&mut self, end: EndRecord) -> InfuResult<()> {
    self.append(TranscriptRecord::End(end)).await
  }

  pub(super) async fn append(&mut self, record: TranscriptRecord) -> InfuResult<()> {
    if self.failed {
      return Err(format!("An earlier write to transcript '{}' failed.", self.path.display()).into());
    }
    let transcript = self.transcript.as_mut().ok_or("Transcript does not exist.")?;
    transcript.check(&record)?;
    let line = record_line(&record)?;
    if let Some(state) = &mut self.state {
      state.mark_dirty(&self.path).await?;
    }
    let result: InfuResult<()> = async {
      let mut file = fs::OpenOptions::new().append(true).open(&self.path).await?;
      file.write_all(line.as_bytes()).await?;
      file.sync_data().await?;
      Ok(())
    }
    .await;
    if result.is_err() {
      self.failed = true;
      return result;
    }
    transcript.apply(record)
  }
}

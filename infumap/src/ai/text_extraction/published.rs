// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A published PDF is independent of the current request and its checkpoints.
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use infusdk::util::{infu::InfuResult, uid::is_uid};
use serde::{Deserialize, Serialize};
use tokio::{fs, sync::RwLock};

use crate::ai::artifact_io::{atomic_write, sha256};
use crate::ai::artifact_paths::published_pdf_dir;

const ACTIVE: &str = "active.json";
// Readers must finish opening the referenced generation before it is retired.
// No database or job lock may be acquired while holding this lock.
static FILES: RwLock<()> = RwLock::const_new(());

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Publication {
  pub schema_version: u32,
  pub generation: String,
  pub owner_id: String,
  pub item_id: String,
  pub source_created: i64,
  pub source_size: Option<i64>,
  pub source_sha256: String,
  pub model: String,
  pub quantization: Option<String>,
  pub prompt_version: u32,
  pub reasoning_effort: Option<super::reconstruction::PdfReasoningEffort>,
  pub published_at: i64,
  pub page_count: usize,
  pub markdown_sha256: String,
}

pub(crate) struct PublishedPdf {
  pub manifest: Publication,
  pub markdown: String,
}

impl Publication {
  pub(crate) fn fragment_input_sha256(&self) -> InfuResult<String> {
    // v2 keeps table labels and notes together. Restrict the upgrade to
    // published PDFs so existing standard PDFs keep their current fragments.
    Ok(sha256(&serde_json::to_vec(&("pdf-high-quality-v2", &self.generation, &self.markdown_sha256))?))
  }

  fn text_path(&self, dir: &Path) -> PathBuf {
    dir.join(format!("{}.md", self.generation))
  }

  pub(super) async fn prepare(&self, staging: &Path, bytes: &[u8]) -> InfuResult<()> {
    atomic_write(&self.text_path(staging), bytes).await?;
    atomic_write(&staging.join(ACTIVE), &serde_json::to_vec_pretty(self)?).await
  }
}

// Absence of the entire publication is the only case where standard text
// may be selected. In particular a lost active.json is not a first run.
async fn read(dir: &Path, owner: &str, item: &str) -> InfuResult<Option<PublishedPdf>> {
  if !fs::try_exists(dir).await? {
    return Ok(None);
  }
  let manifest: Publication = serde_json::from_slice(&fs::read(dir.join(ACTIVE)).await?)?;
  if manifest.schema_version != 1
    || !is_uid(&manifest.generation)
    || manifest.item_id != item
    || manifest.owner_id != owner
    || manifest.page_count == 0
    || manifest.model.is_empty()
    || manifest.prompt_version == 0
    || manifest.source_sha256.len() != 64
    || !manifest.source_sha256.bytes().all(|c| c.is_ascii_hexdigit())
  {
    return Err("Invalid high-quality PDF manifest.".into());
  }
  let path = manifest.text_path(dir);
  let markdown = fs::read_to_string(&path).await?;
  if markdown.is_empty() || sha256(markdown.as_bytes()) != manifest.markdown_sha256 {
    return Err(
      "High-quality Markdown was edited or damaged. Preserve any edits and restore the original before rerunning."
        .into(),
    );
  }
  Ok(Some(PublishedPdf { manifest, markdown }))
}

pub(crate) async fn active(data_dir: &str, owner: &str, item: &str) -> InfuResult<Option<PublishedPdf>> {
  let dir = published_pdf_dir(data_dir, owner, item)?;
  let _guard = FILES.read().await;
  read(&dir, owner, item).await.map_err(|e| e.with_context(format!("Cannot read high-quality PDF '{item}'")))
}

pub(super) async fn publish(dir: &Path, staging: &Path, manifest: &Publication) -> InfuResult<()> {
  let _guard = FILES.write().await;
  let previous = read(dir, &manifest.owner_id, &manifest.item_id).await?;
  if let Some(old) = previous {
    let old = old.manifest;
    if old.source_created != manifest.source_created || old.source_sha256 != manifest.source_sha256 {
      return Err("Published PDF belongs to a different source revision.".into());
    }
    if old.generation == manifest.generation {
      if old.markdown_sha256 != manifest.markdown_sha256 {
        return Err("Staged pages disagree with the published PDF generation.".into());
      }
      return Ok(());
    }
    // Make the complete new file durable before switching the sole pointer.
    fs::rename(manifest.text_path(staging), manifest.text_path(dir)).await?;
    fs::File::open(dir).await?.sync_all().await?;
    fs::rename(staging.join(ACTIVE), dir.join(ACTIVE)).await?;
    fs::File::open(dir).await?.sync_all().await?;
    if let Err(error) = fs::remove_file(old.text_path(dir)).await {
      log::warn!("Could not retire PDF generation '{}': {error}", old.generation);
    }
  } else {
    // Publish the first directory in one operation. Readers can never see
    // an empty directory that looks like a damaged active manifest.
    let parent = dir.parent().ok_or("Invalid PDF publication directory.")?;
    fs::create_dir_all(parent).await?;
    fs::rename(staging, dir).await?;
    fs::File::open(parent).await?.sync_all().await?;
  }
  Ok(())
}

pub(super) async fn remove(dir: &Path) -> InfuResult<()> {
  let _guard = FILES.write().await;
  match fs::remove_dir_all(dir).await {
    Ok(()) => Ok(()),
    Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
    Err(e) => Err(e.into()),
  }
}

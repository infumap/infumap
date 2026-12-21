use std::io::ErrorKind;
use std::sync::Arc;

use infusdk::item::Item;
use infusdk::util::infu::InfuResult;
use infusdk::util::time::unix_now_secs_i64;
use log::debug;
use serde::{Deserialize, Serialize};
use tokio::fs;

use crate::ai::artifact_io::{atomic_write, sha256};
use crate::ai::artifact_paths::{item_text_content_path, item_text_manifest_path};
use crate::storage::db::Db;
use crate::storage::object::{self as storage_object, ObjectStore};

use super::pdf::markdown_fragment_source;
use super::{FragmentSource, FragmentSourceKind, write_fragment_source_artifact};
use crate::ai::fragment::FragmentBuildOutcome;

const LOCAL_COPY_MIME_TYPES: [&str; 2] = ["text/markdown", "text/plain"];

pub struct ObjectTextFragmentBuildResult {
  pub had_fragment_source: bool,
  pub outcome: FragmentBuildOutcome,
}

/// Same location and status fields as extracted PDF text, so generated-text
/// routes, reprocessing and deletion treat both alike.
#[derive(Deserialize, Serialize)]
struct LocalCopyManifest {
  schema_version: u32,
  status: String,
  source_mime_type: String,
  content_mime_type: String,
  copied_at_unix_secs: i64,
}

/// The local copy of a Markdown or text item's original. Originals are
/// immutable, so like extracted PDF text an existing copy is trusted and never
/// checked against the original.
///
/// Deliberate trade-off: the copy duplicates the original on local disk so that
/// startup and fragment rebuilds never read object storage. The extra disk use
/// was accepted in exchange.
pub async fn read_local_text_copy(data_dir: &str, item: &Item) -> InfuResult<Option<Vec<u8>>> {
  let manifest = match fs::read(item_text_manifest_path(data_dir, &item.owner_id, &item.id)?).await {
    Ok(bytes) => serde_json::from_slice::<LocalCopyManifest>(&bytes).ok(),
    Err(error) if error.kind() == ErrorKind::NotFound => None,
    Err(error) => return Err(error.into()),
  };
  // Text left by a PDF or image before the item changed type is not a copy.
  let is_copy = manifest.is_some_and(|manifest| {
    manifest.status == "succeeded" && LOCAL_COPY_MIME_TYPES.contains(&manifest.source_mime_type.as_str())
  });
  if !is_copy {
    return Ok(None);
  }
  match fs::read(item_text_content_path(data_dir, &item.owner_id, &item.id)?).await {
    Ok(bytes) => Ok(Some(bytes)),
    Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
    Err(error) => Err(error.into()),
  }
}

/// Whether the item is of a type that has a local copy of its original.
pub fn is_local_text_copy_item(item: &Item) -> bool {
  item.mime_type.as_deref().is_some_and(|mime_type| LOCAL_COPY_MIME_TYPES.contains(&mime_type))
}

pub async fn read_or_create_local_text_copy(
  data_dir: &str,
  object_store: Arc<ObjectStore>,
  item: &Item,
  object_encryption_key: &str,
  source_label: &str,
) -> InfuResult<Vec<u8>> {
  if let Some(bytes) = read_local_text_copy(data_dir, item).await? {
    return Ok(bytes);
  }
  let bytes = storage_object::get(object_store, item.owner_id.clone(), item.id.clone(), object_encryption_key)
    .await
    .map_err(|e| format!("Could not read source {} object for '{}': {}", source_label, item.id, e))?;
  write_local_text_copy(data_dir, item, &bytes).await?;
  Ok(bytes)
}

/// Writes the local copy of an item's original. The manifest is written last, so a copy is only trusted once its
/// content is complete.
pub async fn write_local_text_copy(data_dir: &str, item: &Item, bytes: &[u8]) -> InfuResult<()> {
  let mime_type = item.mime_type.clone().unwrap_or_default();
  let manifest = LocalCopyManifest {
    schema_version: 1,
    status: "succeeded".to_owned(),
    source_mime_type: mime_type.clone(),
    content_mime_type: mime_type,
    copied_at_unix_secs: unix_now_secs_i64()?,
  };
  atomic_write(&item_text_content_path(data_dir, &item.owner_id, &item.id)?, bytes).await?;
  atomic_write(&item_text_manifest_path(data_dir, &item.owner_id, &item.id)?, &serde_json::to_vec_pretty(&manifest)?)
    .await?;
  Ok(())
}

async fn markdown_fragment_source_for_item(
  data_dir: &str,
  object_store: Arc<ObjectStore>,
  item: &Item,
  object_encryption_key: &str,
) -> InfuResult<(Option<FragmentSource>, String)> {
  let file_bytes =
    read_or_create_local_text_copy(data_dir, object_store, item, object_encryption_key, "markdown").await?;
  let input = sha256(&file_bytes);
  let Some(markdown) = normalize_utf8_text_source(&file_bytes, &item.id, "Markdown file")? else {
    return Ok((None, input));
  };

  Ok((markdown_fragment_source(FragmentSourceKind::Markdown, &markdown), input))
}

async fn text_fragment_source_for_item(
  data_dir: &str,
  object_store: Arc<ObjectStore>,
  item: &Item,
  object_encryption_key: &str,
) -> InfuResult<(Option<FragmentSource>, String)> {
  let file_bytes = read_or_create_local_text_copy(data_dir, object_store, item, object_encryption_key, "text").await?;
  let input = sha256(&file_bytes);
  let Some(text) = normalize_plain_text_source(&file_bytes, &item.id) else {
    return Ok((None, input));
  };

  Ok((markdown_fragment_source(FragmentSourceKind::Text, &text), input))
}

pub async fn build_markdown_fragment_artifact(
  data_dir: &str,
  object_store: Arc<ObjectStore>,
  item: &Item,
  object_encryption_key: &str,
) -> InfuResult<ObjectTextFragmentBuildResult> {
  let (fragment_source, input) =
    markdown_fragment_source_for_item(data_dir, object_store, item, object_encryption_key).await?;
  let had_fragment_source = fragment_source.is_some();
  let outcome =
    write_fragment_source_artifact(data_dir, item, fragment_source, FragmentSourceKind::Markdown, input).await?;
  Ok(ObjectTextFragmentBuildResult { had_fragment_source, outcome })
}

pub async fn build_text_fragment_artifact(
  data_dir: &str,
  object_store: Arc<ObjectStore>,
  item: &Item,
  object_encryption_key: &str,
) -> InfuResult<ObjectTextFragmentBuildResult> {
  let (fragment_source, input) =
    text_fragment_source_for_item(data_dir, object_store, item, object_encryption_key).await?;
  let had_fragment_source = fragment_source.is_some();
  let outcome =
    write_fragment_source_artifact(data_dir, item, fragment_source, FragmentSourceKind::Text, input).await?;
  Ok(ObjectTextFragmentBuildResult { had_fragment_source, outcome })
}

/// Only the visible conversation is searchable. Never make a generic text copy of a transcript.
pub async fn build_live_chat_fragment_artifact(
  data_dir: &str,
  db: &tokio::sync::Mutex<Db>,
  store: &ObjectStore,
  item: &Item,
) -> InfuResult<FragmentBuildOutcome> {
  let chat = crate::ai::chat_transcripts::read_for_search(db, store, item).await?;
  let source =
    normalize_text_source(&chat.text).and_then(|text| markdown_fragment_source(FragmentSourceKind::Chat, &text));
  write_fragment_source_artifact(data_dir, item, source, FragmentSourceKind::Chat, chat.fingerprint).await
}

fn normalize_utf8_text_source(bytes: &[u8], item_id: &str, source_label: &str) -> InfuResult<Option<String>> {
  let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
  let text =
    std::str::from_utf8(bytes).map_err(|e| format!("{} '{}' is not valid UTF-8: {}", source_label, item_id, e))?;
  Ok(normalize_text_source(text))
}

fn normalize_plain_text_source(bytes: &[u8], item_id: &str) -> Option<String> {
  let decoded = decode_plain_text_bytes(bytes);
  if decoded.encoding != "utf-8" {
    debug!("Decoded text file '{}' as {} for fragmenting.", item_id, decoded.encoding);
  }
  normalize_text_source(&decoded.text)
}

fn normalize_text_source(text: &str) -> Option<String> {
  let normalized = text.replace("\r\n", "\n").replace('\r', "\n").replace('\0', "").trim().to_owned();
  if normalized.is_empty() { None } else { Some(normalized) }
}

fn decode_plain_text_bytes(bytes: &[u8]) -> DecodedText {
  if let Some(text) = decode_utf8_bytes(bytes) {
    return DecodedText { text, encoding: "utf-8" };
  }
  if let Some(text) = decode_utf16_bom(bytes) {
    return text;
  }
  if looks_like_utf16(bytes) {
    return decode_utf16_without_bom(bytes);
  }
  DecodedText { text: decode_windows_1252(bytes), encoding: "windows-1252" }
}

fn decode_utf8_bytes(bytes: &[u8]) -> Option<String> {
  let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
  std::str::from_utf8(bytes).ok().map(str::to_owned)
}

fn decode_utf16_bom(bytes: &[u8]) -> Option<DecodedText> {
  if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
    return Some(DecodedText { text: decode_utf16_units(rest, true), encoding: "utf-16le" });
  }
  if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
    return Some(DecodedText { text: decode_utf16_units(rest, false), encoding: "utf-16be" });
  }
  None
}

fn looks_like_utf16(bytes: &[u8]) -> bool {
  if bytes.len() < 4 {
    return false;
  }
  let sample_len = bytes.len().min(4096);
  let sample = &bytes[..sample_len];
  let even_nuls = sample.iter().step_by(2).filter(|&&byte| byte == 0).count();
  let odd_nuls = sample.iter().skip(1).step_by(2).filter(|&&byte| byte == 0).count();
  let pairs = sample_len / 2;
  pairs > 0 && (even_nuls * 100 / pairs >= 30 || odd_nuls * 100 / pairs >= 30)
}

fn decode_utf16_without_bom(bytes: &[u8]) -> DecodedText {
  let sample_len = bytes.len().min(4096);
  let sample = &bytes[..sample_len];
  let even_nuls = sample.iter().step_by(2).filter(|&&byte| byte == 0).count();
  let odd_nuls = sample.iter().skip(1).step_by(2).filter(|&&byte| byte == 0).count();
  if odd_nuls >= even_nuls {
    DecodedText { text: decode_utf16_units(bytes, true), encoding: "utf-16le" }
  } else {
    DecodedText { text: decode_utf16_units(bytes, false), encoding: "utf-16be" }
  }
}

fn decode_utf16_units(bytes: &[u8], little_endian: bool) -> String {
  let units = bytes.chunks_exact(2).map(|chunk| {
    if little_endian { u16::from_le_bytes([chunk[0], chunk[1]]) } else { u16::from_be_bytes([chunk[0], chunk[1]]) }
  });
  std::char::decode_utf16(units).map(|result| result.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

fn decode_windows_1252(bytes: &[u8]) -> String {
  bytes
    .iter()
    .map(|&byte| match byte {
      0x80 => '\u{20ac}',
      0x82 => '\u{201a}',
      0x83 => '\u{0192}',
      0x84 => '\u{201e}',
      0x85 => '\u{2026}',
      0x86 => '\u{2020}',
      0x87 => '\u{2021}',
      0x88 => '\u{02c6}',
      0x89 => '\u{2030}',
      0x8a => '\u{0160}',
      0x8b => '\u{2039}',
      0x8c => '\u{0152}',
      0x8e => '\u{017d}',
      0x91 => '\u{2018}',
      0x92 => '\u{2019}',
      0x93 => '\u{201c}',
      0x94 => '\u{201d}',
      0x95 => '\u{2022}',
      0x96 => '\u{2013}',
      0x97 => '\u{2014}',
      0x98 => '\u{02dc}',
      0x99 => '\u{2122}',
      0x9a => '\u{0161}',
      0x9b => '\u{203a}',
      0x9c => '\u{0153}',
      0x9e => '\u{017e}',
      0x9f => '\u{0178}',
      0x81 | 0x8d | 0x8f | 0x90 | 0x9d => char::REPLACEMENT_CHARACTER,
      _ => char::from(byte),
    })
    .collect()
}

struct DecodedText {
  text: String,
  encoding: &'static str,
}

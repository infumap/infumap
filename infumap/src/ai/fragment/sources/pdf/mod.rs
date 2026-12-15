use std::sync::Arc;
use std::time::Duration;

use infusdk::item::Item;
use infusdk::util::infu::InfuResult;
use log::{debug, warn};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;

use crate::ai::text_extraction::{PdfVersion, read_pdf_text};
use crate::ai::user_id_for_log;
use crate::storage::object::{self as storage_object, ObjectStore};

use super::super::{FragmentBuildOutcome, FragmentInput};
use super::{FragmentSource, FragmentSourceKind, write_fragment_source_artifact};

mod blocks;
mod chunking;
mod code;
mod loader;
mod pages;
mod rendering;
mod splitting;
mod tables;
mod types;

use chunking::build_pdf_fragment_inputs;
pub use loader::load_pdf_markdown_artifact;

pub(super) const PDF_FRAGMENT_MIN_CHARS: usize = 500;
pub(super) const PDF_FRAGMENT_SOFT_LIMIT_CHARS: usize = 1400;
pub(super) const PDF_FRAGMENT_HARD_LIMIT_CHARS: usize = 1900;
pub(super) const PDF_FRAGMENT_SOFT_LIMIT_TOKENS: usize = 380;
pub(super) const PDF_FRAGMENT_HARD_LIMIT_TOKENS: usize = 440;
pub(super) const PDF_PAGE_BREAK_MIN_DASH_COUNT: usize = 8;
const PDF_CAPTION_REQUEST_TIMEOUT_SECS: u64 = 30 * 60;
const PDF_SOURCE_MIME_TYPE: &str = "application/pdf";

pub(crate) struct PreparedPdf {
  input: String,
  source: Option<FragmentSource>,
}

impl PreparedPdf {
  pub(crate) fn needs_caption(&self) -> bool {
    self.source.is_none()
  }
}

#[derive(Deserialize)]
struct PdfCaptionResponse {
  detailed_caption: String,
}

pub async fn pdf_fragment_source_for_item(data_dir: &str, item: &Item) -> InfuResult<Option<FragmentSource>> {
  // Keep first-line indentation until block parsing. The page splitter
  // already normalizes line endings.
  let Some(markdown) = read_pdf_text(data_dir, &item.owner_id, &item.id, PdfVersion::Active).await? else {
    return Ok(None);
  };

  let source = markdown_fragment_source(FragmentSourceKind::PdfMarkdown, &markdown);
  // A verified blank/decorative document is a complete extraction. An empty
  // fragment set removes previous hits without inventing a first-page caption.
  if source.is_none() && crate::ai::text_extraction::published_pdf(data_dir, &item.owner_id, &item.id).await?.is_some()
  {
    return Ok(Some(FragmentSource { source_kind: FragmentSourceKind::PdfMarkdown, fragments: vec![] }));
  }
  Ok(source)
}

pub(crate) async fn prepare_pdf_fragments(data_dir: &str, item: &Item) -> InfuResult<Option<PreparedPdf>> {
  let input = super::artifact_fragment_input_sha256(data_dir, item, None).await?;
  if super::super::fragment_inputs_are_current(data_dir, &item.owner_id, &item.id, &input).await? {
    return Ok(None);
  }
  let source = pdf_fragment_source_for_item(data_dir, item).await?;
  Ok(Some(PreparedPdf { input, source }))
}

pub(crate) async fn build_pdf_fragment_artifact(
  data_dir: &str,
  object_store: Arc<ObjectStore>,
  item: &Item,
  prepared: PreparedPdf,
  object_encryption_key: Option<&str>,
  pdf_caption_url: Option<&str>,
) -> InfuResult<FragmentBuildOutcome> {
  let PreparedPdf { input, source } = prepared;
  let result = match source {
    Some(fragment_source) => Ok(Some(fragment_source)),
    None => {
      pdf_first_page_caption_fragment_source_for_item(object_store, item, object_encryption_key, pdf_caption_url).await
    }
  };
  let _commit = super::super::PDF_FRAGMENT_COMMIT.lock().await;
  if super::artifact_fragment_input_sha256(data_dir, item, None).await? != input {
    // The new publication already queued its own build. A late caption
    // response must neither overwrite it nor put it on a retry delay.
    return Ok(FragmentBuildOutcome::default());
  }
  let fragment_source = result?;
  if fragment_source.is_none()
    && !matches!(
      crate::ai::text_extraction::pdf_text_artifact_state(data_dir, &item.owner_id, &item.id).await?,
      crate::ai::text_extraction::PdfTextArtifactState::Succeeded
    )
  {
    return Err("Empty PDF caption cannot establish empty content while text extraction is unfinished.".into());
  }
  write_fragment_source_artifact(data_dir, item, fragment_source, FragmentSourceKind::PdfFirstPageCaption, input).await
}

pub(super) fn markdown_fragment_source(source_kind: FragmentSourceKind, markdown: &str) -> Option<FragmentSource> {
  let fragments = build_pdf_fragment_inputs(markdown);
  if fragments.is_empty() {
    return None;
  }

  Some(FragmentSource { source_kind, fragments })
}

async fn pdf_first_page_caption_fragment_source_for_item(
  object_store: Arc<ObjectStore>,
  item: &Item,
  object_encryption_key: Option<&str>,
  pdf_caption_url: Option<&str>,
) -> InfuResult<Option<FragmentSource>> {
  let pdf_caption_url = pdf_caption_url.ok_or("PDF caption fallback is required but no service is configured.")?;
  let Some(object_encryption_key) = object_encryption_key else {
    warn!(
      "PDF '{}' (user {}) had no markdown fragments, but no object encryption key was available for first-page caption fallback.",
      item.id,
      user_id_for_log(&item.owner_id)
    );
    return Err("PDF caption fallback requires the object encryption key.".into());
  };

  let file_bytes =
    match storage_object::get(object_store, item.owner_id.clone(), item.id.clone(), object_encryption_key).await {
      Ok(bytes) => bytes,
      Err(e) => {
        warn!(
          "Could not read source PDF object for first-page caption fallback for '{}' (user {}): {}",
          item.id,
          user_id_for_log(&item.owner_id),
          e
        );
        return Err(e);
      }
    };

  debug!(
    "Sending PDF '{}' (user {}) to first-page caption fallback endpoint '{}' ({} bytes).",
    item.id,
    user_id_for_log(&item.owner_id),
    pdf_caption_url,
    file_bytes.len()
  );

  match request_pdf_first_page_caption(pdf_caption_url, file_bytes).await {
    Ok(Some(caption)) => {
      debug!(
        "Built first-page caption fallback fragment for PDF '{}' (user {}).",
        item.id,
        user_id_for_log(&item.owner_id)
      );
      Ok(pdf_first_page_caption_fragment_source(&caption))
    }
    Ok(None) => {
      warn!(
        "PDF first-page caption fallback returned no caption for '{}' (user {}).",
        item.id,
        user_id_for_log(&item.owner_id)
      );
      Ok(None)
    }
    Err(e) => {
      warn!(
        "PDF first-page caption fallback failed for '{}' (user {}) using '{}': {}",
        item.id,
        user_id_for_log(&item.owner_id),
        pdf_caption_url,
        e
      );
      Err(e.into())
    }
  }
}

async fn request_pdf_first_page_caption(pdf_caption_url: &str, file_bytes: Vec<u8>) -> Result<Option<String>, String> {
  let client = reqwest::ClientBuilder::new()
    .connect_timeout(Duration::from_secs(10))
    .timeout(Duration::from_secs(PDF_CAPTION_REQUEST_TIMEOUT_SECS))
    .build()
    .map_err(|e| format!("Could not build HTTP client: {}", e))?;
  let part = Part::bytes(file_bytes)
    .mime_str(PDF_SOURCE_MIME_TYPE)
    .map_err(|e| format!("Could not build multipart upload: {}", e))?;
  let form = Form::new().part("file", part);

  let response =
    client.post(pdf_caption_url).multipart(form).send().await.map_err(|e| format!("Request failed: {}", e))?;
  let status = response.status();
  let body = response.text().await.map_err(|e| format!("Could not read response body: {}", e))?;
  if !status.is_success() {
    return Err(format!("HTTP {}: {}", status, body));
  }

  let parsed: PdfCaptionResponse =
    serde_json::from_str(&body).map_err(|e| format!("Could not parse success response: {}", e))?;
  Ok(normalized_caption(Some(&parsed.detailed_caption)))
}

fn pdf_first_page_caption_fragment_source(caption: &str) -> Option<FragmentSource> {
  let caption = normalized_caption(Some(caption))?;
  let text = format!("First-page visual summary: {}", caption);
  Some(FragmentSource {
    source_kind: FragmentSourceKind::PdfFirstPageCaption,
    fragments: vec![FragmentInput::new(text).with_page_range(Some(1), Some(1))],
  })
}

fn normalized_caption(value: Option<&str>) -> Option<String> {
  let value = value?;
  let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
  if normalized.is_empty() { None } else { Some(normalized) }
}

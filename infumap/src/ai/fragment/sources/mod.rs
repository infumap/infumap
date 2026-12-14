use std::io::ErrorKind;
use std::path::PathBuf;

use infusdk::item::{Item, RelationshipToParent};
use infusdk::util::infu::InfuResult;
use serde::de::DeserializeOwned;
use tokio::fs;

use crate::storage::db::Db;

use super::types::{IMAGE_CONTENTS_SOURCE_KIND, IMAGE_DOCUMENT_SOURCE_KIND};
use super::{FragmentBuildOutcome, FragmentInput, FragmentSource, FragmentSourceKind, write_item_fragments};

mod image;
mod markdown;
mod pdf;
mod title;

pub use image::build_image_fragment_artifact;
pub use markdown::{
  build_chat_fragment_artifact, build_live_chat_fragment_artifact, build_markdown_fragment_artifact,
  build_text_fragment_artifact, is_local_text_copy_item, read_local_text_copy, read_or_create_local_text_copy,
  write_local_text_copy,
};
pub(crate) use pdf::{PreparedPdf, build_pdf_fragment_artifact, prepare_pdf_fragments};
pub use pdf::{load_pdf_markdown_artifact, pdf_fragment_source_for_item};
pub use title::{ItemTitleFragment, item_title_fragment_for_item};

fn single_fragment_source(source_kind: FragmentSourceKind, text: String) -> FragmentSource {
  FragmentSource { source_kind, fragments: vec![FragmentInput::new(text)] }
}

async fn write_fragment_source_artifact(
  data_dir: &str,
  item: &Item,
  fragment_source: Option<FragmentSource>,
  empty_kind: FragmentSourceKind,
  input_sha256: String,
) -> InfuResult<FragmentBuildOutcome> {
  match fragment_source {
    Some(fragment_source) => {
      write_item_fragments(data_dir, item, fragment_source.source_kind, fragment_source.fragments, Some(input_sha256))
        .await
    }
    None => write_item_fragments(data_dir, item, empty_kind, vec![], Some(input_sha256)).await,
  }
}

async fn read_json_if_exists<T: DeserializeOwned>(path: &PathBuf, artifact_label: &str) -> InfuResult<Option<T>> {
  let bytes = match fs::read(path).await {
    Ok(bytes) => bytes,
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
    Err(error) => return Err(format!("Could not read {} '{}': {}", artifact_label, path.display(), error).into()),
  };

  serde_json::from_slice(&bytes)
    .map(Some)
    .map_err(|error| format!("Could not parse {} '{}': {}", artifact_label, path.display(), error).into())
}

fn normalized_text(value: Option<&str>) -> Option<String> {
  let value = value?;
  let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
  if collapsed.is_empty() { None } else { Some(collapsed) }
}

/// A fragment's text for the lexical index, and apart from it the fragment's context, such as an image's parent title,
/// which helps the fragment match but cannot match it alone.
pub fn lexical_text_and_context(source_kind: &str, text: &str) -> (String, Option<String>) {
  match source_kind {
    IMAGE_CONTENTS_SOURCE_KIND | IMAGE_DOCUMENT_SOURCE_KIND => image::split_context_line(text),
    _ => (text.to_owned(), None),
  }
}

pub fn search_fragment_context_title_for_item(db: &Db, item: &Item) -> Option<String> {
  parent_title_for_item(db, item, true)
}

fn parent_title_for_item(db: &Db, item: &Item, include_attachment_parents: bool) -> Option<String> {
  match item.relationship_to_parent {
    RelationshipToParent::Child => titled_non_system_parent(db, item),
    RelationshipToParent::Attachment if include_attachment_parents => titled_non_system_parent(db, item),
    RelationshipToParent::Attachment | RelationshipToParent::NoParent => None,
  }
}

fn titled_non_system_parent(db: &Db, item: &Item) -> Option<String> {
  let parent_id = item.parent_id.as_ref()?;
  let user = db.user.get(&item.owner_id)?;
  if parent_id == &user.home_page_id || parent_id == &user.trash_page_id || parent_id == &user.dock_page_id {
    return None;
  }
  let parent = db.item.get(parent_id).ok()?;
  normalized_text(parent.title.as_deref())
}

/// Hash actual upstream files, including absence, plus the context used by the
/// builder. Model settings are deliberately excluded: accepted outputs stay put.
pub async fn artifact_fragment_input_sha256(data_dir: &str, item: &Item, context: Option<&str>) -> InfuResult<String> {
  use crate::ai::artifact_io::{file_sha256, sha256};
  use crate::ai::artifact_paths::{item_text_content_path, item_text_manifest_path};
  if item.mime_type.as_deref() == Some("application/pdf")
    && let Some(pdf) = crate::ai::text_extraction::published_pdf(data_dir, &item.owner_id, &item.id).await?
  {
    return pdf.manifest.fragment_input_sha256();
  }
  let image = super::super::image_tagging::is_supported_image_tagging_mime_type(item.mime_type.as_deref());
  let text = file_sha256(&item_text_content_path(data_dir, &item.owner_id, &item.id)?).await?;
  let manifest = file_sha256(&item_text_manifest_path(data_dir, &item.owner_id, &item.id)?).await?;
  let geo = if image { image::geo_artifact_input_sha256(data_dir, &item.owner_id, &item.id).await? } else { None };
  Ok(sha256(&serde_json::to_vec(&(
    "fragment-input-v1",
    &item.mime_type,
    text,
    manifest,
    geo,
    if image { item.title.as_deref() } else { None },
    if image { context } else { None },
  ))?))
}

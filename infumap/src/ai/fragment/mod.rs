mod artifacts;
mod types;

pub mod sources;

// Serialize the last input check and fragment write with PDF promotion and
// deletion. Never acquire the database lock or call GPU tools under this lock.
pub(crate) static PDF_FRAGMENT_COMMIT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub use artifacts::{
  FRAGMENTER_VERSION, FRAGMENTS_SCHEMA_VERSION, ItemFragmentRecord, clear_item_fragments,
  delete_item_fragment_artifacts, fragment_inputs_are_current, item_fragment_artifact_files_exist,
  read_item_fragment_metadata, read_item_fragments, write_item_fragments,
};
pub use types::{
  CHAT_SOURCE_KIND, FragmentBuildOutcome, FragmentInput, FragmentSource, FragmentSourceKind, ITEM_TITLE_SOURCE_KIND,
  is_lexical_search_source_kind, is_markdown_document_source_kind,
};

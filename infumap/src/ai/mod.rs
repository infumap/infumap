pub mod artifact_io;
pub mod artifact_paths;
pub mod batch_processing;
pub mod chat_transcripts;
pub mod document_pipeline;
pub mod fragment;
pub mod fragment_indexing;
pub mod geo;
pub mod gpu_tools;
pub mod image_pipeline;
pub mod image_tagging;
pub(crate) mod inference;
pub mod lexical_index;
pub mod metrics;
pub(crate) mod model_activity;
pub mod processing_retry;
pub mod search_eligibility;
pub mod search_index_paths;
pub mod search_processing;
pub mod search_processing_activity;
pub mod search_reconciliation;
pub mod search_status;
pub mod text_extraction;
pub mod title_indexing;
pub(crate) mod write_contract;

pub(crate) fn user_id_for_log(user_id: &str) -> String {
  let mut chars = user_id.chars();
  let prefix = chars.by_ref().take(5).collect::<String>();
  if chars.next().is_some() { format!("{}..", prefix) } else { prefix }
}

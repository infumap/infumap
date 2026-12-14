use infusdk::util::infu::InfuResult;

use crate::ai::text_extraction::{PdfVersion, read_pdf_text};

pub async fn load_pdf_markdown_artifact(data_dir: &str, user_id: &str, item_id: &str) -> InfuResult<Option<String>> {
  let Some(text) = read_pdf_text(data_dir, user_id, item_id, PdfVersion::Active).await? else {
    return Ok(None);
  };
  let normalized = text.replace("\r\n", "\n").replace('\r', "\n").trim().to_owned();
  Ok((!normalized.is_empty()).then_some(normalized))
}

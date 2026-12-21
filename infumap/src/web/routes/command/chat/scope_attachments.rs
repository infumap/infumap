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

//! Snapshots of item text for chat messages. A pasted reference prepares an attachment before sending, independent of
//! retrieval scope. The older item-scope protocol attaches each item the first time it is in scope. Models can skip
//! tool reads or answer after the first fragment, so both paths send the text with the message.
//!
//! A note or data item is its whole text. A page or table is its listing, then the whole text of each note the
//! listing cuts short and each data item in it. Pages and tables inside it are listed but not read, so choosing a
//! large tree does not fill the context. Oversized text is rejected for pasted references. The older protocol returns
//! a note about tool reads in place of the attachment's body.

use super::workspace_tools::{item_attachment_text, item_full_text, item_heading};
use super::*;
use crate::ai::chat_transcripts::ChatAttachment;
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DraftItemAttachment {
  /// The item read: a link's target when the link was attached. Sent back with the message, to record where the text
  /// came from.
  item_id: Uid,
  title: String,
  mime_type: String,
  text: String,
}

/// A snapshot the user explicitly attached. Read access is independent of the chat's retrieval scope.
pub(super) async fn draft_item_attachment(
  db: &Arc<tokio::sync::Mutex<Db>>,
  object_store: Arc<object::ObjectStore>,
  session: &Session,
  item_id: &Uid,
) -> Result<DraftItemAttachment, String> {
  let access = Access { user_id: &session.user_id, scope: None, granted: None };
  let text = item_full_text(db, object_store, &access, item_id).await?;
  if text.text.len() > ATTACHMENT_MAX_BYTES {
    return Err(format!("{} has more than 1 MB of text and cannot be attached in full.", text.title));
  }
  Ok(DraftItemAttachment { item_id: text.item_id, title: text.title, mime_type: text.mime_type, text: text.text })
}

/// Attachments for the items in `item_ids` that are still readable, in order.
pub(super) async fn scope_item_attachments(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user_id: &str,
  scope: &ResolvedScope,
  item_ids: &[Uid],
) -> Vec<ChatAttachment> {
  let access = Access { user_id, scope: Some(scope), granted: None };
  let mut attachments = Vec::new();
  for item_id in item_ids {
    let Some((title, text)) = item_attachment_text(db, &access, item_id).await else { continue };
    let text = if text.len() > ATTACHMENT_MAX_BYTES { too_large_text(db, &access, item_id, &text).await } else { text };
    attachments.push(ChatAttachment {
      id: new_uid(),
      item_id: Some(item_id.clone()),
      attached_by_user: false,
      title,
      mime_type: "text/markdown".to_owned(),
      size_bytes: text.len(),
      text,
    });
  }
  attachments
}

/// What the model gets in place of an item too large to attach: its header, and that it is to be read with the tools.
async fn too_large_text(db: &Arc<tokio::sync::Mutex<Db>>, access: &Access<'_>, item_id: &Uid, text: &str) -> String {
  let header = {
    let db = db.lock().await;
    let content = db.item.get(item_id).ok().and_then(|item| access.content(&db, item));
    content.map(|content| {
      let (heading, location) = item_heading(&db, access, content);
      format!("{heading}{location}")
    })
  };
  format!(
    "{}\nThis item is too large to include here ({} characters, 1 MB attachment limit). Read it with infumap_get_fragment, or search within \
    it with infumap_search.",
    header.unwrap_or_default(),
    text.chars().count()
  )
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ai::fragment::FragmentSourceKind;
  use crate::web::routes::command::scope::resolve_item_scope;
  use crate::web::routes::command::scope::test_db::TestDb;

  async fn attachments(t: TestDb, item_ids: &[Uid]) -> Vec<ChatAttachment> {
    let user_id = t.user_id.clone();
    let scope = resolve_item_scope(&t.db, &user_id, item_ids).unwrap();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    scope_item_attachments(&db, &user_id, &scope, item_ids).await
  }

  #[tokio::test]
  async fn a_note_is_attached_whole_after_its_header() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let text = format!("Meeting notes\n\n{}", "word ".repeat(2_000));
    let note = t.note(&home, &text, RelationshipToParent::Child).await;
    let attached = attachments(t, &[note.clone()]).await;
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0].item_id.as_ref(), Some(&note));
    assert!(attached[0].title.starts_with("Meeting notes · word"));
    let (header, body) = attached[0].text.split_once('\n').unwrap();
    assert!(header.contains(&format!("(infumap://{note}) (note)")), "{header}");
    assert_eq!(body, text.trim());
    assert_eq!(attached[0].size_bytes, attached[0].text.len());
  }

  #[tokio::test]
  async fn a_page_lists_its_files_with_their_size_but_not_their_text() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Reports").await;
    let file = t
      .non_note(&page, "report.txt", |item| {
        item.item_type = ItemType::File;
        item.mime_type = Some("text/plain".to_owned());
        item.file_size_bytes = Some(1);
        item.original_creation_date = Some(0);
      })
      .await;
    let fragments = ["the text of the report", "its second part"].map(|text| crate::ai::fragment::FragmentInput {
      text: text.to_owned(),
      page_start: None,
      page_end: None,
    });
    let data_dir = t.db.item.data_dir().to_owned();
    let item = t.db.item.get(&file).unwrap().clone();
    crate::ai::fragment::write_item_fragments(&data_dir, &item, FragmentSourceKind::Text, fragments.into(), None)
      .await
      .unwrap();
    let attached = attachments(t, &[page.clone()]).await;
    let text = &attached[0].text;
    assert!(text.contains(&format!("[report.txt](infumap://{file}) (file, text/plain, 2 fragments)")), "{text}");
    assert!(!text.contains("the text of the report"), "{text}");
  }

  #[tokio::test]
  async fn a_page_is_its_listing_then_the_notes_it_cuts_but_not_the_pages_inside_it() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Project").await;
    t.note(&page, "short note", RelationshipToParent::Child).await;
    let long_text = format!("Long note\n{}end of long note", "lorem ipsum ".repeat(100));
    let long = t.note(&page, &long_text, RelationshipToParent::Child).await;
    let inner = t.page(&page, "Inner").await;
    t.note(&inner, "inside the inner page", RelationshipToParent::Child).await;
    let attached = attachments(t, &[page.clone()]).await;
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0].title, "Project");
    let text = &attached[0].text;
    assert!(text.starts_with(&format!("[Project](infumap://{page}) (page, list layout, manual order)")), "{text}");
    assert!(text.contains("short note"));
    assert!(text.contains(&format!("[Inner](infumap://{inner}) (page, 1 item)")), "{text}");
    assert!(!text.contains("inside the inner page"));
    // The listing cuts the long note; its whole text follows the listing, once.
    let (listing, rest) = text.split_once("end of long note").unwrap();
    assert!(listing.contains("(truncated;"), "{listing}");
    assert!(!rest.contains("end of long note"));
    assert!(text.contains(&format!("(infumap://{long}) (note)\n{}", long_text.trim())), "{text}");
  }

  #[tokio::test]
  async fn an_item_too_large_to_attach_says_to_read_it_with_the_tools() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let note = t.note(&home, &"x".repeat(ATTACHMENT_MAX_BYTES + 1), RelationshipToParent::Child).await;
    let gone = new_uid();
    let attached = attachments(t, &[note.clone(), gone]).await;
    assert_eq!(attached.len(), 1);
    let text = &attached[0].text;
    assert!(text.contains(&format!("(infumap://{note}) (note)")), "{text}");
    assert!(text.contains("too large to include here") && text.contains("infumap_get_fragment"), "{text}");
    assert!(text.len() < 1_000);
  }
}

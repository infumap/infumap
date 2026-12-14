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

use super::container_fragments::{self, Access};
use super::transcript::ChatAttachment;
use super::*;
use crate::ai::fragment::sources::{
  is_local_text_copy_item, load_pdf_markdown_artifact, read_or_create_local_text_copy,
};
use crate::ai::fragment::{CHAT_SOURCE_KIND, FragmentSourceKind, read_item_fragments};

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
  if text.text.len() > CHAT_ATTACHMENT_MAX_BYTES {
    return Err(format!("{} has more than 1 MB of text and cannot be attached in full.", text.title));
  }
  Ok(DraftItemAttachment { item_id: text.item_id, title: text.title, mime_type: text.mime_type, text: text.text })
}

/// The whole text of an item, as a person reading it would want it all: also what a work item's inputs are made of.
pub(in crate::web::routes::command) struct ItemFullText {
  /// The item read: a link's target when given a link, and a work item, not its answer, when given one.
  pub item_id: Uid,
  pub title: String,
  pub field_label: String,
  pub mime_type: String,
  pub text: String,
}

/// The whole text of a note, data item, work item or container, read with `access`. An item with no readable text is
/// an error saying so, as is one over 1 MB of text before it is read, where its size is known.
pub(in crate::web::routes::command) async fn item_full_text(
  db: &Arc<tokio::sync::Mutex<Db>>,
  object_store: Arc<object::ObjectStore>,
  access: &Access<'_>,
  item_id: &Uid,
) -> Result<ItemFullText, String> {
  let (item, item_id, title, field_label, data_dir, encryption_key) = {
    let db = db.lock().await;
    let placement = db
      .item
      .get(item_id)
      .ok()
      .filter(|item| access.can_read(&db, item))
      .ok_or("No readable item matches that link or ID.")?;
    let field_label = placement.field.as_deref().map(container_fragments::field_label).unwrap_or_default();
    let item = access.content(&db, placement).ok_or("No readable item matches that link or ID.")?;
    let user = db.user.get(&access.user_id.to_owned()).ok_or("Could not read the item.")?;
    let title = format!("{field_label}{}", container_fragments::item_label(item).replace(char::is_control, " "));
    // A work item reads as its answer, as a link reads as its target, but stays the item read: it is what was named,
    // and its answer is replaced by each run. One without an answer, never run or not relevant, has no text.
    let item_id = item.id.clone();
    let item = match item.item_type {
      ItemType::Work => super::super::work_items::work_answer(&db, item).ok_or(format!("{title} has no answer."))?,
      _ => item,
    };
    (item.clone(), item_id, title, field_label, db.item.data_dir().to_owned(), user.object_encryption_key.clone())
  };
  let unreadable = || format!("Could not read the text of {title}.");
  let no_text = || format!("{title} has no readable text to attach.");
  let mime_type = item.mime_type.as_deref().unwrap_or("");
  let (text, mime_type) = match item.item_type {
    ItemType::Note => (container_fragments::note_text(&item), "text/markdown"),
    ItemType::Rating => (format!("rating {}", item.rating.unwrap_or(0)), "text/markdown"),
    ItemType::Page | ItemType::Table | ItemType::Composite => {
      let listing = container_attachment_text(db, access, &item.id).await.map_err(|_| unreadable())?;
      // A document page or composite is its Markdown, with its tables written out, so it is not a listing.
      let is_document = item.item_type == ItemType::Composite
        || (item.item_type == ItemType::Page && item.arrange_algorithm == Some(ArrangeAlgorithm::Document));
      let text = if is_document {
        listing
      } else {
        format!(
          "This listing covers the direct contents. Files, images, nested pages and tables are listed by reference, \
          with their size; their contents are not included.\n\n{listing}"
        )
      };
      (text, "text/markdown")
    }
    ItemType::Text | ItemType::File if mime_type.starts_with("text/") => {
      if item.file_size_bytes.is_some_and(|bytes| bytes > CHAT_ATTACHMENT_MAX_BYTES as i64) {
        return Err(format!("{title} is larger than the 1 MB attachment limit."));
      }
      let bytes = if is_local_text_copy_item(&item) {
        read_or_create_local_text_copy(&data_dir, object_store, &item, &encryption_key, "text file").await
      } else {
        object::get(object_store, item.owner_id.clone(), item.id.clone(), &encryption_key).await
      }
      .map_err(|_| unreadable())?;
      (String::from_utf8(bytes).map_err(|_| no_text())?, mime_type)
    }
    ItemType::File if mime_type == "application/pdf" => {
      let text = load_pdf_markdown_artifact(&data_dir, &item.owner_id, &item.id)
        .await
        .map_err(|_| format!("Could not read the active PDF extraction for {title}. Check the extracted text."))?
        .ok_or_else(no_text)?;
      // Work inputs share this read but do not go through draft_item_attachment.
      // The PDF's file size says nothing about the size of its active Markdown.
      if text.len() > CHAT_ATTACHMENT_MAX_BYTES {
        return Err(format!(
          "The active PDF extraction for {title} exceeds the 1 MB attachment limit. Use search or read individual fragments."
        ));
      }
      (text, "text/markdown")
    }
    ItemType::Image | ItemType::Search | ItemType::Text
      if item.item_type != ItemType::Text || crate::util::mime::is_transcript_mime_type(mime_type) =>
    {
      let mut fragments = read_item_fragments(&data_dir, &item.owner_id, &item.id).await.map_err(|_| no_text())?;
      if ![
        CHAT_SOURCE_KIND,
        FragmentSourceKind::ImageContents.as_str(),
        FragmentSourceKind::ImageDocumentContents.as_str(),
      ]
      .contains(&fragments.source_kind.as_str())
      {
        return Err(no_text());
      }
      fragments.records.sort_by_key(|record| record.ordinal);
      (fragments.records.into_iter().map(|record| record.text).collect::<Vec<_>>().join("\n\n"), "text/markdown")
    }
    _ => return Err(no_text()),
  };
  if text.trim().is_empty() || text.contains('\0') {
    return Err(no_text());
  }
  Ok(ItemFullText { item_id, title, field_label, mime_type: mime_type.to_owned(), text })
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
    let text =
      if text.len() > CHAT_ATTACHMENT_MAX_BYTES { too_large_text(db, &access, item_id, &text).await } else { text };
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

/// The attachment title and text of an item, or None if the chat cannot read it.
async fn item_attachment_text(
  db: &Arc<tokio::sync::Mutex<Db>>,
  access: &Access<'_>,
  item_id: &Uid,
) -> Option<(String, String)> {
  let (title, is_container) = {
    let db = db.lock().await;
    let content = db.item.get(item_id).ok().and_then(|item| access.content(&db, item))?;
    (container_fragments::item_label(content), is_container_item_type(content.item_type))
  };
  if !is_container {
    let (heading, location, text) = item_text(db, access, item_id).await?;
    return Some((title, format!("{heading}{location}\n{}", body_or_none(&text))));
  }
  let text = match container_attachment_text(db, access, item_id).await {
    Ok(text) => text,
    Err(e) => format!("{} could not be read: {}", title, e.message()),
  };
  Some((title, text))
}

/// A container as it reads on the page: its listing, with the whole text of each note the listing cut short. Files,
/// images and nested containers stay references, with their size in the listing, as on the page, where only their
/// icon or title shows. An earlier version added each file's extracted text after the listing, while a nested
/// document page next to it was one line: what was included followed no visible rule, and a few PDFs took a page past
/// the attachment limit and the model's context. The model reads the items it needs with its tools, where the chat's
/// scope allows; attaching a page does not widen the scope, and an item can be attached on its own.
async fn container_attachment_text(
  db: &Arc<tokio::sync::Mutex<Db>>,
  access: &Access<'_>,
  item_id: &Uid,
) -> InfuResult<String> {
  let (listing, untold_item_ids) = container_fragments::whole_container(db, access, item_id).await?;
  let cut_short_notes = {
    let db = db.lock().await;
    untold_item_ids
      .into_iter()
      .filter(|id| {
        db.item
          .get(id)
          .ok()
          .and_then(|item| access.content(&db, item))
          .is_some_and(|item| item.item_type == ItemType::Note)
      })
      .collect::<Vec<_>>()
  };
  let mut parts = vec![listing];
  for untold_item_id in cut_short_notes {
    // The listing gives each item's location, so only its heading is repeated.
    if let Some((heading, _, text)) = item_text(db, access, &untold_item_id).await {
      parts.push(format!("{heading}\n{}", body_or_none(&text)));
    }
  }
  Ok(parts.join("\n\n"))
}

/// The heading, location and text of a note or data item. The text is empty for an item without any, such as an image
/// or a file whose text has not been extracted yet, and for other kinds of item.
async fn item_text(
  db: &Arc<tokio::sync::Mutex<Db>>,
  access: &Access<'_>,
  item_id: &Uid,
) -> Option<(String, String, String)> {
  let (heading, location, note_text, data_dir, pdf) = {
    let db = db.lock().await;
    let content = db.item.get(item_id).ok().and_then(|item| access.content(&db, item))?;
    let (heading, location) = container_fragments::item_heading(&db, access, content);
    if !is_data_item_type(content.item_type)
      && content.item_type != ItemType::Note
      && content.item_type != ItemType::Search
    {
      return Some((heading, location, String::new()));
    }
    let note_text = (content.item_type == ItemType::Note).then(|| container_fragments::note_text(content));
    let pdf =
      (content.mime_type.as_deref() == Some("application/pdf")).then(|| (content.owner_id.clone(), content.id.clone()));
    (heading, location, note_text, db.item.data_dir().to_owned(), pdf)
  };
  let text = match (note_text, pdf) {
    (Some(text), _) => text,
    (_, Some((owner, id))) => match load_pdf_markdown_artifact(&data_dir, &owner, &id).await {
      Ok(text) => text.unwrap_or_default(),
      Err(_) => "The active PDF extraction could not be read.".to_owned(),
    },
    _ => match read_item_fragments(&data_dir, access.user_id, item_id).await {
      Ok(mut fragments) => {
        fragments.records.sort_by_key(|record| record.ordinal);
        fragments.records.into_iter().map(|record| record.text).collect::<Vec<_>>().join("\n\n")
      }
      Err(_) => String::new(),
    },
  };
  Some((heading, location, text))
}

fn body_or_none(text: &str) -> &str {
  if text.trim().is_empty() { "(no readable text)" } else { text }
}

/// What the model gets in place of an item too large to attach: its header, and that it is to be read with the tools.
async fn too_large_text(db: &Arc<tokio::sync::Mutex<Db>>, access: &Access<'_>, item_id: &Uid, text: &str) -> String {
  let header = {
    let db = db.lock().await;
    let content = db.item.get(item_id).ok().and_then(|item| access.content(&db, item));
    content.map(|content| {
      let (heading, location) = container_fragments::item_heading(&db, access, content);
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
    let note = t.note(&home, &"x".repeat(CHAT_ATTACHMENT_MAX_BYTES + 1), RelationshipToParent::Child).await;
    let gone = new_uid();
    let attached = attachments(t, &[note.clone(), gone]).await;
    assert_eq!(attached.len(), 1);
    let text = &attached[0].text;
    assert!(text.contains(&format!("(infumap://{note}) (note)")), "{text}");
    assert!(text.contains("too large to include here") && text.contains("infumap_get_fragment"), "{text}");
    assert!(text.len() < 1_000);
  }
}

// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Complete item text for explicit attachments and work inputs.
use super::*;
use crate::ai::fragment::sources::{
  is_local_text_copy_item, load_pdf_markdown_artifact, read_or_create_local_text_copy,
};
use crate::ai::fragment::{CHAT_SOURCE_KIND, FragmentSourceKind, read_item_fragments};
use crate::storage::object;
use infusdk::item::ArrangeAlgorithm;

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
      if item.file_size_bytes.is_some_and(|bytes| bytes > ATTACHMENT_MAX_BYTES as i64) {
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
      if text.len() > ATTACHMENT_MAX_BYTES {
        return Err(format!(
          "The active PDF extraction for {title} exceeds the 1 MB attachment limit. Use search or read individual fragments."
        ));
      }
      (text, "text/markdown")
    }
    ItemType::Image | ItemType::Search => {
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

/// The attachment title and text of an item, or None if the chat cannot read it.
pub(in super::super) async fn item_attachment_text(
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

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

//! A page exported as a zip archive: a folder named after the page, holding the page as `index.md` and the original
//! bytes of each image and file it shows, beside it. An item the page shows through a link is exported as the item
//! itself. Child pages are not exported, only linked.

use futures_util::{StreamExt, stream};
use http_body_util::{BodyExt, StreamBody};
use hyper::body::Frame;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use super::item_markdown::{file_name_stem, request_origin, rewrite_item_links};
use super::workspace_tools::{Access, page_export_markdown};
use super::*;
use crate::util::mime::{extension_for_mime_type, mime_type_from_title_extension, normalized_mime_type};
use crate::util::zip::ZipWriter;
use crate::web::serve::{internal_server_error_response, not_found_response};

const INDEX_FILE_NAME: &str = "index.md";
const INDEX_MAX_BYTES: usize = 16 * 1024 * 1024;
const INDEX_TOO_LARGE: &str = "The page's Markdown would be larger than 16 MB.";
/// Objects fetched ahead of the one being sent. Each is held whole in memory, and files can be up to a few hundred MB,
/// so this stays small; it hides object store latency, which dominates for a page of photos.
const FETCHES_AHEAD: usize = 3;

struct ExportFile {
  item: Item,
  encryption_key: String,
  /// Its name in the page's folder.
  name: String,
}

/// `/files/<id>/export.zip`: the page as a zip archive, streamed as it is written, so a page of large photos is never
/// held in memory whole. The cost is that the browser cannot show how far along it is, and that a dropped connection
/// leaves a truncated file. The Markdown is rendered before anything is sent, so it describes the page as it was
/// when the export started.
pub(crate) async fn serve_page_export_file(
  db: &Arc<tokio::sync::Mutex<Db>>,
  object_store: Arc<object::ObjectStore>,
  session_user_id_maybe: &Option<String>,
  uid: &str,
  req: &Request<hyper::body::Incoming>,
) -> Response<BoxBody<Bytes, hyper::Error>> {
  let Some(user_id) = session_user_id_maybe else {
    return not_found_response();
  };
  let (folder, title, markdown, files) = {
    let db = db.lock().await;
    let access = Access { user_id, scope: None, granted: None };
    let Some(item) = db.item.get(&uid.to_owned()).ok().filter(|item| access.can_read(&db, item)) else {
      return not_found_response();
    };
    let Some(page) = access.content(&db, item).filter(|item| item.item_type == ItemType::Page) else {
      return not_found_response();
    };
    let (markdown, file_ids) = match page_export_markdown(&db, &access, page, INDEX_MAX_BYTES, INDEX_TOO_LARGE) {
      Ok(rendered) => rendered,
      Err(e) => return internal_server_error_response(&format!("Could not export page '{uid}': {e}")),
    };
    let mut taken = HashSet::from([INDEX_FILE_NAME.to_owned()]);
    let mut files = Vec::new();
    for id in file_ids {
      let Ok(item) = db.item.get(&id) else { continue };
      let Some(owner) = db.user.get(&item.owner_id) else { continue };
      let name = unique_name(export_file_name(item), &mut taken);
      files.push(ExportFile { item: item.clone(), encryption_key: owner.object_encryption_key.clone(), name });
    }
    let title = page.title.as_deref().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    (file_name_stem(&title, "untitled"), title, markdown, files)
  };

  let names: HashMap<&str, &str> = files.iter().map(|file| (file.item.id.as_str(), file.name.as_str())).collect();
  let origin = request_origin(req);
  let markdown = rewrite_item_links(&markdown, |id| match names.get(id) {
    Some(name) => relative_url(name),
    None => match &origin {
      Some(origin) => format!("{origin}/{id}"),
      None => format!("infumap://{id}"),
    },
  });
  let index = if title.is_empty() { markdown } else { format!("# {title}\n\n{markdown}") };
  debug!("Exporting page '{}' with {} files for user '{}'.", uid, files.len(), user_id);

  let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, hyper::Error>>(4);
  tokio::spawn(write_archive(tx, object_store, folder.clone(), index, files));
  Response::builder()
    .header(hyper::header::CONTENT_TYPE, "application/zip")
    .header("Content-Disposition", super::super::files::content_disposition_header(&format!("{folder}.zip"), false))
    .header("X-Content-Type-Options", "nosniff")
    .header(hyper::header::CACHE_CONTROL, "no-store")
    .body(BodyExt::boxed(StreamBody::new(ReceiverStream::new(rx))))
    .unwrap()
}

/// Writes the files, then `index.md`, then the zip's directory. `index.md` comes last so it can list any file that
/// could not be read, rather than the export failing part way through a download. Stops when the browser goes away.
async fn write_archive(
  tx: mpsc::Sender<Result<Frame<Bytes>, hyper::Error>>,
  object_store: Arc<object::ObjectStore>,
  folder: String,
  index: String,
  files: Vec<ExportFile>,
) {
  let send = |data: Vec<u8>| tx.send(Ok(Frame::data(Bytes::from(data))));
  let mut zip = ZipWriter::new();
  let mut failed = Vec::new();
  let mut fetches = stream::iter(files)
    .map(|file| {
      let object_store = object_store.clone();
      async move {
        let data =
          object::get(object_store, file.item.owner_id.clone(), file.item.id.clone(), &file.encryption_key).await;
        (file, data)
      }
    })
    .buffered(FETCHES_AHEAD);
  while let Some((file, data)) = fetches.next().await {
    let data = match data {
      Ok(data) => data,
      Err(e) => {
        warn!("Page export could not read item '{}': {}", file.item.id, e);
        failed.push(file.name);
        continue;
      }
    };
    let header = zip.add(&format!("{folder}/{}", file.name), modified(&file.item), &data);
    if send(header).await.is_err() || send(data).await.is_err() {
      debug!("Page export of '{}' stopped: the download was closed.", folder);
      return;
    }
  }
  let mut index = index;
  if !failed.is_empty() {
    index.push_str("\n\n---\n\nThese files could not be read and are not in this export:\n");
    for name in &failed {
      index.push_str(&format!("\n- {name}"));
    }
  }
  index.push('\n');
  let now = unix_now_secs_i64().unwrap_or(0);
  let header = zip.add(&format!("{folder}/{INDEX_FILE_NAME}"), now, index.as_bytes());
  let _ = send(header).await.is_ok() && send(index.into_bytes()).await.is_ok() && send(zip.finish()).await.is_ok();
}

/// When the file was made, as uploaded, so photos sort by when they were taken once extracted; or else when the item
/// last changed.
fn modified(item: &Item) -> i64 {
  item.original_creation_date.filter(|date| *date > 0).unwrap_or(item.last_modified_date)
}

/// The item's title as a file name, with the extension for its type added unless the title already ends in one
/// for that type. An untitled item is named by its type and id.
fn export_file_name(item: &Item) -> String {
  let fallback = format!("{}-{}", item.item_type.as_str(), &item.id[..8.min(item.id.len())]);
  let stem = file_name_stem(item.title.as_deref().unwrap_or(""), &fallback);
  let mime_type = item.mime_type.as_deref().map(normalized_mime_type);
  let Some(extension) = mime_type.as_deref().and_then(extension_for_mime_type) else {
    return stem;
  };
  if mime_type_from_title_extension(&stem) == mime_type { stem } else { format!("{stem}.{extension}") }
}

/// The name, or "name (2).ext" and so on when it is taken. Names are compared ignoring case, as macOS and Windows
/// file systems do, so extracting the archive cannot overwrite one file with another.
fn unique_name(name: String, taken: &mut HashSet<String>) -> String {
  if taken.insert(name.to_lowercase()) {
    return name;
  }
  let (base, extension) = match name.rsplit_once('.') {
    Some((base, extension)) if !base.is_empty() => (base, Some(extension)),
    _ => (name.as_str(), None),
  };
  (2..)
    .map(|n| match extension {
      Some(extension) => format!("{base} ({n}).{extension}"),
      None => format!("{base} ({n})"),
    })
    .find(|candidate| taken.insert(candidate.to_lowercase()))
    .unwrap()
}

/// A file name as a relative URL in a Markdown link: everything but unreserved characters percent-encoded, so spaces,
/// parentheses and a colon (which would make it read as a scheme) cannot break the link.
fn relative_url(name: &str) -> String {
  let mut url = String::with_capacity(name.len());
  for byte in name.bytes() {
    if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
      url.push(byte as char);
    } else {
      url.push_str(&format!("%{byte:02X}"));
    }
  }
  url
}

#[cfg(test)]
mod tests {
  use super::*;

  fn data_item(item_type: ItemType, title: &str, mime_type: &str) -> Item {
    let parent_id = new_uid();
    let mut item = Item::new_note(
      &parent_id,
      vec![],
      Vector { x: 0, y: 0 },
      GRID_SIZE,
      RelationshipToParent::Child,
      "",
      NoteFlags::None,
      None,
    );
    item.item_type = item_type;
    item.id = "0123456789abcdef0123456789abcdef".to_owned();
    item.title = Some(title.to_owned());
    item.mime_type = Some(mime_type.to_owned());
    item
  }

  #[test]
  fn file_names_keep_or_add_extensions() {
    assert_eq!(export_file_name(&data_item(ItemType::Image, "IMG_4410.JPG", "image/jpeg")), "IMG_4410.JPG");
    assert_eq!(export_file_name(&data_item(ItemType::Image, "photo.jpeg", "image/jpg")), "photo.jpeg");
    assert_eq!(
      export_file_name(&data_item(ItemType::Image, "Sunset at the pier", "image/jpeg")),
      "Sunset at the pier.jpg"
    );
    assert_eq!(export_file_name(&data_item(ItemType::Image, "v2.5", "image/png")), "v2.5.png");
    assert_eq!(export_file_name(&data_item(ItemType::Image, "a/b", "image/heic")), "a_b.heic");
    assert_eq!(export_file_name(&data_item(ItemType::File, "report.docx", "application/vnd.ms-word")), "report.docx");
    assert_eq!(export_file_name(&data_item(ItemType::File, "  ", "application/pdf")), "file-01234567.pdf");
  }

  #[test]
  fn names_are_unique_ignoring_case() {
    let mut taken = HashSet::from([INDEX_FILE_NAME.to_owned()]);
    assert_eq!(unique_name("a.jpg".to_owned(), &mut taken), "a.jpg");
    assert_eq!(unique_name("A.JPG".to_owned(), &mut taken), "A (2).JPG");
    assert_eq!(unique_name("a.jpg".to_owned(), &mut taken), "a (3).jpg");
    assert_eq!(unique_name("Index.md".to_owned(), &mut taken), "Index (2).md");
    assert_eq!(unique_name("notes".to_owned(), &mut taken), "notes");
    assert_eq!(unique_name("notes".to_owned(), &mut taken), "notes (2)");
    assert_eq!(unique_name(".hidden".to_owned(), &mut taken), ".hidden");
    assert_eq!(unique_name(".hidden".to_owned(), &mut taken), ".hidden (2)");
  }

  #[test]
  fn relative_urls_are_escaped() {
    assert_eq!(relative_url("Beach (2).jpg"), "Beach%20%282%29.jpg");
    assert_eq!(relative_url("a:b"), "a%3Ab");
    assert_eq!(relative_url("ü"), "%C3%BC");
  }
}

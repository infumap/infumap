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

//! An item as Markdown, for the user to view, copy or download: a document page, a composite or a table.

use hyper::header::HOST;

use super::workspace_tools::{Access, item_markdown};
use super::*;
use crate::web::serve::{full_body, internal_server_error_response, not_found_response};

/// Far more than a document needs, but the response is held in memory whole, on the server and in the browser.
const ITEM_MARKDOWN_MAX_BYTES: usize = 16 * 1024 * 1024;
const ITEM_MARKDOWN_TOO_LARGE: &str = "The Markdown would be larger than 16 MB.";

/// `/files/<id>/markdown`: the item's Markdown as text the browser shows in a tab. It is a URL rather than a command
/// so the tab can be reloaded to see changes, and so the browser's Save names the file after the item (from
/// Content-Disposition), where a page made from a blob URL would be saved under a random name.
pub(crate) async fn serve_item_markdown_file(
  db: &Arc<tokio::sync::Mutex<Db>>,
  session_user_id_maybe: &Option<String>,
  uid: &str,
  req: &Request<hyper::body::Incoming>,
) -> Response<BoxBody<Bytes, hyper::Error>> {
  let Some(user_id) = session_user_id_maybe else {
    return not_found_response();
  };
  let rendered = {
    let db = db.lock().await;
    let access = Access { user_id, scope: None, granted: None };
    let Some(item) = db.item.get(&uid.to_owned()).ok().filter(|item| access.can_read(&db, item)) else {
      return not_found_response();
    };
    let Some(item) = access.content(&db, item) else {
      return not_found_response();
    };
    let renderable = match item.item_type {
      ItemType::Page => item.arrange_algorithm == Some(ArrangeAlgorithm::Document),
      ItemType::Composite | ItemType::Table => true,
      _ => false,
    };
    if !renderable {
      return not_found_response();
    }
    let fallback = if item.item_type == ItemType::Composite { "composite" } else { "untitled" };
    item_markdown(&db, &access, item, ITEM_MARKDOWN_MAX_BYTES, ITEM_MARKDOWN_TOO_LARGE)
      .map(|markdown| (markdown_file_name(item.title.as_deref().unwrap_or(""), fallback), markdown))
  };
  let (file_name, markdown) = match rendered {
    Ok(rendered) => rendered,
    Err(e) => return internal_server_error_response(&format!("Could not render item '{uid}' as Markdown: {e}")),
  };
  debug!("Served item '{}' as Markdown for user '{}'.", uid, user_id);
  let markdown = match request_origin(req) {
    Some(origin) => with_web_links(&markdown, &origin),
    None => markdown,
  };
  // text/plain, not text/markdown: browsers offer to download text/markdown instead of showing it.
  Response::builder()
    .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
    .header("Content-Disposition", super::super::files::content_disposition_header(&file_name, true))
    .header("X-Content-Type-Options", "nosniff")
    .header(hyper::header::CACHE_CONTROL, "no-store")
    .body(full_body(markdown))
    .unwrap()
}

/// The origin the browser used to reach the server. The server does not terminate TLS, so without a proxy saying
/// otherwise the request came over http. Host is trusted as the public host because sessions already depend on it:
/// a request whose Origin does not match Host is treated as cross-origin and its session cookie ignored.
pub(super) fn request_origin(req: &Request<hyper::body::Incoming>) -> Option<String> {
  let host = req.headers().get(HOST).and_then(|v| v.to_str().ok())?;
  let scheme = req
    .headers()
    .get("x-forwarded-proto")
    .and_then(|v| v.to_str().ok())
    .and_then(|v| v.split(',').next())
    .map(|v| v.trim().to_ascii_lowercase())
    .filter(|v| v == "https" || v == "http")
    .unwrap_or_else(|| "http".to_owned());
  Some(format!("{scheme}://{host}"))
}

/// The renderer writes links to items as infumap:// links, which mean nothing outside Infumap. Outside it, the item's
/// web address opens it (after signing in). Links the user wrote in notes are written the same way and are rewritten too.
fn with_web_links(markdown: &str, origin: &str) -> String {
  rewrite_item_links(markdown, |id| format!("{origin}/{id}"))
}

/// The Markdown with each infumap://<item_id> replaced by `target(id)`. Other infumap:// text is left alone.
pub(super) fn rewrite_item_links(markdown: &str, mut target: impl FnMut(&str) -> String) -> String {
  const PREFIX: &str = "infumap://";
  let mut out = String::with_capacity(markdown.len());
  let mut rest = markdown;
  while let Some(pos) = rest.find(PREFIX) {
    out.push_str(&rest[..pos]);
    let after = &rest[pos + PREFIX.len()..];
    let id_len = after.bytes().take_while(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()).count();
    let next_is_word = after.as_bytes().get(32).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    if id_len >= 32 && !next_is_word {
      out.push_str(&target(&after[..32]));
      rest = &after[32..];
    } else {
      out.push_str(PREFIX);
      rest = after;
    }
  }
  out.push_str(rest);
  out
}

/// A file name for the title: characters file systems refuse become "_", and runs of whitespace one space. The title
/// is the file name, not a heading in the file, because a .md file opened in Infumap takes its title from its name.
pub(super) fn markdown_file_name(title: &str, fallback: &str) -> String {
  format!("{}.md", file_name_stem(title, fallback))
}

/// The title as a file name, without an extension added: characters file systems refuse become "_", runs of
/// whitespace one space, and it is cut to 120 characters.
pub(super) fn file_name_stem(title: &str, fallback: &str) -> String {
  let refused = |c: char| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control();
  let replaced: String = title.chars().map(|c| if refused(c) { '_' } else { c }).collect();
  let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
  let name: String = collapsed.chars().take(120).collect();
  let name = name.trim();
  if name.is_empty() { fallback.to_owned() } else { name.to_owned() }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn rewrites_item_links_only() {
    let id = "0123456789abcdef0123456789abcdef";
    let md = format!("[a](infumap://{id}) infumap://{id}x infumap://nope");
    assert_eq!(
      with_web_links(&md, "https://example.org"),
      format!("[a](https://example.org/{id}) infumap://{id}x infumap://nope")
    );
  }

  #[test]
  fn file_names() {
    assert_eq!(markdown_file_name("  a/b:   c ", "untitled"), "a_b_ c.md");
    assert_eq!(markdown_file_name("   ", "composite"), "composite.md");
  }
}

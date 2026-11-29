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

//! An item as Markdown, for the user to copy or download: a document page, a composite or a table.

use super::chat::{Access, item_markdown};
use super::*;

/// Far more than a document needs, but the response is held in memory whole, on the server and in the browser.
const ITEM_MARKDOWN_MAX_BYTES: usize = 16 * 1024 * 1024;
const ITEM_MARKDOWN_TOO_LARGE: &str = "The Markdown would be larger than 16 MB.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GetItemMarkdownRequest {
  item_id: Uid,
}

#[derive(Serialize)]
struct GetItemMarkdownResponse {
  title: String,
  markdown: String,
}

pub(super) async fn handle_get_item_markdown(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = session_maybe.as_ref().ok_or("Session is required to get an item as Markdown.")?;
  let response = get_item_markdown_json(&*db.lock().await, &session.user_id, json_data)?;
  debug!("Executed 'get-item-markdown' command for user '{}'.", session.user_id);
  Ok(Some(response))
}

fn get_item_markdown_json(db: &Db, user_id: &Uid, json_data: &str) -> InfuResult<String> {
  let request: GetItemMarkdownRequest =
    serde_json::from_str(json_data).map_err(|e| format!("could not parse json_data {json_data}: {e}"))?;
  let access = Access { user_id, scope: None };
  let item = db
    .item
    .get(&request.item_id)
    .ok()
    .filter(|item| access.can_read(db, item))
    .and_then(|item| access.content(db, item))
    .ok_or("Item was not found.")?;
  let markdown = item_markdown(db, &access, item, ITEM_MARKDOWN_MAX_BYTES, ITEM_MARKDOWN_TOO_LARGE)?;
  let response = GetItemMarkdownResponse { title: item.title.clone().unwrap_or_default(), markdown };
  Ok(serde_json::to_string(&response)?)
}

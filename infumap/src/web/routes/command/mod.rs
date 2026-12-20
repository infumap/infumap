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

use async_recursion::async_recursion;
use base64::{Engine as _, engine::general_purpose};
use bytes::Bytes;
use config::Config;
use http_body_util::combinators::BoxBody;
use hyper::{Request, Response};
use infusdk::item::{
  ArrangeAlgorithm, CompositeFlags, Item, ItemType, NoteFlags, PAGE_DISABLE_LINE_ITEM_EXPAND_FLAG,
  PAGE_HIDE_DOCUMENT_TITLE_FLAG, PAGE_TABLE_FLAG_PAIRS, PermissionFlags, PinnedTo, RelationshipToParent,
  SavedPageSettings, SavedTableSettings, TableColumn, embedded_table_size_from_page, holds_children_item_type,
  is_attachments_item_type, is_composite_item, is_container_item_type, is_data_item_type, is_flags_item_type,
  is_image_item, is_link_item, is_page_item, is_permission_flags_item_type, is_positionable_type, is_table_item,
  page_width_from_table,
};
use infusdk::util::geometry::{Dimensions, GRID_SIZE, Vector};
use infusdk::util::infu::InfuResult;
use infusdk::util::json;
use infusdk::util::time::unix_now_secs_i64;
use infusdk::util::time::unix_now_secs_u64;
use infusdk::util::uid::{EMPTY_UID, Uid, is_empty_uid, is_uid, new_uid};
use infusdk::web::WebApiJsonSerializable;
use log::{debug, error, info, warn};
use once_cell::sync::Lazy;
use prometheus::{IntCounterVec, opts};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::str;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::MutexGuard;

use super::link_titles;
use crate::ai::document_pipeline::{
  dequeue_document_fragment_item_if_active, enqueue_document_fragment_item_if_active, is_document_fragment_item,
};
use crate::ai::fragment::{ITEM_TITLE_SOURCE_KIND, delete_item_fragment_artifacts, is_markdown_document_source_kind};
use crate::ai::fragment_indexing::enqueue_item_search_index_removal;
use crate::ai::geo::delete_item_geo_artifacts;
use crate::ai::image_pipeline::{
  dequeue_image_background_pipeline_item_if_active, enqueue_image_background_pipeline_item_if_active,
};
use crate::ai::image_tagging::{delete_item_image_tag_dir, should_tag_image_item};
use crate::ai::lexical_index::{
  FragmentLexicalHit, MatchedWords, index_word, natural_text_word_count, open_user_document_fragment_lexical_index,
  open_user_item_title_lexical_index, user_document_fragment_lexical_index_exists,
  user_item_title_lexical_index_exists,
};
use crate::ai::metrics::{METRIC_SEARCH_BACKEND_DURATION_SECONDS, METRIC_SEARCH_BACKEND_FAILURES_TOTAL};
use crate::ai::search_status::{
  SearchStatusPageKind, SearchStatusView, search_attention_page_id, search_processing_page_id, search_status_link_id,
  search_status_page_id, search_status_page_kind_for_route_id,
};
use crate::ai::text_extraction::{delete_item_text_dir, dequeue_pdf_item_if_active, enqueue_pdf_item_if_active};
use crate::ai::title_indexing::enqueue_item_title_index_update;
use crate::storage::cache as storage_cache;
use crate::storage::db::Db;
use crate::storage::db::container_sync::{ContainerSyncDelta, ContainerSyncLookup, ContainerSyncVersion};
use crate::storage::db::session::Session;
use crate::storage::db::user::ROOT_USER_NAME;
use crate::storage::object;
use crate::util::image::{IMAGE_PROCESSING_SEMAPHORE, prepare_image};
use crate::util::mime::{detect_mime_type, mime_type_from_title_extension};
use crate::util::ordering::{new_ordering, new_ordering_after, new_ordering_at_end};
use crate::web::routes::{is_queries_subpage_item, queries_subpage_name};
use crate::web::serve::{cors_response, incoming_json_with_limit, json_response};
use crate::web::session::get_and_validate_session;
use std::collections::{HashMap, HashSet};

mod backlinks;
mod chat;
mod collections;
mod field_rename;
mod item_markdown;
mod item_ops;
mod link_targets;
mod model_activity;
mod page_export;
mod prompts;
mod query_profiles;
mod scope;
mod search;
mod skills;
mod work_items;

pub use chat::{
  remove_orphan_chat_transcripts, serve_chat_cancel_route, serve_chat_models_route, serve_chat_resume_route,
  serve_chat_stream_route, serve_chat_title_route, serve_chat_tool_approval_route, serve_chat_tool_route,
};
pub(crate) use chat::{serve_live_chat_file, serve_live_chat_json_file, web_download_url_from_config};
pub(crate) use item_markdown::serve_item_markdown_file;
pub use item_ops::add_item_for_user;
pub(crate) use page_export::serve_page_export_file;
#[cfg(test)]
pub(super) use scope::test_db::TestDb;
pub(crate) use work_items::{serve_work_run, start_work_item_runner, work_item_concurrency};

// Uploads are sent as base64 inside JSON. 256 MiB request limit supports roughly
// 190+ MiB raw files while remaining bounded.
const COMMAND_REQUEST_MAX_BYTES: usize = 256 * 1024 * 1024;
const SEARCH_STATUS_PAGE_BACKGROUND_COLOR_INDEX: i64 = 7;
const SEARCH_STATUS_CONTAINER_VERSION_MULTIPLIER: u64 = 1_000_000_000;
/// Deliberate trade-off: during large backlogs a search status page lists only
/// this many items (its title gives the full count). Listing every item made
/// the page megabytes large and it was resent whenever an item finished; the
/// progress log gives the full picture.
const SEARCH_STATUS_PAGE_MAX_LINKS: usize = 200;

pub static METRIC_COMMAND_REQUESTS_TOTAL: Lazy<IntCounterVec> = Lazy::new(|| {
  IntCounterVec::new(
    opts!("command_requests_total", "Total number of times a command has been called (by command name)."),
    &["name"],
  )
  .expect("Could not create METRIC_COMMAND_REQUESTS_TOTAL")
});

pub static METRIC_COMMAND_FAILURES_TOTAL: Lazy<IntCounterVec> = Lazy::new(|| {
  IntCounterVec::new(
    opts!("command_failures_total", "Total number of times a command has been called and failed (by command name)."),
    &["name"],
  )
  .expect("Could not create METRIC_COMMAND_FAILURES_TOTAL")
});

#[derive(Deserialize, Serialize)]
pub struct CommandRequest {
  #[serde(default)]
  pub version: u64,
  pub command: String,
  #[serde(rename = "jsonData")]
  pub json_data: String,
  #[serde(rename = "base64Data")]
  pub base64_data: Option<String>,
}

const REASON_SERVER: &str = "server";
const REASON_CLIENT: &str = "client";
const REASON_AUTH: &str = "auth";
const REASON_NOT_FOUND: &str = "not-found";

#[derive(Deserialize, Serialize, Debug)]
pub struct CommandResponse {
  pub success: bool,
  #[serde(rename = "failReason")]
  pub fail_reason: Option<String>,
  #[serde(rename = "jsonData")]
  pub json_data: Option<String>,
}

enum CommandErrorKind {
  Auth,
  Client,
  NotFound,
  Server,
}

fn classify_command_error(e: &infusdk::util::infu::InfuError) -> CommandErrorKind {
  let msg = e.message();
  // "Session is required" is the error for a command sent without a valid session, e.g. after it expired. The web
  // client relies on this to check whether the session has ended.
  if msg.contains("Not authorized") || msg.contains("Session is required") || msg.contains("session is required") {
    CommandErrorKind::Auth
  } else if msg.contains("Invalid link URL") {
    CommandErrorKind::Client
  } else if msg.contains("is missing")
    || msg.contains("does not exist")
    || msg.contains("not found")
    || msg.contains("Unknown item")
  {
    // "Unknown item" is the error for an item that has been deleted. The web client relies on this to
    // tell an item that no longer exists apart from a failure that might not recur.
    CommandErrorKind::NotFound
  } else {
    CommandErrorKind::Server
  }
}

pub async fn serve_command_route(
  db: &Arc<tokio::sync::Mutex<Db>>,
  object_store: &Arc<object::ObjectStore>,
  image_cache: Arc<std::sync::Mutex<storage_cache::ImageCache>>,
  request: Request<hyper::body::Incoming>,
) -> Response<BoxBody<Bytes, hyper::Error>> {
  if request.method() == "OPTIONS" {
    debug!("Serving OPTIONS request, assuming CORS query.");
    return cors_response();
  }

  let session_maybe = get_and_validate_session(&request, db).await;

  let body_started = Instant::now();
  let request: CommandRequest = match incoming_json_with_limit(request, COMMAND_REQUEST_MAX_BYTES).await {
    Ok(r) => r,
    Err(e) => {
      error!("An error occurred parsing command payload for user: {}", e);
      METRIC_COMMAND_REQUESTS_TOTAL.with_label_values(&["unknown"]).inc();
      METRIC_COMMAND_FAILURES_TOTAL.with_label_values(&["unknown"]).inc();
      return json_response(&CommandResponse {
        success: false,
        fail_reason: Some(REASON_CLIENT.to_owned()),
        json_data: None,
      });
    }
  };

  // An old tab may hold queued item snapshots whose unbound columns
  // and unnamed values mean something different. Reject before dispatch.
  if request.version != crate::ai::write_contract::VERSION {
    return json_response(&CommandResponse {
      success: false,
      fail_reason: Some("Reload Infumap. The command envelope requires \"version\":2.".to_owned()),
      json_data: None,
    });
  }
  if request.command == "add-item" {
    if let Some(base64_data) = &request.base64_data {
      info!(
        "Upload request body received for user '{}' ({} base64 bytes) in {} ms",
        session_maybe.as_ref().map_or("sessionless", |session| session.user_id.as_str()),
        base64_data.len(),
        body_started.elapsed().as_millis()
      );
    }
  }

  if let Some(session) = &session_maybe {
    debug!("Received '{}' command from user '{}'.", request.command, session.user_id);
  } else {
    debug!("Received '{}' command from sessionless user.", request.command);
  }

  let response_data_maybe = match request.command.as_str() {
    "get-items" => handle_get_items(db, &request.json_data, &session_maybe).await,
    "get-attachments" => item_ops::handle_get_attachments(db, &request.json_data, &session_maybe).await,
    "add-item" => {
      item_ops::handle_add_item(db, object_store.clone(), &request.json_data, &request.base64_data, &session_maybe)
        .await
    }
    "add-link-note" => {
      item_ops::handle_add_link_note(db, object_store.clone(), &request.json_data, &session_maybe).await
    }
    "update-item" => item_ops::handle_update_item(db, &request.json_data, &session_maybe).await,
    "convert-page-table" => item_ops::handle_convert_page_table(db, &request.json_data, &session_maybe).await,
    "convert-page-composite" => item_ops::handle_convert_page_composite(db, &request.json_data, &session_maybe).await,
    "delete-item" => {
      item_ops::handle_delete_item(db, object_store.clone(), image_cache, &request.json_data, &session_maybe).await
    }
    "sync-containers" => handle_sync_containers(db, &request.json_data, &session_maybe).await,
    "link-target-trash" => link_targets::handle_link_target_trash(db, &request.json_data, &session_maybe).await,
    "search" => search::handle_search(db, &request.json_data, &session_maybe).await,
    "list-collections" => scope::handle_list_collections(db, &request.json_data, &session_maybe).await,
    "collection-coverage" => scope::handle_collection_coverage(db, &request.json_data, &session_maybe).await,
    "collection-add" => collections::handle_collection_add(db, &request.json_data, &session_maybe).await,
    "collection-remove" => collections::handle_collection_remove(db, &request.json_data, &session_maybe).await,
    "list-prompts" => prompts::handle_list_prompts(db, &session_maybe).await,
    "list-skills" => skills::handle_list_skills(db, &session_maybe).await,
    "describe-scope-items" => scope::handle_describe_scope_items(db, &request.json_data, &session_maybe).await,
    "query-profiles" => query_profiles::handle_query_profiles(db, &request.json_data, &session_maybe).await,
    "chat-topics" => chat::handle_chat_topics(db, &request.json_data, &session_maybe).await,
    "delete-chat-turns" => chat::handle_delete_chat_turns(db, &request.json_data, &session_maybe).await,
    "load-chat" => chat::handle_load_chat(db, &request.json_data, &session_maybe).await,
    "prepare-chat-item-attachment" => {
      chat::handle_prepare_chat_item_attachment(db, object_store.clone(), &request.json_data, &session_maybe).await
    }
    "load-chat-attachment" => chat::handle_load_chat_attachment(db, &request.json_data, &session_maybe).await,
    "ensure-query-entry" => {
      chat::handle_ensure_query_entry(db, object_store.clone(), &request.json_data, &session_maybe).await
    }
    "rename-table-field" => field_rename::handle(db, &request.json_data, &session_maybe).await,
    "get-backlinks" => backlinks::handle_get_backlinks(db, &request.json_data, &session_maybe).await,
    "link-target-candidates" => {
      link_targets::handle_link_target_candidates(db, &request.json_data, &session_maybe).await
    }
    "empty-trash" => item_ops::handle_empty_trash(db, object_store.clone(), image_cache, &session_maybe).await,
    "reprocess-item" => item_ops::handle_reprocess_item(db, &request.json_data, &session_maybe).await,
    "start-pdf-reconstruction"
    | "pdf-reconstruction-status"
    | "pause-pdf-reconstruction"
    | "resume-pdf-reconstruction"
    | "cancel-pdf-reconstruction"
    | "retry-pdf-reconstruction" => {
      crate::ai::text_extraction::reconstruction::command(
        &request.command,
        &request.json_data,
        session_maybe.as_ref().map(|s| s.user_id.as_str()),
      )
      .await
    }
    "work-item-info" => {
      work_items::handle_work_item_info(db, object_store.clone(), &request.json_data, &session_maybe).await
    }
    "detach-work-item-result" => {
      work_items::handle_detach_work_item_result(db, &request.json_data, &session_maybe).await
    }
    "detach-work-items" => work_items::handle_detach_work_items(db, &request.json_data, &session_maybe).await,
    "detach-recipe" => work_items::handle_detach_recipe(db, &request.json_data, &session_maybe).await,
    "remap-column-inputs" => Err("Reload Infumap. Saved column selectors require manual repair.".into()),
    "apply-recipe" => work_items::handle_apply_recipe(db, &request.json_data, &session_maybe).await,
    "fill-like" => work_items::handle_fill_like(db, &request.json_data, &session_maybe).await,
    "run-work-items" => match work_items::runner() {
      Ok(runner) => work_items::handle_run_work_items(db, &runner, &request.json_data, &session_maybe).await,
      Err(e) => Err(e),
    },
    "cancel-work-items" => match work_items::runner() {
      Ok(runner) => work_items::handle_cancel_work_items(db, &runner, &request.json_data, &session_maybe).await,
      Err(e) => Err(e),
    },
    _ => {
      if let Some(session) = &session_maybe {
        warn!("Unknown command '{}' issued by user '{}', session '{}'", request.command, session.user_id, session.id);
      } else {
        warn!("Unknown command '{}' issued by anonymous user", request.command);
      }
      METRIC_COMMAND_REQUESTS_TOTAL.with_label_values(&["invalid"]).inc();
      METRIC_COMMAND_FAILURES_TOTAL.with_label_values(&["invalid"]).inc();
      return json_response(&CommandResponse {
        success: false,
        fail_reason: Some(REASON_CLIENT.to_owned()),
        json_data: None,
      });
    }
  };

  let response_data = match response_data_maybe {
    Ok(r) => r,
    Err(e) => {
      // The catch-all "server" response also covers ordinary validation failures.
      // A failed database log write needs operator attention.
      let level = if e.is_log_write_failure() { log::Level::Error } else { log::Level::Warn };
      if let Some(session) = &session_maybe {
        log::log!(
          level,
          "An error occurred servicing a '{}' command for user '{}': {}.",
          request.command,
          session.user_id,
          e
        );
      } else {
        log::log!(level, "An error occurred servicing a '{}' command for sessionless user: {}.", request.command, e);
      }
      METRIC_COMMAND_REQUESTS_TOTAL.with_label_values(&[&request.command]).inc();
      METRIC_COMMAND_FAILURES_TOTAL.with_label_values(&[&request.command]).inc();
      // Only return the fixed repair diagnostics. Other internal errors
      // can contain private data and still use the normal classification.
      if (e.message().starts_with("workInputs[") || e.message().starts_with("workAnswer.columns"))
        && e.message().contains("needs repair.")
      {
        return json_response(&CommandResponse {
          success: false,
          fail_reason: Some(e.message().to_owned()),
          json_data: None,
        });
      }
      let fail_reason = match classify_command_error(&e) {
        CommandErrorKind::Auth => REASON_AUTH,
        CommandErrorKind::Client => REASON_CLIENT,
        CommandErrorKind::NotFound => REASON_NOT_FOUND,
        CommandErrorKind::Server => REASON_SERVER,
      };
      return json_response(&CommandResponse {
        success: false,
        fail_reason: Some(fail_reason.to_owned()),
        json_data: None,
      });
    }
  };

  METRIC_COMMAND_REQUESTS_TOTAL.with_label_values(&[&request.command]).inc();
  let r = CommandResponse { success: true, fail_reason: None, json_data: response_data };

  debug!("Successfully processed a '{}' command.", request.command);
  json_response(&r)
}

#[derive(Debug, PartialEq)]
pub enum GetItemsMode {
  ItemAndAttachmentsOnly,
  ItemAttachmentsChildrenAndTheirAttachments,
  ChildrenAndTheirAttachmentsOnly,
}

impl GetItemsMode {
  pub fn as_str(&self) -> &'static str {
    match self {
      GetItemsMode::ChildrenAndTheirAttachmentsOnly => "children-and-their-attachments-only",
      GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments => "item-attachments-children-and-their-attachments",
      GetItemsMode::ItemAndAttachmentsOnly => "item-and-attachments-only",
    }
  }

  pub fn from_str(s: &str) -> InfuResult<GetItemsMode> {
    match s {
      "children-and-their-attachments-only" => Ok(GetItemsMode::ChildrenAndTheirAttachmentsOnly),
      "item-attachments-children-and-their-attachments" => Ok(GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments),
      "item-and-attachments-only" => Ok(GetItemsMode::ItemAndAttachmentsOnly),
      other => Err(format!("Invalid GetItemsMode value: '{}'.", other).into()),
    }
  }
}

#[derive(Deserialize, Serialize)]
pub struct GetItemsRequest {
  pub id: String,
  pub mode: String,
}

/**
 * Access is authorized if and only if:
 * 1.  the session user owns the item.
 * 2.  the item is a page that is marked as public.
 * 3.  the item is in a page that is marked as public.
 * 4.  the item is in a table or composite child page in a page that is marked as public.
 * 5.  the item is an attachment of a page that is marked as public.
 * 6.  the item is an attachment of an item in a page that is marked as public.
 * 7.  the item is an attachment of an item in a table or composite in a page that is marked as public.
 * 8.  the item is in a composite in a table in a page that is marked as public.
 * 9.  the item is in a composite that is an attachment of a page that is marked as public.
 * 10. the item is in a composite that is an attachment of an item in a page that is marked as public.
 * 11. the item is in a composite that is an attachment of an item in a table or composite in a page that is marked as public.
 * 12. TODO (LOW): attachments of items in a composite.
 *
 * Note that whether or not a link item is authorized has no bearing on whether the
 * corresponding linked-to item is authorized - the authorization is based on the linked
 * to item, and it's tree parent(s) as above.
 */
pub fn authorize_item(
  db: &MutexGuard<'_, Db>,
  item: &Item,
  session_user_id_maybe: &Option<String>,
  recursion_level: i32,
) -> InfuResult<()> {
  if recursion_level > 1 {
    return Err(format!("Not authorized to access item '{}' - recursion level too deep.", item.id).into());
  }

  // any item owned by the session user.
  if let Some(session_user_id) = session_user_id_maybe {
    if &item.owner_id == session_user_id {
      return Ok(());
    }
  }

  // any page that is public
  if is_page_item(item) {
    match item.permission_flags {
      Some(flags) => {
        if flags == PermissionFlags::Public as i64 {
          return Ok(());
        }
      }
      // Should never occur.
      None => return Err(format!("Page item '{}' has no permissions flag property.", item.id).into()),
    }
  }

  // any item that has a parent page that is public
  if let Some(item_parent_id) = &item.parent_id {
    match item.relationship_to_parent {
      RelationshipToParent::Child => {
        let item_parent = db.item.get(&item_parent_id)?;
        if is_composite_item(item_parent) {
          // If the item is inside a composite, then what is effectively needed is authorization of the composite.
          match authorize_item(db, item_parent, session_user_id_maybe, recursion_level + 1) {
            Ok(_) => return Ok(()),
            Err(e) => {
              return Err(format!("Not authorized to access item '{}': {}", item.id, e.to_string()).into());
            }
          }
        } else {
          item_auth_common(db, &item.id, item_parent)?;
          return Ok(());
        }
      }

      RelationshipToParent::Attachment => {
        let attachment_parent = db.item.get(&item_parent_id)?;
        if item_auth_common(db, &item.id, attachment_parent).is_ok() {
          return Ok(());
        }
        let attachment_parent_parent = match &attachment_parent.parent_id {
          Some(p) => db.item.get(&p)?,
          None => {
            return Err(
              format!("Attachment parent item '{}' has no parent - cannot authorize.", attachment_parent.id).into(),
            );
          }
        };
        if attachment_parent.relationship_to_parent == RelationshipToParent::Child
          && is_composite_item(attachment_parent_parent)
        {
          // An attachment of a composite member is visible exactly where the member is, so authorize it the same
          // way the Child branch above authorizes the member: via the composite, which must itself sit directly in
          // a public page (or a table in one).
          match authorize_item(db, attachment_parent_parent, session_user_id_maybe, recursion_level + 1) {
            Ok(_) => return Ok(()),
            Err(e) => {
              return Err(format!("Not authorized to access item '{}': {}", item.id, e.to_string()).into());
            }
          }
        }
        item_auth_common(db, &attachment_parent.id, attachment_parent_parent)?;
        return Ok(());
      }

      RelationshipToParent::NoParent => {
        // Should never occur.
        return Err(format!("Item '{}' has no parent relationship, could not authorize.", item.id).into());
      }
    }
  }

  return Err(format!("Not authorized to access item '{}'.", item.id).into());
}

fn item_auth_common(db: &MutexGuard<'_, Db>, item_id: &Uid, item_parent: &Item) -> InfuResult<()> {
  if is_page_item(item_parent) {
    let page_item = item_parent;
    match page_item.permission_flags {
      Some(flags) => {
        if flags == PermissionFlags::Public as i64 {
          return Ok(());
        }
        return Err(format!("Not authorized to access parent page '{}' of item '{}'.", page_item.id, item_id).into());
      }
      // Should never occur.
      None => return Err(format!("Page item '{}' does not have a permissions flag property.", item_id).into()),
    }
  } else if is_table_item(item_parent) {
    let parent_parent_id = match &item_parent.parent_id {
      Some(parent_parent_id) => parent_parent_id,
      // Should never occur.
      None => return Err(format!("Expecting table '{}' to have a parent defined.", item_parent.id).into()),
    };
    let parent_parent = db.item.get(&parent_parent_id)?;
    if is_page_item(parent_parent) {
      match parent_parent.permission_flags {
        Some(flags) => {
          if flags == PermissionFlags::Public as i64 {
            return Ok(());
          }
          return Err(
            format!(
              "Not authorized to access parent page '{}' of table '{}' that contains item '{}'.",
              parent_parent.id, item_parent.id, item_id
            )
            .into(),
          );
        }
        // Should never occur.
        None => return Err(format!("Page item '{}' has no permissions flag property.", item_id).into()),
      }
    } else {
      return Err(
        format!("Expecting parent '{}' of table '{}' to be a page.", parent_parent_id, parent_parent_id).into(),
      );
    }
  } else {
    return Err(format!("Item '{}' has unexpected parent type.", item_id).into());
  }
}

fn sync_container<'a>(
  db: &'a MutexGuard<'_, Db>,
  id: &Uid,
  session_user_id_maybe: &Option<String>,
) -> Option<&'a Item> {
  let item = db.item.get(id).ok()?;
  if !holds_children_item_type(item.item_type) {
    return None;
  }
  authorize_item(db, item, session_user_id_maybe, 0).ok()?;
  // A private page can still be listed on a public parent. Check access as for
  // a child before serving either a snapshot or a cached delta.
  if session_user_id_maybe.as_ref() != Some(&item.owner_id) {
    if is_composite_item(item) {
      authorize_item(db, item, session_user_id_maybe, 1).ok()?;
    } else {
      item_auth_common(db, id, item).ok()?;
    }
  }
  Some(item)
}

fn get_children_authorized<'a>(
  db: &'a MutexGuard<'_, Db>,
  id: &Uid,
  session_user_id_maybe: &Option<String>,
) -> InfuResult<Vec<&'a Item>> {
  let children = db.item.get_children(id)?;
  for child in &children {
    // TODO (LOW): redundant, but doesn't hurt..
    authorize_item(db, child, session_user_id_maybe, 0)
      .map_err(|_| format!("Not authorized to access item '{}'.", id))?;
  }
  Ok(children)
}

fn get_attachments_authorized<'a>(
  db: &'a MutexGuard<'_, Db>,
  id: &Uid,
  session_user_id_maybe: &Option<String>,
) -> InfuResult<Vec<&'a Item>> {
  let attachments = db.item.get_attachments(id)?;
  for attachment in &attachments {
    // TODO (LOW): redundant, but doesn't hurt..
    authorize_item(db, attachment, session_user_id_maybe, 0)
      .map_err(|_| format!("Not authorized to access item '{}'.", id))?;
  }
  Ok(attachments)
}

#[derive(Deserialize, Serialize, Clone)]
pub struct ContainerSyncAckContainer {
  pub id: Uid,
  pub epoch: u64,
  pub version: u64,
}

#[derive(Deserialize, Serialize, Clone)]
pub struct ContainerSyncAck {
  pub containers: Vec<ContainerSyncAckContainer>,
  #[serde(rename = "trashRevision")]
  pub trash_revision: Uid,
}

#[derive(Deserialize, Serialize)]
pub struct SyncContainersSubscription {
  pub id: Uid,
  #[serde(rename = "knownEpoch")]
  pub known_epoch: Option<u64>,
  #[serde(rename = "knownVersion")]
  pub known_version: Option<u64>,
  #[serde(rename = "knownItemType")]
  pub known_item_type: Option<String>,
  #[serde(rename = "knownLastModifiedDate")]
  pub known_last_modified_date: Option<i64>,
}

#[derive(Deserialize, Serialize)]
pub struct SyncContainersRequest {
  pub subscriptions: Vec<SyncContainersSubscription>,
}

#[derive(Deserialize, Serialize, Clone)]
pub struct SyncContainerSnapshot {
  pub children: Vec<serde_json::Map<String, serde_json::Value>>,
  pub attachments: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize, Serialize, Clone)]
pub struct SyncContainerUpdate {
  pub id: Uid,
  pub epoch: u64,
  pub version: u64,
  pub strategy: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub item: Option<serde_json::Map<String, serde_json::Value>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub children: Option<Vec<serde_json::Map<String, serde_json::Value>>>,
  #[serde(rename = "childDeletes", skip_serializing_if = "Option::is_none")]
  pub child_deletes: Option<Vec<Uid>>,
  #[serde(rename = "attachmentUpserts", skip_serializing_if = "Option::is_none")]
  pub attachment_upserts: Option<serde_json::Map<String, serde_json::Value>>,
  #[serde(rename = "attachmentDeletes", skip_serializing_if = "Option::is_none")]
  pub attachment_deletes: Option<serde_json::Map<String, serde_json::Value>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub snapshot: Option<SyncContainerSnapshot>,
}

#[derive(Deserialize, Serialize)]
pub struct SyncContainersResponse {
  pub updates: Vec<SyncContainerUpdate>,
  #[serde(rename = "trashRevision", skip_serializing_if = "Option::is_none")]
  pub trash_revision: Option<Uid>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub unavailable: Vec<Uid>,
}

fn item_to_api_json_map(item: &Item) -> InfuResult<serde_json::Map<String, serde_json::Value>> {
  item.to_api_json().map_err(|e| format!("Error occurred converting item '{}' to API JSON: {}", item.id, e).into())
}

fn readonly_item_capabilities_json() -> Value {
  let mut capabilities = serde_json::Map::new();
  capabilities.insert(String::from("edit"), Value::Bool(false));
  capabilities.insert(String::from("move"), Value::Bool(false));
  capabilities.insert(String::from("resize"), Value::Bool(false));
  Value::Object(capabilities)
}

fn non_movable_item_capabilities_json() -> Value {
  let mut capabilities = serde_json::Map::new();
  capabilities.insert(String::from("move"), Value::Bool(false));
  capabilities.insert(String::from("resize"), Value::Bool(false));
  Value::Object(capabilities)
}

fn non_resizable_item_capabilities_json() -> Value {
  let mut capabilities = serde_json::Map::new();
  capabilities.insert(String::from("resize"), Value::Bool(false));
  Value::Object(capabilities)
}

fn queries_page_query_item_position_gr() -> Vector<i64> {
  Vector { x: 9 * GRID_SIZE, y: GRID_SIZE }
}

fn queries_page_query_item_width_gr() -> i64 {
  6 * GRID_SIZE
}

fn is_queries_page_item(db: &MutexGuard<'_, Db>, item: &Item) -> bool {
  item.item_type == ItemType::Page && db.user.get(&item.owner_id).is_some_and(|user| user.queries_page_id == item.id)
}

fn is_queries_page_child(db: &MutexGuard<'_, Db>, item: &Item) -> bool {
  item.relationship_to_parent == RelationshipToParent::Child
    && item
      .parent_id
      .as_ref()
      .is_some_and(|parent_id| db.user.get(&item.owner_id).is_some_and(|user| &user.queries_page_id == parent_id))
}

fn is_queries_page_query_item(db: &MutexGuard<'_, Db>, item: &Item) -> bool {
  item.item_type == ItemType::Search
    && item.relationship_to_parent == RelationshipToParent::Child
    && item
      .parent_id
      .as_ref()
      .is_some_and(|parent_id| db.user.get(&item.owner_id).is_some_and(|user| &user.queries_page_id == parent_id))
}

fn is_unpinned(item: &Item) -> bool {
  item.pinned_to != Some(PinnedTo::Top)
}

fn is_in_trash(db: &MutexGuard<'_, Db>, item: &Item) -> bool {
  item.relationship_to_parent == RelationshipToParent::Child
    && item
      .parent_id
      .as_ref()
      .is_some_and(|parent_id| db.user.get(&item.owner_id).is_some_and(|user| &user.trash_page_id == parent_id))
}

/// An earlier chat in the Queries page moved into the trash, which is how a chat is deleted. The current (pinned) chat
/// stays where it is.
fn is_chat_moved_to_trash(db: &MutexGuard<'_, Db>, old_item: &Item, new_item: &Item) -> bool {
  is_queries_page_query_item(db, old_item)
    && is_unpinned(old_item)
    && is_unpinned(new_item)
    && is_in_trash(db, new_item)
}

/// A query item in the trash moved back to the Queries page, as an earlier chat.
fn is_chat_restored_from_trash(db: &MutexGuard<'_, Db>, old_item: &Item, new_item: &Item) -> bool {
  old_item.item_type == ItemType::Search
    && is_in_trash(db, old_item)
    && is_queries_page_query_item(db, new_item)
    && is_unpinned(new_item)
}

/// A query item leaving the trash for anywhere but the Queries page, where its chat could not be reached.
fn is_query_item_moved_from_trash_elsewhere(db: &MutexGuard<'_, Db>, old_item: &Item, new_item: &Item) -> bool {
  old_item.item_type == ItemType::Search
    && is_in_trash(db, old_item)
    && !is_in_trash(db, new_item)
    && !is_queries_page_query_item(db, new_item)
}

fn item_spatial_position_matches(item: &Item, position_gr: &Vector<i64>) -> bool {
  item.spatial_position_gr.as_ref().is_some_and(|item_position_gr| item_position_gr == position_gr)
}

fn item_move_fields_changed_to_disallowed_layout(old_item: &Item, new_item: &Item) -> bool {
  old_item.parent_id != new_item.parent_id
    || old_item.relationship_to_parent != new_item.relationship_to_parent
    || old_item.ordering != new_item.ordering
    || (old_item.spatial_position_gr != new_item.spatial_position_gr
      && !item_spatial_position_matches(new_item, &queries_page_query_item_position_gr()))
}

fn item_resize_fields_changed_to_disallowed_layout(old_item: &Item, new_item: &Item) -> bool {
  old_item.spatial_width_gr != new_item.spatial_width_gr
    && new_item.spatial_width_gr != Some(queries_page_query_item_width_gr())
}

fn queries_page_arrange_algorithm_allowed(item: &Item) -> bool {
  item.arrange_algorithm.as_ref() == Some(&ArrangeAlgorithm::List)
}

/// Protects a system page's placement even during a server update.
fn queries_subpage_update_disallowed(old_item: &Item, new_item: &Item) -> bool {
  old_item.item_type != new_item.item_type
    || old_item.parent_id != new_item.parent_id
    || old_item.relationship_to_parent != new_item.relationship_to_parent
    || new_item.pinned_to != Some(PinnedTo::Bottom)
}

fn item_to_api_json_map_with_capabilities(
  db: &MutexGuard<'_, Db>,
  item: &Item,
) -> InfuResult<serde_json::Map<String, serde_json::Value>> {
  let mut item_json = item_to_api_json_map(item)?;
  insert_work_fields(db, item, &mut item_json);
  if is_queries_page_item(db, item) {
    item_json.insert(String::from("arrangeAlgorithm"), Value::String(ArrangeAlgorithm::List.as_str().to_owned()));
  }
  if is_queries_page_query_item(db, item) && is_unpinned(item) {
    // An earlier chat can be dragged, to the trash only; the update guard rejects any other move.
    item_json.insert(String::from("capabilities"), non_resizable_item_capabilities_json());
  } else if is_queries_subpage_item(item) {
    item_json.insert(
      String::from("capabilities"),
      serde_json::json!({
        "edit": false, "move": false, "resize": false, "editChildren": true,
      }),
    );
  } else if is_queries_page_query_item(db, item) {
    item_json.insert(String::from("capabilities"), non_movable_item_capabilities_json());
  }
  if is_queries_page_query_item(db, item) {
    item_json.insert(String::from("spatialPositionGr"), json::vector_to_object(&queries_page_query_item_position_gr()));
    item_json.insert(String::from("spatialWidthGr"), Value::Number(queries_page_query_item_width_gr().into()));
  }
  Ok(item_json)
}

fn virtual_search_status_item_to_api_json_map(item: &Item) -> InfuResult<serde_json::Map<String, serde_json::Value>> {
  let mut item_json = item_to_api_json_map(item)?;
  item_json.insert(String::from("capabilities"), readonly_item_capabilities_json());
  Ok(item_json)
}

/// Response-only fields of a work item, like capabilities, never stored or sent back:
/// - `workStale`: whether its answer is out of date, worked out on each send from the items it depends on, so it can't
///   go out of step with them.
/// - `workRecipeInstances`: the count of work items shown in the recipe toolbar. Sent again when an apply,
///   fill or detach changes it. Other changes, such as trashing an instance, show when it's next sent.
/// - `answer`: its answer item, which the client draws in its place. It goes wherever the work item goes (get-items,
///   container snapshots and deltas, attachments), so a page of work items is drawn with one request, not one more for
///   each work item's only child. What's inside a composite or table answer loads as any container's children do,
///   when it's drawn. A re-run that keeps the answer's id sends the work item again (its run changed), with the
///   answer's new fields, and a snapshot of the answer's children. No `answer` means none: unrun, failed before a
///   first answer, or not relevant.
fn insert_work_fields(db: &Db, item: &Item, item_json: &mut serde_json::Map<String, serde_json::Value>) {
  if item.item_type != ItemType::Work {
    return;
  }
  if work_items::is_stale(db, item) {
    item_json.insert(String::from("workStale"), Value::Bool(true));
  }
  if work_items::is_recipe(item) {
    item_json.insert(String::from("workRecipeInstances"), Value::from(work_items::instances(db, item).len()));
  }
  if let Some(answer) = work_items::work_answer(db, item) {
    match answer.to_api_json() {
      Ok(answer_json) => {
        item_json.insert(String::from("answer"), Value::Object(answer_json));
      }
      Err(e) => warn!("Work item '{}': its answer '{}' can't be sent: {}", item.id, answer.id, e),
    }
  }
}

fn attachments_to_api_json(db: &Db, items: Vec<&Item>) -> InfuResult<Vec<serde_json::Map<String, serde_json::Value>>> {
  items
    .iter()
    .map(|item| {
      let mut item_json = item.to_api_json().ok()?;
      insert_work_fields(db, item, &mut item_json);
      Some(item_json)
    })
    .collect::<Option<Vec<_>>>()
    .ok_or("Error occurred converting one or more attachment items to API JSON.".into())
}

fn build_authoritative_child_attachment_snapshot(
  db: &MutexGuard<'_, Db>,
  item_id: &Uid,
  session_user_id_maybe: &Option<String>,
  search_status_view_maybe: Option<&SearchStatusView>,
) -> InfuResult<SyncContainerSnapshot> {
  let child_items = get_children_authorized(db, item_id, session_user_id_maybe)?;
  let mut children = child_items
    .iter()
    .map(|item| item_to_api_json_map_with_capabilities(db, item))
    .collect::<InfuResult<Vec<_>>>()
    .map_err(|e| format!("Error occurred getting children for container '{}': {}", item_id, e))?;
  append_virtual_search_status_pages_to_queries_snapshot(
    db,
    item_id,
    session_user_id_maybe,
    search_status_view_maybe,
    &child_items,
    &mut children,
  )?;

  let mut attachments = serde_json::Map::new();
  for child in &child_items {
    if !is_attachments_item_type(child.item_type) {
      continue;
    }
    let child_attachments = get_attachments_authorized(db, &child.id, session_user_id_maybe)?;
    // Attachments of attachments too: the client shows them on the attachment cells of table rows. The container's
    // sync version covers them (see ItemDb::maybe_container_id_for_attachment_parent).
    for attachment in &child_attachments {
      if !is_attachments_item_type(attachment.item_type) {
        continue;
      }
      let nested_attachments =
        attachments_to_api_json(db, get_attachments_authorized(db, &attachment.id, session_user_id_maybe)?)?;
      attachments.insert(
        attachment.id.clone(),
        Value::Array(nested_attachments.into_iter().map(Value::from).collect::<Vec<_>>()),
      );
    }
    let item_attachments = attachments_to_api_json(db, child_attachments)?;
    attachments
      .insert(child.id.clone(), Value::Array(item_attachments.into_iter().map(Value::from).collect::<Vec<_>>()));
  }

  Ok(SyncContainerSnapshot { children, attachments })
}

fn append_virtual_search_status_pages_to_queries_snapshot(
  db: &MutexGuard<'_, Db>,
  item_id: &Uid,
  session_user_id_maybe: &Option<String>,
  search_status_view_maybe: Option<&SearchStatusView>,
  child_items: &[&Item],
  children: &mut Vec<serde_json::Map<String, serde_json::Value>>,
) -> InfuResult<()> {
  let Some(session_user_id) = session_user_id_maybe else {
    return Ok(());
  };
  let user = db.user.get(session_user_id).ok_or(format!("Unknown user '{}'.", session_user_id))?;
  if &user.queries_page_id != item_id {
    return Ok(());
  }

  let empty_view = SearchStatusView::empty();
  let search_status_view = search_status_view_maybe.unwrap_or(&empty_view);
  let mut ordering = new_ordering_at_end(child_items.iter().map(|item| item.ordering.clone()).collect());
  for page_kind in [SearchStatusPageKind::Attention, SearchStatusPageKind::Processing] {
    let child_count = virtual_search_status_page_child_count(db, session_user_id, page_kind, search_status_view);
    let item = virtual_search_status_page(
      session_user_id,
      page_kind,
      Some(item_id),
      ordering.clone(),
      child_count,
      search_status_view.checking,
    );
    children.push(virtual_search_status_item_to_api_json_map(&item)?);
    ordering = new_ordering_after(&ordering);
  }
  Ok(())
}

fn build_item_attachment_snapshot_authorized(
  db: &MutexGuard<'_, Db>,
  item_id: &Uid,
  session_user_id_maybe: &Option<String>,
) -> InfuResult<Vec<serde_json::Map<String, serde_json::Value>>> {
  attachments_to_api_json(db, get_attachments_authorized(db, item_id, session_user_id_maybe)?)
}

fn build_item_attachment_snapshot(
  db: &MutexGuard<'_, Db>,
  item_id: &Uid,
) -> InfuResult<Vec<serde_json::Map<String, serde_json::Value>>> {
  attachments_to_api_json(db, db.item.get_attachments(item_id)?)
}

fn build_child_upsert_delta(db: &MutexGuard<'_, Db>, child: &Item) -> InfuResult<ContainerSyncDelta> {
  let mut delta = ContainerSyncDelta::default();
  delta.add_child_upsert(item_to_api_json_map_with_capabilities(db, child)?);
  if is_attachments_item_type(child.item_type) {
    delta.set_attachment_snapshot(&child.id, build_item_attachment_snapshot(db, &child.id)?);
    add_nested_attachment_snapshot_deltas(db, &mut delta, &child.id)?;
  }
  Ok(delta)
}

/// Snapshots of the attachments of each attachment of the item with id item_id, which container snapshots include
/// (see build_authoritative_child_attachment_snapshot). An attachment can arrive with attachments of its own, e.g. when
/// moved.
fn add_nested_attachment_snapshot_deltas(
  db: &MutexGuard<'_, Db>,
  delta: &mut ContainerSyncDelta,
  item_id: &Uid,
) -> InfuResult<()> {
  for attachment in db.item.get_attachments(item_id)? {
    if is_attachments_item_type(attachment.item_type) {
      delta.set_attachment_snapshot(&attachment.id, build_item_attachment_snapshot(db, &attachment.id)?);
    }
  }
  Ok(())
}

fn maybe_container_id_for_child_item(item: &Item) -> Option<Uid> {
  if item.relationship_to_parent == RelationshipToParent::Child { item.parent_id.clone() } else { None }
}

fn validate_group_id_for_item(db: &MutexGuard<'_, Db>, item: &Item) -> InfuResult<()> {
  if item.group_id.is_none() {
    return Ok(());
  }
  if item.relationship_to_parent != RelationshipToParent::Child {
    return Err(format!("Item '{}' has a groupId, but is not a child item.", item.id).into());
  }
  let parent_id = item.parent_id.as_ref().ok_or(format!("Item '{}' has a groupId, but no parentId.", item.id))?;
  let parent_item = db.item.get(parent_id)?;
  if parent_item.item_type != ItemType::Page {
    return Err(format!("Item '{}' has a groupId, but its parent '{}' is not a page.", item.id, parent_id).into());
  }
  Ok(())
}

/// Links do not chain: a link may not target another link. Missing and remote targets are allowed.
fn validate_link_target_for_item(db: &Db, item: &Item) -> InfuResult<()> {
  if !is_link_item(item) {
    return Ok(());
  }
  let link_to = match &item.link_to {
    Some(link_to) => link_to,
    None => return Ok(()),
  };
  if link_to == &item.id || db.item.get(link_to).is_ok_and(is_link_item) {
    return Err(format!("Link '{}' cannot target link '{}'.", item.id, link_to).into());
  }
  Ok(())
}

/// Composites do not nest: the client flattens a composite dropped into another composite.
fn validate_composite_parent_for_item(db: &MutexGuard<'_, Db>, item: &Item) -> InfuResult<()> {
  if !is_composite_item(item) || item.relationship_to_parent != RelationshipToParent::Child {
    return Ok(());
  }
  let parent_id = match &item.parent_id {
    Some(parent_id) => parent_id,
    None => return Ok(()),
  };
  if is_composite_item(db.item.get(parent_id)?) {
    return Err(format!("Composite '{}' cannot be a child of composite '{}'.", item.id, parent_id).into());
  }
  Ok(())
}

/// The container whose snapshot includes the attachments of the item with id parent_id: that of a child, or of the
/// item an attachment is attached to (see build_authoritative_child_attachment_snapshot).
fn maybe_container_id_for_attachment_parent(db: &MutexGuard<'_, Db>, parent_id: &Uid) -> InfuResult<Option<Uid>> {
  let parent_item = db.item.get(parent_id)?;
  match parent_item.relationship_to_parent {
    RelationshipToParent::Child => Ok(parent_item.parent_id.clone()),
    RelationshipToParent::Attachment => {
      let Some(grandparent_item) = parent_item.parent_id.as_ref().and_then(|id| db.item.get(id).ok()) else {
        return Ok(None);
      };
      if grandparent_item.relationship_to_parent == RelationshipToParent::Child {
        Ok(grandparent_item.parent_id.clone())
      } else {
        Ok(None)
      }
    }
    _ => Ok(None),
  }
}

fn add_attachment_snapshot_delta_for_parent(
  db: &MutexGuard<'_, Db>,
  delta: &mut ContainerSyncDelta,
  parent_id: &Uid,
) -> InfuResult<()> {
  delta.set_attachment_snapshot(parent_id, build_item_attachment_snapshot(db, parent_id)?);
  if db.item.get(parent_id)?.relationship_to_parent == RelationshipToParent::Child {
    add_nested_attachment_snapshot_deltas(db, delta, parent_id)?;
  }
  Ok(())
}

fn record_container_delta(
  db: &mut MutexGuard<'_, Db>,
  user_id: &Uid,
  container_id: &Uid,
  delta: ContainerSyncDelta,
  touched_container_ids: &mut HashSet<Uid>,
) {
  if delta.is_empty() {
    return;
  }
  db.container_sync.record_delta(user_id, container_id, delta);
  touched_container_ids.insert(container_id.clone());
}

fn record_container_snapshot_required(
  db: &mut MutexGuard<'_, Db>,
  user_id: &Uid,
  container_id: &Uid,
  touched_container_ids: &mut HashSet<Uid>,
) {
  db.container_sync.record_snapshot_required(user_id, container_id);
  touched_container_ids.insert(container_id.clone());
}

fn merge_container_delta(
  deltas_by_container: &mut HashMap<Uid, ContainerSyncDelta>,
  container_id: &Uid,
  delta: ContainerSyncDelta,
) {
  if delta.is_empty() {
    return;
  }
  deltas_by_container.entry(container_id.clone()).or_default().merge(&delta);
}

fn flush_container_sync_changes(
  db: &mut MutexGuard<'_, Db>,
  user_id: &Uid,
  deltas_by_container: HashMap<Uid, ContainerSyncDelta>,
  snapshot_required_container_ids: HashSet<Uid>,
) -> Option<ContainerSyncAck> {
  let mut touched_container_ids = HashSet::new();

  for container_id in &snapshot_required_container_ids {
    record_container_snapshot_required(db, user_id, container_id, &mut touched_container_ids);
  }

  for (container_id, delta) in deltas_by_container {
    if snapshot_required_container_ids.contains(&container_id) {
      continue;
    }
    record_container_delta(db, user_id, &container_id, delta, &mut touched_container_ids);
  }

  build_sync_ack(db, user_id, &touched_container_ids)
}

fn build_sync_ack(
  db: &MutexGuard<'_, Db>,
  user_id: &Uid,
  touched_container_ids: &HashSet<Uid>,
) -> Option<ContainerSyncAck> {
  if touched_container_ids.is_empty() {
    return None;
  }

  Some(ContainerSyncAck {
    trash_revision: db.container_sync.trash_revision(user_id),
    containers: db
      .container_sync
      .versions_for_containers(user_id, touched_container_ids.iter().cloned())
      .into_iter()
      .map(|entry: ContainerSyncVersion| ContainerSyncAckContainer {
        id: entry.id,
        epoch: entry.epoch,
        version: entry.version,
      })
      .collect::<Vec<_>>(),
  })
}

fn json_with_sync_ack(
  sync_ack: Option<ContainerSyncAck>,
  item_maybe: Option<serde_json::Map<String, serde_json::Value>>,
) -> InfuResult<Option<String>> {
  let mut result = serde_json::Map::new();
  if let Some(item) = item_maybe {
    result.insert(String::from("item"), Value::from(item));
  }
  insert_sync_ack(&mut result, sync_ack)?;
  Ok(Some(serde_json::to_string(&result)?))
}

fn insert_sync_ack(
  result: &mut serde_json::Map<String, serde_json::Value>,
  sync_ack: Option<ContainerSyncAck>,
) -> InfuResult<()> {
  if let Some(sync_ack) = sync_ack {
    result.insert(String::from("syncAck"), Value::from(serde_json::to_value(sync_ack)?));
  }
  Ok(())
}

async fn handle_sync_containers(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let request: SyncContainersRequest =
    serde_json::from_str(json_data).map_err(|e| format!("could not parse json_data {json_data}: {e}"))?;

  let session_user_id_maybe = match &session_maybe {
    Some(session) => Some(session.user_id.clone()),
    None => None,
  };

  let mut virtual_search_status_subscriptions = Vec::new();
  let mut db_subscriptions = Vec::new();
  for subscription in request.subscriptions {
    if let Some(session) = session_maybe {
      if let Some(page_kind) = search_status_page_kind_for_id(&session.user_id, &subscription.id) {
        virtual_search_status_subscriptions.push((subscription, page_kind));
        continue;
      }
    }
    db_subscriptions.push(subscription);
  }

  let mut updates = Vec::new();
  let mut unavailable = Vec::new();
  let mut search_status_view_for_session = None;
  if let Some(session) = session_maybe {
    if !virtual_search_status_subscriptions.is_empty() {
      let view = SearchStatusView::for_user(&session.user_id);
      {
        let db = db.lock().await;
        for (subscription, page_kind) in virtual_search_status_subscriptions {
          if let Some(update) =
            virtual_search_status_sync_update(&db, &session.user_id, &subscription, page_kind, &view)?
          {
            updates.push(update);
          }
        }
      }
      search_status_view_for_session = Some(view);
    }
  }

  let search_status_view_for_queries_snapshot = maybe_search_status_view_for_queries_subscription(
    db,
    &db_subscriptions,
    session_maybe,
    search_status_view_for_session.as_ref(),
  )
  .await?;

  let db = &mut db.lock().await;

  for subscription in db_subscriptions {
    // A rerun can delete a subscribed answer. Its parent's update is in this same batch
    // and is what tells the client to stop displaying it. Don't reveal whether a missing
    // subscription was deleted or is outside the caller's access.
    let Some(item) = sync_container(db, &subscription.id, &session_user_id_maybe).cloned() else {
      unavailable.push(subscription.id);
      continue;
    };

    let search_status_view_for_subscription = if let Some(session_user_id) = &session_user_id_maybe {
      match db.user.get(session_user_id) {
        Some(user) if user.queries_page_id == subscription.id => search_status_view_for_queries_snapshot.as_ref(),
        _ => None,
      }
    } else {
      None
    };

    if let Some(search_status_view) = search_status_view_for_subscription {
      let epoch = db.container_sync.epoch_for_user(&item.owner_id);
      let real_version = db.container_sync.version_for_container(&item.owner_id, &subscription.id);
      let version = queries_container_sync_version(real_version, search_status_view);
      db.container_sync.mark_client_access(&item.owner_id, &subscription.id);
      if subscription.known_epoch == Some(epoch) && subscription.known_version == Some(version) {
        continue;
      }
      updates.push(SyncContainerUpdate {
        id: subscription.id.clone(),
        epoch,
        version,
        strategy: String::from("snapshot"),
        item: None,
        children: None,
        child_deletes: None,
        attachment_upserts: None,
        attachment_deletes: None,
        snapshot: Some(build_authoritative_child_attachment_snapshot(
          db,
          &subscription.id,
          &session_user_id_maybe,
          Some(search_status_view),
        )?),
      });
      continue;
    }

    // A container's own type can change without advancing its children/attachments
    // version. Send the authoritative item as well as a snapshot in that case.
    if subscription.known_item_type.is_some() || subscription.known_last_modified_date.is_some() {
      let item_json = item_to_api_json_map_with_capabilities(db, &item)?;
      let type_changed = subscription
        .known_item_type
        .as_deref()
        .is_some_and(|known| item_json.get("itemType").and_then(Value::as_str) != Some(known));
      let modified_date_changed = subscription
        .known_last_modified_date
        .is_some_and(|known| item_json.get("lastModifiedDate").and_then(Value::as_i64) != Some(known));
      if type_changed || modified_date_changed {
        let epoch = db.container_sync.epoch_for_user(&item.owner_id);
        let version = db.container_sync.version_for_container(&item.owner_id, &subscription.id);
        db.container_sync.mark_client_access(&item.owner_id, &subscription.id);
        updates.push(SyncContainerUpdate {
          id: subscription.id.clone(),
          epoch,
          version,
          strategy: String::from("snapshot"),
          item: Some(item_json),
          children: None,
          child_deletes: None,
          attachment_upserts: None,
          attachment_deletes: None,
          snapshot: Some(build_authoritative_child_attachment_snapshot(
            db,
            &subscription.id,
            &session_user_id_maybe,
            None,
          )?),
        });
        continue;
      }
    }

    match db.container_sync.sync_lookup(
      &item.owner_id,
      &subscription.id,
      subscription.known_epoch,
      subscription.known_version,
    ) {
      ContainerSyncLookup::UpToDate => {}
      ContainerSyncLookup::Delta { version, delta } => {
        let epoch = db.container_sync.epoch_for_user(&item.owner_id);
        let children = delta.child_upserts();
        let child_deletes = delta.child_deletes();
        let attachment_upserts = delta.attachment_snapshots_json();
        updates.push(SyncContainerUpdate {
          id: subscription.id,
          epoch,
          version,
          strategy: String::from("delta"),
          item: None,
          children: if children.is_empty() { None } else { Some(children) },
          child_deletes: if child_deletes.is_empty() { None } else { Some(child_deletes) },
          attachment_upserts: if attachment_upserts.is_empty() { None } else { Some(attachment_upserts) },
          attachment_deletes: None,
          snapshot: None,
        });
      }
      ContainerSyncLookup::Snapshot { version } => {
        let epoch = db.container_sync.epoch_for_user(&item.owner_id);
        updates.push(SyncContainerUpdate {
          id: subscription.id.clone(),
          epoch,
          version,
          strategy: String::from("snapshot"),
          item: None,
          children: None,
          child_deletes: None,
          attachment_upserts: None,
          attachment_deletes: None,
          snapshot: Some(build_authoritative_child_attachment_snapshot(
            db,
            &subscription.id,
            &session_user_id_maybe,
            None,
          )?),
        });
      }
    }
  }

  let trash_revision = session_user_id_maybe.as_ref().map(|id| db.container_sync.trash_revision(id));
  Ok(Some(serde_json::to_string(&SyncContainersResponse { updates, unavailable, trash_revision })?))
}

fn virtual_search_status_sync_update(
  db: &MutexGuard<'_, Db>,
  user_id: &str,
  subscription: &SyncContainersSubscription,
  page_kind: SearchStatusPageKind,
  view: &SearchStatusView,
) -> InfuResult<Option<SyncContainerUpdate>> {
  let epoch = 0;
  let version = view.sync_version();
  if subscription.known_epoch == Some(epoch) && subscription.known_version == Some(version) {
    return Ok(None);
  }

  Ok(Some(SyncContainerUpdate {
    id: subscription.id.clone(),
    epoch,
    version,
    strategy: String::from("snapshot"),
    item: None,
    children: None,
    child_deletes: None,
    attachment_upserts: None,
    attachment_deletes: None,
    snapshot: Some(SyncContainerSnapshot {
      children: virtual_search_status_page_children(db, user_id, page_kind, view)?,
      attachments: serde_json::Map::new(),
    }),
  }))
}

async fn handle_get_items(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let request: GetItemsRequest =
    serde_json::from_str(json_data).map_err(|e| format!("could not parse json_data {json_data}: {e}"))?;
  let item_id = resolve_get_items_request_item_id(db, &request.id, session_maybe).await?;
  // A group is not an item. Its id loads the page holding it, and the response names the group to highlight.
  let (item_id, group_id) = {
    let db = db.lock().await;
    match db.item.get(&item_id).is_err().then(|| db.item.group_container_id(&item_id)).flatten() {
      Some(page_id) => (page_id, Some(item_id)),
      None => (item_id, None),
    }
  };

  let session_user_id_maybe = match &session_maybe {
    Some(session) => Some(session.user_id.clone()),
    None => None,
  };

  let mode = GetItemsMode::from_str(&request.mode)?;

  if let Some(response) = maybe_handle_get_virtual_search_status_page_items(db, &item_id, &mode, session_maybe).await? {
    debug!("Executed 'get-items' command for virtual search status item '{}' (mode {:?}).", item_id, mode);
    return Ok(Some(response));
  }

  let search_status_view_for_queries_snapshot = if get_items_mode_includes_children(&mode) {
    maybe_search_status_view_for_queries_container(db, &item_id, session_maybe).await?
  } else {
    None
  };

  let mut db_guard = db.lock().await;
  let item = match db_guard.item.get(&item_id) {
    Ok(item) => {
      authorize_item(&db_guard, item, &session_user_id_maybe, 0)
        .map_err(|_| format!("Not authorized to access item '{}'.", item_id))?;
      item.clone()
    }
    Err(e) => {
      drop(db_guard);
      if let Some(response) =
        maybe_handle_get_virtual_search_status_link_items(db, &item_id, &mode, session_maybe).await?
      {
        debug!("Executed 'get-items' command for virtual search status link '{}' (mode {:?}).", item_id, mode);
        return Ok(Some(response));
      }
      return Err(e);
    }
  };
  let db = &mut db_guard;

  if matches!(
    mode,
    GetItemsMode::ChildrenAndTheirAttachmentsOnly | GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments
  ) && holds_children_item_type(item.item_type)
  {
    db.container_sync.mark_client_access(&item.owner_id, &item_id);
  }

  let mut attachments_result = serde_json::Map::new();
  let children_result;
  if mode == GetItemsMode::ChildrenAndTheirAttachmentsOnly
    || mode == GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments
  {
    let snapshot = build_authoritative_child_attachment_snapshot(
      db,
      &item_id,
      &session_user_id_maybe,
      search_status_view_for_queries_snapshot.as_ref(),
    )?;
    children_result = snapshot.children;
    attachments_result = snapshot.attachments;
  } else {
    children_result = vec![];
  }

  if mode == GetItemsMode::ItemAndAttachmentsOnly || mode == GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments {
    if is_attachments_item_type(item.item_type) {
      let item_attachments_result = build_item_attachment_snapshot_authorized(db, &item_id, &session_user_id_maybe)?;
      attachments_result.insert(
        item_id.clone(),
        Value::Array(item_attachments_result.into_iter().map(Value::from).collect::<Vec<_>>()),
      );
    }
  }

  let mut result = serde_json::Map::new();
  if mode == GetItemsMode::ItemAndAttachmentsOnly || mode == GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments {
    let item_json_map = match item_to_api_json_map_with_capabilities(db, &item) {
      Ok(r) => r,
      Err(e) => return Err(format!("Error occurred getting item {}: {}", item_id, e).into()),
    };
    result.insert(String::from("item"), Value::from(item_json_map));
    // Targets are often loaded on their own, without any ancestors on the client. Seed the badge
    // from this read so opening a page of links need not trigger a second round of lookups.
    if session_user_id_maybe.as_ref() == Some(&item.owner_id) {
      result.insert("trashRevision".into(), Value::String(db.container_sync.trash_revision(&item.owner_id)));
      result.insert("itemInTrash".into(), Value::Bool(crate::ai::search_eligibility::is_in_trash(db, &item)));
    }
  }
  result.insert(String::from("children"), Value::from(children_result));
  result.insert(String::from("attachments"), Value::from(attachments_result));
  let sync_version = match mode {
    GetItemsMode::ChildrenAndTheirAttachmentsOnly | GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments => {
      let real_version = db.container_sync.version_for_container(&item.owner_id, &item_id);
      Some(match search_status_view_for_queries_snapshot.as_ref() {
        Some(search_status_view) => queries_container_sync_version(real_version, search_status_view),
        None => real_version,
      })
    }
    GetItemsMode::ItemAndAttachmentsOnly => None,
  };
  let sync_epoch = match mode {
    GetItemsMode::ChildrenAndTheirAttachmentsOnly | GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments => {
      Some(db.container_sync.epoch_for_user(&item.owner_id))
    }
    GetItemsMode::ItemAndAttachmentsOnly => None,
  };
  result.insert(
    String::from("syncVersion"),
    match sync_version {
      Some(version) => Value::Number(version.into()),
      None => Value::Null,
    },
  );
  result.insert(
    String::from("syncEpoch"),
    match sync_epoch {
      Some(epoch) => Value::Number(epoch.into()),
      None => Value::Null,
    },
  );

  if let Some(group_id) = group_id {
    result.insert(String::from("groupId"), Value::String(group_id));
  }

  debug!("Executed 'get-items' command for item '{}' (mode {:?}).", item_id, mode);

  Ok(Some(serde_json::to_string(&result)?))
}

async fn resolve_get_items_request_item_id(
  db: &Arc<tokio::sync::Mutex<Db>>,
  request_id: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Uid> {
  if let Some(page_kind) = search_status_page_kind_for_route_id(request_id) {
    let Some(session) = session_maybe else {
      return Err(format!("Not authorized to access search status page '{}'.", request_id).into());
    };
    return Ok(search_status_page_id(&session.user_id, page_kind));
  }

  let parts = request_id.split('/').collect::<Vec<&str>>();
  if parts.len() != 1 {
    // TODO (MEDIUM): implement ids of the form: /{username}/{item_label}.
    return Err(format!("Get items request id '{}' has unexpected format.", request_id).into());
  }

  if is_uid(request_id) {
    return Ok(request_id.to_owned());
  }

  let username = if request_id.len() == 0 { ROOT_USER_NAME } else { request_id };
  match db.lock().await.user.get_by_username_case_insensitive(username) {
    Some(u) => Ok(u.home_page_id.to_owned()),
    None => Err(format!("User '{}' is unknown.", request_id).into()),
  }
}

async fn maybe_handle_get_virtual_search_status_page_items(
  db: &Arc<tokio::sync::Mutex<Db>>,
  item_id: &Uid,
  mode: &GetItemsMode,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let Some(session) = session_maybe else {
    return Ok(None);
  };
  let Some(page_kind) = search_status_page_kind_for_id(&session.user_id, item_id) else {
    return Ok(None);
  };

  let view = SearchStatusView::for_user(&session.user_id);
  let sync_version = view.sync_version();

  let db = db.lock().await;
  let parent_id_maybe = search_status_page_parent_id(&db, &session.user_id);
  let ordering = match &parent_id_maybe {
    Some(parent_id) => virtual_search_status_page_ordering(&db, parent_id, page_kind)?,
    None => new_ordering(),
  };
  let child_items = if get_items_mode_includes_children(mode) {
    virtual_search_status_page_child_items(&db, &session.user_id, page_kind, &view)?
  } else {
    Vec::new()
  };
  // The listed children are capped; the title reports the full count.
  let child_count = virtual_search_status_page_child_count(&db, &session.user_id, page_kind, &view);
  let page = virtual_search_status_page(
    &session.user_id,
    page_kind,
    parent_id_maybe.as_ref(),
    ordering,
    child_count,
    view.checking,
  );
  let children = child_items
    .into_iter()
    .map(|item| virtual_search_status_item_to_api_json_map(&item))
    .collect::<InfuResult<Vec<_>>>()?;

  let mut result = serde_json::Map::new();
  if get_items_mode_includes_item(mode) {
    result.insert(String::from("item"), Value::from(virtual_search_status_item_to_api_json_map(&page)?));
  }
  result.insert(String::from("children"), Value::from(children));
  result.insert(String::from("attachments"), Value::from(serde_json::Map::new()));
  result.insert(
    String::from("syncVersion"),
    match mode {
      GetItemsMode::ChildrenAndTheirAttachmentsOnly | GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments => {
        Value::Number(sync_version.into())
      }
      GetItemsMode::ItemAndAttachmentsOnly => Value::Null,
    },
  );
  result.insert(
    String::from("syncEpoch"),
    match mode {
      GetItemsMode::ChildrenAndTheirAttachmentsOnly | GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments => {
        Value::Number(0.into())
      }
      GetItemsMode::ItemAndAttachmentsOnly => Value::Null,
    },
  );

  Ok(Some(serde_json::to_string(&result)?))
}

async fn maybe_handle_get_virtual_search_status_link_items(
  db: &Arc<tokio::sync::Mutex<Db>>,
  item_id: &Uid,
  mode: &GetItemsMode,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let Some(session) = session_maybe else {
    return Ok(None);
  };

  let view = SearchStatusView::for_user(&session.user_id);
  let db = db.lock().await;
  let Some(link) = virtual_search_status_link_item_for_id(&db, &session.user_id, item_id, &view)? else {
    return Ok(None);
  };

  let mut result = serde_json::Map::new();
  if get_items_mode_includes_item(mode) {
    result.insert(String::from("item"), Value::from(item_to_api_json_map(&link)?));
  }
  result.insert(String::from("children"), Value::from(Vec::<serde_json::Map<String, serde_json::Value>>::new()));
  result.insert(String::from("attachments"), Value::from(serde_json::Map::new()));
  result.insert(
    String::from("syncVersion"),
    match mode {
      GetItemsMode::ChildrenAndTheirAttachmentsOnly | GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments => {
        Value::Number(0.into())
      }
      GetItemsMode::ItemAndAttachmentsOnly => Value::Null,
    },
  );
  result.insert(
    String::from("syncEpoch"),
    match mode {
      GetItemsMode::ChildrenAndTheirAttachmentsOnly | GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments => {
        Value::Number(0.into())
      }
      GetItemsMode::ItemAndAttachmentsOnly => Value::Null,
    },
  );

  Ok(Some(serde_json::to_string(&result)?))
}

async fn maybe_search_status_view_for_queries_container(
  db: &Arc<tokio::sync::Mutex<Db>>,
  item_id: &Uid,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<SearchStatusView>> {
  let Some(session) = session_maybe else {
    return Ok(None);
  };

  let db = db.lock().await;
  let user = db.user.get(&session.user_id).ok_or(format!("Unknown user '{}'.", session.user_id))?;
  if &user.queries_page_id != item_id {
    return Ok(None);
  }
  Ok(Some(SearchStatusView::for_user(&session.user_id)))
}

async fn maybe_search_status_view_for_queries_subscription(
  db: &Arc<tokio::sync::Mutex<Db>>,
  subscriptions: &[SyncContainersSubscription],
  session_maybe: &Option<Session>,
  view_maybe: Option<&SearchStatusView>,
) -> InfuResult<Option<SearchStatusView>> {
  let Some(session) = session_maybe else {
    return Ok(None);
  };

  let db = db.lock().await;
  let user = db.user.get(&session.user_id).ok_or(format!("Unknown user '{}'.", session.user_id))?;
  if !subscriptions.iter().any(|subscription| subscription.id == user.queries_page_id) {
    return Ok(None);
  }
  Ok(Some(view_maybe.cloned().unwrap_or_else(|| SearchStatusView::for_user(&session.user_id))))
}

fn queries_container_sync_version(real_version: u64, search_status_view: &SearchStatusView) -> u64 {
  search_status_view
    .sync_version()
    .saturating_mul(SEARCH_STATUS_CONTAINER_VERSION_MULTIPLIER)
    .saturating_add(real_version)
    .saturating_add(1)
}

fn get_items_mode_includes_children(mode: &GetItemsMode) -> bool {
  matches!(
    mode,
    GetItemsMode::ChildrenAndTheirAttachmentsOnly | GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments
  )
}

fn get_items_mode_includes_item(mode: &GetItemsMode) -> bool {
  matches!(mode, GetItemsMode::ItemAndAttachmentsOnly | GetItemsMode::ItemAttachmentsChildrenAndTheirAttachments)
}

fn search_status_page_kind_for_id(user_id: &str, item_id: &str) -> Option<SearchStatusPageKind> {
  if item_id == search_attention_page_id(user_id) {
    return Some(SearchStatusPageKind::Attention);
  }
  if item_id == search_processing_page_id(user_id) {
    return Some(SearchStatusPageKind::Processing);
  }
  None
}

fn search_status_page_parent_id(db: &MutexGuard<'_, Db>, user_id: &str) -> Option<Uid> {
  db.user.get(&user_id.to_owned()).map(|user| user.queries_page_id.clone())
}

fn virtual_search_status_page_ordering(
  db: &MutexGuard<'_, Db>,
  parent_id: &Uid,
  page_kind: SearchStatusPageKind,
) -> InfuResult<Vec<u8>> {
  let attention_ordering =
    new_ordering_at_end(db.item.get_children(parent_id)?.iter().map(|item| item.ordering.clone()).collect());
  Ok(match page_kind {
    SearchStatusPageKind::Attention => attention_ordering,
    SearchStatusPageKind::Processing => new_ordering_after(&attention_ordering),
  })
}

fn virtual_search_status_page(
  user_id: &str,
  page_kind: SearchStatusPageKind,
  parent_id_maybe: Option<&Uid>,
  ordering: Vec<u8>,
  child_count: usize,
  checking: bool,
) -> Item {
  let spatial_page_width_bl = 3;
  let inner_page_width_bl = 60;
  let spatial_position_gr = match page_kind {
    SearchStatusPageKind::Attention => Vector { x: 5 * GRID_SIZE, y: GRID_SIZE },
    SearchStatusPageKind::Processing => Vector { x: GRID_SIZE, y: GRID_SIZE },
  };
  let natural_aspect = 2.0;
  let title = search_status_page_title(page_kind, child_count, checking);
  let mut item = Item::new_page(
    parent_id_maybe,
    ordering,
    spatial_position_gr,
    spatial_page_width_bl * GRID_SIZE,
    if parent_id_maybe.is_some() { RelationshipToParent::Child } else { RelationshipToParent::NoParent },
    &title,
    "",
    SEARCH_STATUS_PAGE_BACKGROUND_COLOR_INDEX,
    0,
    0,
    natural_aspect,
    inner_page_width_bl * GRID_SIZE,
    ArrangeAlgorithm::Grid,
    6,
    1.5,
    36,
    7.0,
    1.0,
    vec![TableColumn { width_gr: 480, name: "Title".to_owned(), align: None }],
    1,
  );
  item.owner_id = user_id.to_owned();
  item.id = match page_kind {
    SearchStatusPageKind::Attention => search_attention_page_id(user_id),
    SearchStatusPageKind::Processing => search_processing_page_id(user_id),
  };
  item.flags = Some(item.flags.unwrap_or(0) | PAGE_DISABLE_LINE_ITEM_EXPAND_FLAG);
  if item.relationship_to_parent == RelationshipToParent::Child {
    item.pinned_to = Some(PinnedTo::Bottom);
  }
  item
}

fn search_status_page_title(page_kind: SearchStatusPageKind, child_count: usize, checking: bool) -> String {
  let mut notes = vec![child_count.to_string()];
  if child_count > SEARCH_STATUS_PAGE_MAX_LINKS {
    notes.push(format!("showing {}", SEARCH_STATUS_PAGE_MAX_LINKS));
  }
  if checking {
    notes.push("checking".to_owned());
  }
  format!("{} ({})", page_kind.title(), notes.join(", "))
}

fn virtual_search_status_page_children(
  db: &MutexGuard<'_, Db>,
  user_id: &str,
  page_kind: SearchStatusPageKind,
  view: &SearchStatusView,
) -> InfuResult<Vec<serde_json::Map<String, serde_json::Value>>> {
  virtual_search_status_page_child_items(db, user_id, page_kind, view)?
    .into_iter()
    .map(|item| virtual_search_status_item_to_api_json_map(&item))
    .collect()
}

fn virtual_search_status_page_child_count(
  db: &MutexGuard<'_, Db>,
  user_id: &str,
  page_kind: SearchStatusPageKind,
  view: &SearchStatusView,
) -> usize {
  let session_user_id_maybe = Some(user_id.to_owned());
  view
    .item_ids_for_page_kind(page_kind)
    .iter()
    .filter_map(|item_id| db.item.get(item_id).ok())
    .filter(|item| authorize_item(db, item, &session_user_id_maybe, 0).is_ok())
    .count()
}

fn virtual_search_status_link_item_for_id(
  db: &MutexGuard<'_, Db>,
  user_id: &str,
  item_id: &Uid,
  view: &SearchStatusView,
) -> InfuResult<Option<Item>> {
  for page_kind in [SearchStatusPageKind::Attention, SearchStatusPageKind::Processing] {
    if let Some(link) =
      virtual_search_status_page_child_items(db, user_id, page_kind, view)?.into_iter().find(|link| &link.id == item_id)
    {
      return Ok(Some(link));
    }
  }
  Ok(None)
}

fn virtual_search_status_page_child_items(
  db: &MutexGuard<'_, Db>,
  user_id: &str,
  page_kind: SearchStatusPageKind,
  view: &SearchStatusView,
) -> InfuResult<Vec<Item>> {
  let session_user_id_maybe = Some(user_id.to_owned());
  // Sort keys are computed once, and only the listed items are fully sorted.
  let mut keyed_items = view
    .item_ids_for_page_kind(page_kind)
    .iter()
    .filter_map(|item_id| db.item.get(item_id).ok())
    .filter(|item| authorize_item(db, item, &session_user_id_maybe, 0).is_ok())
    .map(|item| ((item.title.as_deref().unwrap_or("").to_lowercase(), item.id.clone()), item))
    .collect::<Vec<_>>();
  if keyed_items.len() > SEARCH_STATUS_PAGE_MAX_LINKS {
    keyed_items.select_nth_unstable_by(SEARCH_STATUS_PAGE_MAX_LINKS - 1, |a, b| a.0.cmp(&b.0));
    keyed_items.truncate(SEARCH_STATUS_PAGE_MAX_LINKS);
  }
  keyed_items.sort_by(|a, b| a.0.cmp(&b.0));
  let target_items = keyed_items.into_iter().map(|(_, item)| item).collect::<Vec<_>>();

  let page_id = match page_kind {
    SearchStatusPageKind::Attention => search_attention_page_id(user_id),
    SearchStatusPageKind::Processing => search_processing_page_id(user_id),
  };
  let mut ordering = new_ordering();
  let mut children = Vec::with_capacity(target_items.len());
  for target_item in target_items {
    let mut link = Item::new_link(
      &page_id,
      ordering.clone(),
      Vector { x: 0, y: 0 },
      12 * GRID_SIZE,
      4 * GRID_SIZE,
      RelationshipToParent::Child,
      &target_item.id,
    );
    link.owner_id = user_id.to_owned();
    link.id = search_status_link_id(user_id, page_kind, &target_item.id);
    children.push(link);
    ordering = new_ordering_after(&ordering);
  }
  Ok(children)
}

#[cfg(test)]
pub(crate) async fn test_pdf_db() -> (Db, Uid, Uid, impl Drop) {
  let mut t = scope::test_db::TestDb::new().await;
  let id = t
    .non_note(&t.home_id.clone(), "report.pdf", |item| {
      item.item_type = ItemType::File;
      item.mime_type = Some("application/pdf".to_owned());
      item.file_size_bytes = Some(1);
      item.original_creation_date = Some(0);
    })
    .await;
  (t.db, t.user_id, id, t.dir)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::web::routes::command::scope::test_db::TestDb;
  use crate::web::routes::{default_prompts_page, ensure_prompts_page, prompts_page_id};

  #[test]
  fn queries_subpage_placement_check_ignores_titles_but_rejects_moving_or_unpinning() {
    let owner_id = "0123456789abcdef0123456789abcdef";
    let queries_page_id = "00000000000000000000000000000001".to_owned();
    let old_item = default_prompts_page(owner_id, &queries_page_id, vec![200], 2.0);

    let mut renamed = old_item.clone();
    renamed.title = Some("My prompts".to_owned());
    assert!(!queries_subpage_update_disallowed(&old_item, &renamed));

    let mut moved = old_item.clone();
    moved.parent_id = Some("00000000000000000000000000000002".to_owned());
    assert!(queries_subpage_update_disallowed(&old_item, &moved));

    let mut unpinned = old_item.clone();
    unpinned.pinned_to = None;
    assert!(queries_subpage_update_disallowed(&old_item, &unpinned));
  }

  /// The Skills page stays pinned in Queries. A page pinned there by an earlier version, such as the Scopes page,
  /// is ordinary: it can be unpinned, moved and deleted.
  #[tokio::test]
  async fn prompts_page_stays_put_and_other_pinned_pages_in_queries_are_ordinary() {
    let mut t = TestDb::new().await;
    let user = t.db.user.get(&t.user_id).unwrap().clone();
    let prompts_id = prompts_page_id(&user.id);
    let order = |db: &Db| -> Vec<Uid> {
      let mut children = db.item.get_children(&user.queries_page_id).unwrap();
      children.sort_by(|a, b| a.ordering.cmp(&b.ordering));
      children.iter().map(|item| item.id.clone()).collect()
    };
    assert_eq!(order(&t.db).last(), Some(&prompts_id));
    t.db.item.remove(&prompts_id).await.unwrap();
    let old_scopes_id = t.page(&user.queries_page_id, "Scopes").await;
    let mut old_scopes = t.db.item.get(&old_scopes_id).unwrap().clone();
    old_scopes.pinned_to = Some(PinnedTo::Bottom);
    t.db.item.update(&old_scopes).await.unwrap();
    assert!(ensure_prompts_page(&mut t.db, &user.id).await.unwrap());
    assert!(!ensure_prompts_page(&mut t.db, &user.id).await.unwrap());
    assert_eq!(order(&t.db).last(), Some(&prompts_id), "a new prompts page goes at the end");
    let ordinary_id = t.page(&user.queries_page_id, "Ordinary").await;

    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let session = Some(Session {
      id: new_uid(),
      user_id: user.id.clone(),
      expires: 0,
      issued_at: 0,
      username: String::new(),
      successor_id: None,
      predecessor_id: None,
    });
    let prompts = db.lock().await.item.get(&prompts_id).unwrap().clone();
    let update = |item: Item| {
      let db = db.clone();
      let session = session.clone();
      async move {
        let json = serde_json::to_string(&item.to_api_json().unwrap()).unwrap();
        item_ops::handle_update_item(&db, &json, &session).await
      }
    };
    let mut moved = prompts.clone();
    moved.parent_id = Some(user.home_page_id.clone());
    assert!(update(moved).await.is_err(), "moved out of the queries page");
    let mut unpinned = prompts.clone();
    unpinned.pinned_to = None;
    assert!(update(unpinned).await.is_err(), "unpinned");
    let mut renamed = prompts.clone();
    renamed.title = Some("My prompts".to_owned());
    assert!(update(renamed).await.unwrap_err().message().contains("cannot be modified"));

    let get = |id: &Uid| {
      let db = db.clone();
      let id = id.clone();
      async move { db.lock().await.item.get(&id).unwrap().clone() }
    };
    assert_eq!(get(&prompts_id).await.title, prompts.title);
    let mut pinned = get(&ordinary_id).await;
    pinned.pinned_to = Some(PinnedTo::Top);
    assert!(update(pinned).await.is_err(), "nothing else is pinned in the queries page");
    let mut unpinned = get(&old_scopes_id).await;
    unpinned.pinned_to = None;
    update(unpinned).await.unwrap();
    let mut moved = get(&old_scopes_id).await;
    moved.parent_id = Some(user.home_page_id.clone());
    update(moved).await.unwrap();
    // Deletion is refused only for pages `queries_subpage_name` names, which no longer includes Scopes.
    assert_eq!(queries_subpage_name(&user.id, &old_scopes_id), None);
  }

  #[tokio::test]
  async fn earlier_chats_move_only_to_and_from_the_trash() {
    let mut t = TestDb::new().await;
    let user = t.db.user.get(&t.user_id).unwrap().clone();
    let query = |pinned_to: Option<PinnedTo>| {
      let mut item = Item::new_query(
        &user.queries_page_id,
        vec![],
        queries_page_query_item_position_gr(),
        queries_page_query_item_width_gr(),
        RelationshipToParent::Child,
      );
      item.pinned_to = pinned_to;
      item
    };
    let pinned_id = t.add(query(Some(PinnedTo::Top))).await;
    let earlier_id = t.add(query(None)).await;
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let session = Some(Session {
      id: new_uid(),
      user_id: user.id.clone(),
      expires: 0,
      issued_at: 0,
      username: String::new(),
      successor_id: None,
      predecessor_id: None,
    });
    let get = |id: &Uid| {
      let db = db.clone();
      let id = id.clone();
      async move { db.lock().await.item.get(&id).unwrap().clone() }
    };
    let update = |item: Item| {
      let db = db.clone();
      let session = session.clone();
      async move {
        let json = serde_json::to_string(&item.to_api_json().unwrap()).unwrap();
        item_ops::handle_update_item(&db, &json, &session).await
      }
    };
    let moved_to = |mut item: Item, parent_id: &Uid| {
      item.parent_id = Some(parent_id.clone());
      item
    };

    {
      let db = db.lock().await;
      let earlier = db.item.get(&earlier_id).unwrap();
      let capabilities = item_to_api_json_map_with_capabilities(&db, earlier).unwrap()["capabilities"].clone();
      assert_eq!(capabilities, serde_json::json!({ "resize": false }));
      let pinned = db.item.get(&pinned_id).unwrap();
      let capabilities = item_to_api_json_map_with_capabilities(&db, pinned).unwrap()["capabilities"].clone();
      assert_eq!(capabilities, serde_json::json!({ "move": false, "resize": false }));
    }

    assert!(update(moved_to(get(&pinned_id).await, &user.trash_page_id)).await.is_err(), "current chat to trash");
    assert!(update(moved_to(get(&earlier_id).await, &user.home_page_id)).await.is_err(), "earlier chat elsewhere");
    let mut attached = moved_to(get(&earlier_id).await, &user.trash_page_id);
    attached.relationship_to_parent = RelationshipToParent::Attachment;
    assert!(update(attached).await.is_err(), "earlier chat attached to trash");
    let mut reordered = get(&earlier_id).await;
    reordered.ordering = vec![1];
    assert!(update(reordered).await.is_err(), "earlier chat reordered");

    update(moved_to(get(&earlier_id).await, &user.trash_page_id)).await.unwrap();
    assert_eq!(get(&earlier_id).await.parent_id.as_ref(), Some(&user.trash_page_id));
    assert!(update(moved_to(get(&earlier_id).await, &user.home_page_id)).await.is_err(), "trash to elsewhere");
    let mut restored_attachment = moved_to(get(&earlier_id).await, &user.queries_page_id);
    restored_attachment.relationship_to_parent = RelationshipToParent::Attachment;
    assert!(update(restored_attachment).await.is_err(), "restored as an attachment");
    let mut restored_pinned = moved_to(get(&earlier_id).await, &user.queries_page_id);
    restored_pinned.pinned_to = Some(PinnedTo::Top);
    assert!(update(restored_pinned).await.is_err(), "restored as a second current chat");
    update(moved_to(get(&earlier_id).await, &user.queries_page_id)).await.unwrap();
    assert_eq!(get(&earlier_id).await.parent_id.as_ref(), Some(&user.queries_page_id));

    let mut unpinned = get(&pinned_id).await;
    unpinned.pinned_to = None;
    assert!(update(unpinned.clone()).await.is_err(), "current chat unpinned by a client");
    let mut pinned_earlier = get(&earlier_id).await;
    pinned_earlier.pinned_to = Some(PinnedTo::Top);
    assert!(update(pinned_earlier).await.is_err(), "earlier chat pinned by a client");
    // As when the current chat is archived.
    let json = serde_json::to_string(&unpinned.to_api_json().unwrap()).unwrap();
    item_ops::update_item_for_server(&db, &json, &session).await.unwrap();
    assert_eq!(get(&pinned_id).await.pinned_to, None);
  }

  #[tokio::test]
  async fn deleted_item_errors_are_classified_as_not_found() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Page").await;
    t.db.item.remove(&page).await.unwrap();
    let e = t.db.item.get(&page).unwrap_err();
    assert!(matches!(classify_command_error(&e), CommandErrorKind::NotFound));
  }

  #[tokio::test]
  async fn attachments_of_composite_members_follow_the_composite() {
    async fn attachment_in_composite_in(t: &mut TestDb, parent: &Uid) -> (Uid, Uid) {
      let composite = t.non_note(parent, "", |item| item.item_type = ItemType::Composite).await;
      let member = t.note(&composite, "Member", RelationshipToParent::Child).await;
      let attachment = t.note(&member, "Attachment", RelationshipToParent::Attachment).await;
      (member, attachment)
    }

    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let public = t.page(&home, "Public").await;
    let mut item = t.db.item.get(&public).unwrap().clone();
    item.permission_flags = Some(PermissionFlags::Public as i64);
    t.db.item.update(&item).await.unwrap();
    let private = t.page(&public, "Private").await;
    let (public_member, public_attachment) = attachment_in_composite_in(&mut t, &public).await;
    let (private_member, private_attachment) = attachment_in_composite_in(&mut t, &private).await;

    let TestDb { db, user_id, dir: _dir, .. } = t;
    let db = tokio::sync::Mutex::new(db);
    let db = db.lock().await;
    let readable = |id: &Uid, session_user_id: &Option<String>| {
      authorize_item(&db, db.item.get(id).unwrap(), session_user_id, 0).is_ok()
    };
    assert!(readable(&public_member, &None));
    assert!(readable(&public_attachment, &None));
    // A private page inside a public one is a boundary: its contents, and their attachments, stay private.
    assert!(!readable(&private_member, &None));
    assert!(!readable(&private_attachment, &None));
    assert!(readable(&private_attachment, &Some(user_id)));
  }

  #[tokio::test]
  async fn links_cannot_target_links() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Page").await;
    let link_to_page = t.link(&home, &page).await;

    let validate = |t: &TestDb, link_to: &str| {
      let mut link = t.db.item.get(&link_to_page).unwrap().clone();
      link.link_to = Some(link_to.to_owned());
      validate_link_target_for_item(&t.db, &link)
    };
    assert!(validate(&t, &page).is_ok());
    assert!(validate(&t, &link_to_page).is_err(), "link to a link");
    let mut self_link = t.db.item.get(&link_to_page).unwrap().clone();
    self_link.id = new_uid();
    self_link.link_to = Some(self_link.id.clone());
    assert!(validate_link_target_for_item(&t.db, &self_link).is_err(), "link to itself, not yet added");
    assert!(validate(&t, &new_uid()).is_ok(), "missing target");
    assert!(validate(&t, "https://example.com/0123456789abcdef0123456789abcdef").is_ok(), "remote target");

    let not_a_link = t.db.item.get(&page).unwrap().clone();
    assert!(validate_link_target_for_item(&t.db, &not_a_link).is_ok());
  }
}

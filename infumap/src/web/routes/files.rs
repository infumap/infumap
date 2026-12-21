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

use bytes::Bytes;
use config::Config;
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use http_body_util::combinators::BoxBody;
use hyper::{Request, Response};
use image::imageops::FilterType;
use infusdk::item::{Item, ItemType};
use infusdk::util::geometry::Dimensions;
use infusdk::util::infu::InfuResult;
use infusdk::util::time::unix_now_secs_i64;
use infusdk::util::uid::is_uid;
use log::{debug, warn};
use once_cell::sync::Lazy;
use prometheus::{IntCounterVec, opts};
use serde::Deserialize;
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use tokio::fs;
use tokio::sync::{Mutex, Semaphore};
use tokio::task::spawn_blocking;

use crate::ai::artifact_paths::{item_geo_content_path, item_text_content_path, item_text_manifest_path};
use crate::ai::fragment::sources::{is_local_text_copy_item, read_or_create_local_text_copy};
use crate::ai::image_tagging::is_supported_image_tagging_mime_type;
use crate::ai::search_processing::SearchContentKind;
use crate::ai::search_processing_activity::{Phase, item_activity, user_summary};
use crate::ai::text_extraction::{PdfVersion, read_pdf_text, reconstruction};
use crate::config::{
  CONFIG_BROWSER_CACHE_MAX_AGE_SECONDS, CONFIG_MAX_SCALE_IMAGE_DOWN_PERCENT, CONFIG_MAX_SCALE_IMAGE_UP_PERCENT,
};
use crate::storage::cache as storage_cache;
use crate::storage::cache::{ImageCacheKey, ImageSize};
use crate::storage::db::Db;
use crate::storage::object;
use crate::util::image::{IMAGE_PROCESSING_SEMAPHORE, decode_image, encode_image_jpeg};
use crate::util::mime::{SVG_MIME_TYPE, is_transcript_mime_type, requires_jpeg_rendition};
use crate::web::serve::{
  cors_response, forbidden_response, full_body, internal_server_error_response, not_found_response,
};
use crate::web::session::get_and_validate_session;

use super::command::authorize_item;

pub static METRIC_CACHED_IMAGE_REQUESTS_TOTAL: Lazy<IntCounterVec> = Lazy::new(|| {
  IntCounterVec::new(opts!("cached_image_requests_total", "Total number of images served from cache."), &["name"])
    .expect("Could not create METRIC_CACHED_IMAGE_REQUESTS_TOTAL.")
});

const LABEL_HIT_APPROX: &'static str = "hit_approx";
const LABEL_HIT_EXACT: &'static str = "hit_exact";
const LABEL_HIT_ORIG: &'static str = "hit_orig";
const LABEL_MISS_ORIG: &'static str = "miss_orig";
const LABEL_MISS_CREATE: &'static str = "miss";
const LABEL_MISS_DERIVED: &'static str = "miss_derived";
const LABEL_MISS_SHARED: &'static str = "miss_shared";
const LABEL_PARTIAL: &'static str = "partial";
const LABEL_PENDING: &'static str = "pending";
const LABEL_FULL: &'static str = "full";
const LABEL_FAILED: &'static str = "failed";
/// Request header: the client does not want to wait for the requested rendition of an image to be generated. If it is
/// not cached, the response is a smaller cached rendition (marked with PARTIAL_IMAGE_HEADER_NAME) if there is one, else
/// 202 (pending). Generation is not started: a request without this header (which waits) does that. This lets the client
/// get everything that is fast to serve before waiting on anything slow, and means nothing is generated for images the
/// client stops wanting before it makes that request (e.g. on navigating away from a page).
pub const DEFER_IMAGE_HEADER_NAME: &str = "x-infumap-image-defer";
/// Response header marking a response as a smaller rendition of an image than requested. See partial_image_response.
pub const PARTIAL_IMAGE_HEADER_NAME: &str = "x-infumap-partial-image";

/// Bounds the number of image jobs (object store fetch + resize) in progress, and hence the memory used by original
/// images held at once. Jobs beyond this queue in the order they were started.
static IMAGE_JOB_SEMAPHORE: Lazy<Arc<Semaphore>> = Lazy::new(|| Arc::new(Semaphore::new(4)));

/// Request header: the priority of generating the image, if it needs generating. "high"
/// for an image wanted ahead of everything else (a popped up image), "popup" for images within a popped up page.
/// Otherwise normal. Prioritized jobs do not queue behind normal ones (each priority has its own job semaphore), or for
/// the image processing semaphore.
pub const IMAGE_PRIORITY_HEADER_NAME: &str = "x-infumap-image-priority";
static HIGH_PRIORITY_IMAGE_JOB_SEMAPHORE: Lazy<Arc<Semaphore>> = Lazy::new(|| Arc::new(Semaphore::new(2)));
static POPUP_PRIORITY_IMAGE_JOB_SEMAPHORE: Lazy<Arc<Semaphore>> = Lazy::new(|| Arc::new(Semaphore::new(2)));

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ImageJobPriority {
  High,
  Popup,
  Normal,
}

fn image_job_priority(req: &Request<hyper::body::Incoming>) -> ImageJobPriority {
  match req.headers().get(IMAGE_PRIORITY_HEADER_NAME).map(|v| v.as_bytes()) {
    Some(b"high") => ImageJobPriority::High,
    Some(b"popup") => ImageJobPriority::Popup,
    _ => ImageJobPriority::Normal,
  }
}
const TEXT_NOT_AVAILABLE_MESSAGE: &str = "[text not available]";
const FRAGMENTS_NOT_AVAILABLE_MESSAGE: &str = "[fragments not available]";
const GEO_INFO_NOT_AVAILABLE_MESSAGE: &str = "[geo info not available]";

// 90 => very high-quality with significant reduction in file size.
// 80 => almost no loss of quality.
// 75 and below => starting to see significant loss in quality.
// TODO (LOW): Make this configurable.
const JPEG_QUALITY: u8 = 80;
const FRAGMENT_VIEW_RULE: &str = "-----------------";

#[derive(Deserialize)]
struct ItemTextManifest {
  status: String,
  content_mime_type: String,
}

fn is_safe_inline_mime(mime_type: &str) -> bool {
  let mime_type = mime_type.to_ascii_lowercase();
  if mime_type == SVG_MIME_TYPE {
    return false;
  }
  if mime_type.starts_with("image/") {
    return true;
  }
  matches!(
    mime_type.as_str(),
    "application/pdf"
      | "application/json"
      | "text/plain"
      | "text/markdown"
      | "text/csv"
      | "audio/mpeg"
      | "audio/mp4"
      | "audio/ogg"
      | "audio/wav"
      | "audio/webm"
      | "video/mp4"
      | "video/ogg"
      | "video/webm"
  )
}

fn response_filename(uid: &str, title_maybe: Option<&str>) -> String {
  match title_maybe.map(str::trim).filter(|title| !title.is_empty()) {
    Some(title) => title.to_owned(),
    None => uid.to_owned(),
  }
}

fn sanitize_ascii_filename(filename: &str) -> String {
  let sanitized: String = filename
    .chars()
    .map(|c| match c {
      'a'..='z' | 'A'..='Z' | '0'..='9' | ' ' | '.' | '-' | '_' | '(' | ')' | '[' | ']' => c,
      _ => '_',
    })
    .collect();
  let sanitized = sanitized.trim();
  if sanitized.is_empty() { "download".to_owned() } else { sanitized.to_owned() }
}

fn encode_rfc5987_value(value: &str) -> String {
  let mut encoded = String::new();
  for byte in value.as_bytes() {
    match byte {
      b'a'..=b'z'
      | b'A'..=b'Z'
      | b'0'..=b'9'
      | b'!'
      | b'#'
      | b'$'
      | b'&'
      | b'+'
      | b'-'
      | b'.'
      | b'^'
      | b'_'
      | b'`'
      | b'|'
      | b'~' => encoded.push(*byte as char),
      _ => encoded.push_str(&format!("%{:02X}", byte)),
    }
  }
  encoded
}

pub(crate) fn content_disposition_header(filename: &str, inline: bool) -> String {
  let mode = if inline { "inline" } else { "attachment" };
  let ascii_filename = sanitize_ascii_filename(filename);
  let utf8_filename = encode_rfc5987_value(filename);
  format!("{}; filename=\"{}\"; filename*=UTF-8''{}", mode, ascii_filename, utf8_filename)
}

fn response_content_headers(filename: &str, mime_type: &str) -> (String, String) {
  if is_safe_inline_mime(mime_type) {
    (mime_type.to_owned(), content_disposition_header(filename, true))
  } else {
    ("application/octet-stream".to_owned(), content_disposition_header(filename, false))
  }
}

fn response_content_headers_for_generated_item_text(filename: &str, mime_type: &str) -> (String, String) {
  let (content_type, content_disposition) = response_content_headers(filename, mime_type);
  let content_type = match mime_type {
    "text/plain" | "text/markdown" | "text/csv" if content_type == mime_type => {
      format!("{}; charset=utf-8", mime_type)
    }
    _ => content_type,
  };
  (content_type, content_disposition)
}

/// Browsers decode text served without a charset as windows-1252, which garbles UTF-8 (’ shows as â€™). The client
/// reads text files as UTF-8, so declare it for an uploaded text file that is valid UTF-8. A file in another encoding
/// is left for the browser to decode as before.
fn with_utf8_charset_if_text(content_type: String, data: &[u8]) -> String {
  match content_type.as_str() {
    "text/plain" | "text/markdown" | "text/csv" if std::str::from_utf8(data).is_ok() => {
      format!("{}; charset=utf-8", content_type)
    }
    _ => content_type,
  }
}

fn parse_resized_image_name(name: &str) -> Option<(&str, u32)> {
  let (uid, width) = name.split_once('_')?;
  if !is_uid(uid) {
    return None;
  }
  let width = width.parse::<u32>().ok()?;
  if width == 0 {
    return None;
  }
  Some((uid, width))
}

pub async fn serve_files_route(
  config: Arc<Config>,
  db: &Arc<Mutex<Db>>,
  object_store: Arc<object::ObjectStore>,
  image_cache: Arc<std::sync::Mutex<storage_cache::ImageCache>>,
  req: &Request<hyper::body::Incoming>,
) -> Response<BoxBody<Bytes, hyper::Error>> {
  if req.method() == "OPTIONS" {
    debug!("Serving OPTIONS request, assuming CORS query.");
    return cors_response();
  }

  let session_user_id_maybe = match get_and_validate_session(&req, &db).await {
    Some(s) => Some(s.user_id),
    None => None,
  };

  let name = &req.uri().path()[7..];

  // `/files/<id>/chat` is the older address of a live chat's file, kept so existing links work.
  if let Some(uid) = name.strip_suffix("/chat") {
    if !is_uid(uid) {
      return not_found_response();
    }
    super::command::serve_live_chat_file(db, &object_store, &session_user_id_maybe, &uid.to_owned()).await
  } else if let Some(uid) = name.strip_suffix("/work-run") {
    if !is_uid(uid) || req.method() != "GET" {
      return not_found_response();
    }
    super::command::serve_work_run(
      session_user_id_maybe.as_ref(),
      &uid.to_owned(),
      req.uri().query() == Some("activity"),
    )
    .await
  } else if is_query_item(db, name).await {
    // The local transcript changes as the chat runs, so serve it uncached.
    super::command::serve_live_chat_json_file(db, &object_store, &session_user_id_maybe, &name.to_owned()).await
  } else if let Some((uid, suffix)) = name.split_once("/pdf-extraction") {
    if !is_uid(uid) {
      return not_found_response();
    }
    let (data_dir, owner, in_trash, size) = {
      let db = db.lock().await;
      let Ok(item) = db.item.get(&uid.to_owned()) else { return not_found_response() };
      if authorize_item(&db, item, &session_user_id_maybe, 0).is_err() {
        return forbidden_response();
      }
      if item.mime_type.as_deref() != Some("application/pdf") {
        return not_found_response();
      }
      (
        db.item.data_dir().to_owned(),
        item.owner_id.clone(),
        crate::ai::search_eligibility::is_in_trash(&db, item),
        item.file_size_bytes,
      )
    };
    let is_owner = session_user_id_maybe.as_ref() == Some(&owner);
    let info = if suffix.is_empty() {
      reconstruction::extraction_info(&data_dir, &owner, uid, is_owner, in_trash, size).await
    } else {
      if !is_owner {
        return forbidden_response();
      }
      let Some((request, page)) = suffix.strip_prefix('/').and_then(|s| s.split_once('/')) else {
        return not_found_response();
      };
      let Ok(number) = page.parse::<usize>() else { return not_found_response() };
      if req.method() != "GET" || !is_uid(request) || page != number.to_string() {
        return not_found_response();
      }
      let Some(preview) = reconstruction::preview_page(&owner, uid, request, number).await else {
        return not_found_response();
      };
      preview
    };
    Response::builder()
      .header(hyper::header::CONTENT_TYPE, "application/json")
      .header(hyper::header::CACHE_CONTROL, "private, no-store")
      .header("X-Content-Type-Options", "nosniff")
      .body(full_body(info.to_string()))
      .unwrap()
  } else if let Some(uid) = name.strip_suffix("/text") {
    if !is_uid(uid) {
      return not_found_response();
    }
    let mut versions = req.uri().query().unwrap_or_default().split('&').filter_map(|s| s.strip_prefix("version="));
    let version = match (versions.next(), versions.next()) {
      (Some("standard"), None) => PdfVersion::Standard,
      (Some("high-quality"), None) => PdfVersion::HighQuality,
      (None | Some("active"), None) => PdfVersion::Active,
      _ => return not_found_response(),
    };
    match get_item_text(db, &session_user_id_maybe, uid, version).await {
      Ok(text_response) => text_response,
      Err(e) => {
        METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_FAILED]).inc();
        internal_server_error_response(&format!("get_item_text failed for '{}': {}", uid, e))
      }
    }
  } else if let Some(uid) = name.strip_suffix("/markdown") {
    if !is_uid(uid) {
      return not_found_response();
    }
    super::command::serve_item_markdown_file(db, &session_user_id_maybe, uid, req).await
  } else if let Some(uid) = name.strip_suffix("/export.zip") {
    if !is_uid(uid) {
      return not_found_response();
    }
    super::command::serve_page_export_file(db, object_store, &session_user_id_maybe, uid, req).await
  } else if name.contains("/fragments/") {
    let Some((uid, ordinal)) = parse_item_fragment_route(name) else {
      return not_found_response();
    };
    match get_item_fragment(db, &session_user_id_maybe, uid, ordinal).await {
      Ok(fragment_response) => fragment_response,
      Err(e) => {
        METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_FAILED]).inc();
        internal_server_error_response(&format!("get_item_fragment failed for '{}': {}", uid, e))
      }
    }
  } else if let Some(uid) = name.strip_suffix("/search-status") {
    if !is_uid(uid) {
      return not_found_response();
    }
    match get_item_search_status(db, &session_user_id_maybe, uid).await {
      Ok(status_response) => status_response,
      Err(e) => internal_server_error_response(&format!("get_item_search_status failed for '{}': {}", uid, e)),
    }
  } else if let Some(uid) = name.strip_suffix("/fragments") {
    if !is_uid(uid) {
      return not_found_response();
    }
    match get_item_fragments(db, &session_user_id_maybe, uid).await {
      Ok(fragments_response) => fragments_response,
      Err(e) => {
        METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_FAILED]).inc();
        internal_server_error_response(&format!("get_item_fragments failed for '{}': {}", uid, e))
      }
    }
  } else if name.contains("_") {
    let defer = req.headers().contains_key(DEFER_IMAGE_HEADER_NAME);
    let priority = image_job_priority(req);
    match get_cached_resized_img(config, db, object_store, image_cache, &session_user_id_maybe, name, defer, priority)
      .await
    {
      Ok(img_response) => img_response,
      Err(e) => {
        METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_FAILED]).inc();
        internal_server_error_response(&format!("get_cached_resized_img failed for '{}': {}", name, e))
      }
    }
  } else {
    match get_file(config, db, object_store, &session_user_id_maybe, name).await {
      Ok(file_response) => file_response,
      Err(e) => {
        METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_FAILED]).inc();
        internal_server_error_response(&format!("get_file failed for '{}': {}", name, e))
      }
    }
  }
}

async fn is_query_item(db: &Arc<tokio::sync::Mutex<Db>>, name: &str) -> bool {
  is_uid(name) && db.lock().await.item.get(&name.to_owned()).is_ok_and(|item| item.item_type == ItemType::Search)
}

// Older transcript objects and their cached text can contain private tool results.
// Leave the item visible for deletion, but serve neither the object nor its derived files.
fn file_item<'a>(db: &'a Db, uid: &str) -> Option<&'a Item> {
  db.item.get(&uid.to_owned()).ok().filter(|item| !item.mime_type.as_deref().is_some_and(is_transcript_mime_type))
}

async fn get_cached_resized_img(
  config: Arc<Config>,
  db: &Arc<Mutex<Db>>,
  object_store: Arc<object::ObjectStore>,
  image_cache: Arc<std::sync::Mutex<storage_cache::ImageCache>>,
  session_user_id_maybe: &Option<String>,
  name: &str,
  defer: bool,
  priority: ImageJobPriority,
) -> InfuResult<Response<BoxBody<Bytes, hyper::Error>>> {
  // TODO (MEDIUM): Consider browser side caching more in the case an image of different size than
  // that requested is returned. There would be a strategy that is better by some metric that more
  // heavily weights getting the exact requested size to the user. Such a strategy probably needs
  // to keep track of frequency of different sizes requested over time as well.

  let Some((uid, requested_width)) = parse_resized_image_name(name) else {
    return Ok(not_found_response());
  };
  let uid = uid.to_owned();

  let max_scale_image_down_percent =
    config.get_float(CONFIG_MAX_SCALE_IMAGE_DOWN_PERCENT).map_err(|e| e.to_string())?;
  let max_scale_image_up_percent = config.get_float(CONFIG_MAX_SCALE_IMAGE_UP_PERCENT).map_err(|e| e.to_string())?;

  let browser_cache_max_age_seconds =
    config.get_int(CONFIG_BROWSER_CACHE_MAX_AGE_SECONDS).map_err(|e| e.to_string())?;
  let cache_control_value = calc_cache_control(browser_cache_max_age_seconds);

  let object_encryption_key;
  let original_dimensions_px;
  let original_mime_type_string; // TODO (LOW): validation.
  let owner_id;
  let title_maybe;
  {
    let db = db.lock().await;
    let Some(item) = file_item(&db, &uid) else { return Ok(not_found_response()) };
    if let Err(e) = authorize_item(&db, item, session_user_id_maybe, 0) {
      warn!("Denied resized image request for item '{}': {}", uid, e);
      return Ok(forbidden_response());
    }
    owner_id = item.owner_id.clone();
    title_maybe = item.title.clone();

    object_encryption_key =
      db.user.get(&item.owner_id).ok_or(format!("User '{}' not found.", item.owner_id))?.object_encryption_key.clone();
    original_dimensions_px =
      item.image_size_px.as_ref().ok_or("Image item does not have image dimensions set.")?.clone();
    original_mime_type_string = item.mime_type.as_ref().ok_or("Image item does not have mime type set.")?.clone();
  }
  if original_dimensions_px.w <= 0 || original_dimensions_px.h <= 0 {
    return Err(
      format!(
        "Image item '{}' has invalid dimensions: {}x{}.",
        uid, original_dimensions_px.w, original_dimensions_px.h
      )
      .into(),
    );
  }
  let filename = response_filename(&uid, title_maybe.as_deref());

  // HEIC and CR2 originals remain downloadable, but display requests need a JPEG, even at full display size.
  let requested_width = if requires_jpeg_rendition(&original_mime_type_string) {
    requested_width.min(original_dimensions_px.w as u32)
  } else {
    requested_width
  };
  let respond_with_cached_original = original_mime_type_string == SVG_MIME_TYPE
    || (!requires_jpeg_rendition(&original_mime_type_string) && requested_width >= original_dimensions_px.w as u32);

  // The largest cached rendition too small to be the response. It can be sent as a partial response whilst the
  // requested rendition is generated.
  let mut smaller_width_maybe: Option<u32> = None;
  // The smallest cached rendition too large to be the response, and whether the original is cached. If either is,
  // the requested rendition is generated from it rather than from the original in the object store.
  let mut larger_width_maybe: Option<u32> = None;
  let mut original_is_cached = false;

  {
    if let Some(candidates) = storage_cache::keys_for_item_id(image_cache.clone(), &owner_id, &uid)? {
      let mut best_candidate_maybe = None;
      for candidate in candidates {
        match &candidate.size {
          ImageSize::Original => {
            if respond_with_cached_original {
              debug!("Responding with cached image '{}' (unmodified original).", candidate);
              let candidate_for_log = format!("{}", candidate);
              let data = match storage_cache::get(image_cache.clone(), &owner_id, candidate).await? {
                Some(data) => data,
                None => {
                  warn!("Image cache entry '{}' disappeared before it could be served.", candidate_for_log);
                  continue;
                }
              };
              METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_HIT_ORIG]).inc();
              return Ok(original_image_response(data, &filename, &original_mime_type_string, &cache_control_value));
            } else {
              // TODO (LOW): It's appropriate and more optimal to return + cache the original in other circumstances as well.
              original_is_cached = true;
              continue;
            }
          }
          ImageSize::Width(candidate_width) => {
            let candidate_width = *candidate_width;
            if respond_with_cached_original
              || (requested_width as f64 / candidate_width as f64) > (1.0 + max_scale_image_up_percent / 100.0)
            {
              // Resized renditions are always smaller than the original, so in the original case, all are too small.
              if smaller_width_maybe.map_or(true, |w| candidate_width > w) {
                smaller_width_maybe = Some(candidate_width);
              }
              continue;
            }
            if (requested_width as f64 / candidate_width as f64) < (1.0 - max_scale_image_down_percent / 100.0) {
              if larger_width_maybe.map_or(true, |w| candidate_width < w) {
                larger_width_maybe = Some(candidate_width);
              }
              continue;
            }
            best_candidate_maybe = match best_candidate_maybe {
              None => Some((candidate, candidate_width)),
              Some(current_best_candidate) => {
                let current_deviation = (current_best_candidate.1 as i32 - requested_width as i32).abs();
                let new_deviation = (candidate_width as i32 - requested_width as i32).abs();
                if new_deviation < current_deviation {
                  Some((candidate, candidate_width))
                } else {
                  Some(current_best_candidate)
                }
              }
            };
          }
        }
      }
      match best_candidate_maybe {
        Some(best_candidate) => {
          debug!("Responding with cached image '{}'.", best_candidate.0);
          let metric_label = if format!("{}_{}", best_candidate.0.item_id, best_candidate.0.size) == name {
            LABEL_HIT_EXACT
          } else {
            LABEL_HIT_APPROX
          };
          let candidate_for_log = format!("{}", best_candidate.0);
          match storage_cache::get(image_cache.clone(), &owner_id, best_candidate.0).await? {
            Some(data) => {
              METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[metric_label]).inc();
              return Ok(resized_image_response(data, &uid, &cache_control_value));
            }
            None => {
              warn!("Image cache entry '{}' disappeared before it could be served.", candidate_for_log);
            }
          };
        }
        None => {
          debug!("Cached image(s) for '{}' exist, but none are close enough to the required size.", uid);
        }
      }
    }
  }

  if defer {
    if let Some(smaller_width) = smaller_width_maybe {
      let smaller_key = ImageCacheKey { item_id: uid.clone(), size: ImageSize::Width(smaller_width) };
      if let Some(data) = storage_cache::get(image_cache.clone(), &owner_id, smaller_key).await? {
        debug!("Responding with partial image '{}_{}' for '{}'.", uid, smaller_width, name);
        METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_PARTIAL]).inc();
        return Ok(partial_image_response(data, &uid));
      }
    }
    debug!("Responding with pending for '{}'.", name);
    METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_PENDING]).inc();
    return Ok(pending_image_response());
  }

  let job_key = ImageCacheKey {
    item_id: uid.clone(),
    size: if respond_with_cached_original { ImageSize::Original } else { ImageSize::Width(requested_width) },
  }
  .to_string();
  // The smallest larger rendition is the cheapest to decode. Since it was too large to serve, it is at least
  // 1 / (1 - max_scale_image_down_percent / 100) times the requested width, so downscaling it loses little.
  let cached_source_maybe = if respond_with_cached_original {
    None
  } else if let Some(larger_width) = larger_width_maybe {
    Some(ImageSize::Width(larger_width))
  } else if original_is_cached {
    Some(ImageSize::Original)
  } else {
    None
  };
  let (job, job_was_started) = IMAGE_JOBS.get_or_start(
    job_key,
    fetch_and_cache_image(
      object_store,
      image_cache.clone(),
      owner_id.clone(),
      uid.clone(),
      object_encryption_key,
      original_dimensions_px,
      if respond_with_cached_original { None } else { Some(requested_width) },
      cached_source_maybe,
      priority,
    ),
  );
  if !job_was_started {
    METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_MISS_SHARED]).inc();
  }

  let data = job.await.map_err(|e| format!("Image job for '{}' failed: {}", name, e))?;
  if respond_with_cached_original {
    Ok(original_image_response(data, &filename, &original_mime_type_string, &cache_control_value))
  } else {
    Ok(resized_image_response(data, &uid, &cache_control_value))
  }
}

fn original_image_response<T: Into<Bytes>>(
  data: T,
  filename: &str,
  original_mime_type: &str,
  cache_control_value: &str,
) -> Response<BoxBody<Bytes, hyper::Error>> {
  if original_mime_type == SVG_MIME_TYPE {
    // Only image display requests receive SVG's real MIME type. Raw /files/<id> stays an octet-stream download.
    // img disables scripting, but this URL could also be navigated to directly, so enforce the same boundary there.
    return Response::builder()
      .header(hyper::header::CONTENT_TYPE, SVG_MIME_TYPE)
      .header("Content-Disposition", content_disposition_header(filename, false))
      .header("Content-Security-Policy", "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data:")
      .header("X-Content-Type-Options", "nosniff")
      .header(hyper::header::CACHE_CONTROL, cache_control_value)
      .body(full_body(data))
      .unwrap();
  }
  let (content_type, content_disposition) = response_content_headers(filename, original_mime_type);
  Response::builder()
    .header(hyper::header::CONTENT_TYPE, content_type)
    .header("Content-Disposition", content_disposition)
    .header("X-Content-Type-Options", "nosniff")
    .header(hyper::header::CACHE_CONTROL, cache_control_value)
    .body(full_body(data))
    .unwrap()
}

fn resized_image_response<T: Into<Bytes>>(
  data: T,
  uid: &str,
  cache_control_value: &str,
) -> Response<BoxBody<Bytes, hyper::Error>> {
  Response::builder()
    .header(hyper::header::CONTENT_TYPE, "image/jpeg")
    .header("Content-Disposition", content_disposition_header(uid, true))
    .header("X-Content-Type-Options", "nosniff")
    .header(hyper::header::CACHE_CONTROL, cache_control_value)
    .body(full_body(data))
    .unwrap()
}

/// A smaller rendition than requested, sent whilst the requested one is generated. It must not be cached by the
/// browser, since it is not what the url refers to.
fn partial_image_response(data: Vec<u8>, uid: &str) -> Response<BoxBody<Bytes, hyper::Error>> {
  Response::builder()
    .header(hyper::header::CONTENT_TYPE, "image/jpeg")
    .header("Content-Disposition", content_disposition_header(uid, true))
    .header("X-Content-Type-Options", "nosniff")
    .header(hyper::header::CACHE_CONTROL, "no-store")
    .header(PARTIAL_IMAGE_HEADER_NAME, "1")
    .body(full_body(data))
    .unwrap()
}

/// No rendition of the image is available without generating one. Not to be cached by the browser.
fn pending_image_response() -> Response<BoxBody<Bytes, hyper::Error>> {
  Response::builder()
    .status(hyper::StatusCode::ACCEPTED)
    .header(hyper::header::CACHE_CONTROL, "no-store")
    .body(full_body(Bytes::new()))
    .unwrap()
}

/// Fetches the original image from the object store, resizes it to requested_width_maybe (None => the unmodified
/// original), and inserts the result into the image cache. If cached_source_maybe is given, the resized image is
/// generated from that cached rendition instead, if it is still in the cache. See IMAGE_PRIORITY_HEADER_NAME for
/// priority.
async fn fetch_and_cache_image(
  object_store: Arc<object::ObjectStore>,
  image_cache: Arc<std::sync::Mutex<storage_cache::ImageCache>>,
  owner_id: String,
  uid: String,
  object_encryption_key: String,
  original_dimensions_px: Dimensions<i64>,
  requested_width_maybe: Option<u32>,
  cached_source_maybe: Option<ImageSize>,
  priority: ImageJobPriority,
) -> Result<Bytes, String> {
  let job_semaphore = match priority {
    ImageJobPriority::High => HIGH_PRIORITY_IMAGE_JOB_SEMAPHORE.clone(),
    ImageJobPriority::Popup => POPUP_PRIORITY_IMAGE_JOB_SEMAPHORE.clone(),
    ImageJobPriority::Normal => IMAGE_JOB_SEMAPHORE.clone(),
  };
  let _job_permit = job_semaphore.acquire_owned().await.map_err(|e| format!("Image job semaphore closed: {}", e))?;

  let (cache_key, data) = match requested_width_maybe {
    None => {
      let original_file_bytes = object::get(object_store, owner_id.clone(), uid.clone(), &object_encryption_key)
        .await
        .map_err(|e| e.to_string())?;
      METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_MISS_ORIG]).inc();
      (ImageCacheKey { item_id: uid.clone(), size: ImageSize::Original }, original_file_bytes)
    }
    Some(requested_width) => {
      let mut cached_source_bytes_maybe = None;
      if let Some(cached_source) = cached_source_maybe {
        let source_key = ImageCacheKey { item_id: uid.clone(), size: cached_source };
        let source_key_for_log = source_key.to_string();
        cached_source_bytes_maybe =
          storage_cache::get(image_cache.clone(), &owner_id, source_key).await.map_err(|e| e.to_string())?;
        match &cached_source_bytes_maybe {
          Some(_) => debug!("Generating image '{}_{}' from cached '{}'.", uid, requested_width, source_key_for_log),
          None => warn!("Image cache entry '{}' disappeared before it could be resized.", source_key_for_log),
        }
      }
      let derived = cached_source_bytes_maybe.is_some();
      let source_bytes = match cached_source_bytes_maybe {
        Some(bytes) => bytes,
        None => object::get(object_store, owner_id.clone(), uid.clone(), &object_encryption_key)
          .await
          .map_err(|e| e.to_string())?,
      };
      // The permit is moved into the blocking task so it is held until the work completes.
      let permit = if priority != ImageJobPriority::Normal {
        None
      } else {
        Some(
          IMAGE_PROCESSING_SEMAPHORE
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| format!("Image resize semaphore closed: {}", e))?,
        )
      };
      let uid_for_resize = uid.clone();
      let name = format!("{}_{}", uid, requested_width);
      let data = spawn_blocking(move || {
        let _permit = permit;
        resize_image_to_jpeg(source_bytes, &uid_for_resize, &name, original_dimensions_px, requested_width)
      })
      .await
      .map_err(|e| format!("Image resize task failed: {}", e))?
      .map_err(|e| e.to_string())?;
      let metric_label = if derived { LABEL_MISS_DERIVED } else { LABEL_MISS_CREATE };
      METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[metric_label]).inc();
      (ImageCacheKey { item_id: uid.clone(), size: ImageSize::Width(requested_width) }, data)
    }
  };

  debug!("Inserting image '{}' into cache.", cache_key);
  let cache_key_for_log = cache_key.to_string();
  // it is possible another request (e.g. from before a restart, or for an approximate size) inserted this already.
  storage_cache::put_if_not_exist(image_cache, &owner_id, cache_key, data.clone())
    .await
    .map_err(|e| format!("Failed to insert image '{}' into image cache: {}", cache_key_for_log, e.message()))?;
  Ok(Bytes::from(data))
}

type ImageJob = Shared<BoxFuture<'static, Result<Bytes, String>>>;

/// Image renditions currently being fetched / generated, keyed by cache key. Concurrent requests for the same
/// rendition share one job. Jobs run as tasks, so they complete (and their result is cached) even if no request is
/// waiting on them any more, e.g. after a client disconnect.
struct ImageJobs {
  jobs: std::sync::Mutex<HashMap<String, ImageJob>>,
}

static IMAGE_JOBS: Lazy<Arc<ImageJobs>> = Lazy::new(|| Arc::new(ImageJobs::new()));

impl ImageJobs {
  fn new() -> ImageJobs {
    ImageJobs { jobs: std::sync::Mutex::new(HashMap::new()) }
  }

  /// Returns the job in progress for key if there is one, else starts one that runs work. The bool is true if the
  /// job was started by this call.
  fn get_or_start<F>(self: &Arc<Self>, key: String, work: F) -> (ImageJob, bool)
  where
    F: Future<Output = Result<Bytes, String>> + Send + 'static,
  {
    let mut jobs = self.jobs.lock().unwrap();
    if let Some(job) = jobs.get(&key) {
      return (job.clone(), false);
    }
    // Removes the job when the task ends, including if it panics.
    struct RemoveOnDrop {
      jobs: Arc<ImageJobs>,
      key: String,
    }
    impl Drop for RemoveOnDrop {
      fn drop(&mut self) {
        self.jobs.jobs.lock().unwrap().remove(&self.key);
      }
    }
    let remove_on_drop = RemoveOnDrop { jobs: self.clone(), key: key.clone() };
    // The lock is held until the job is inserted, so the task cannot remove it before then.
    let handle = tokio::spawn(async move {
      let _remove_on_drop = remove_on_drop;
      work.await
    });
    let job =
      async move { handle.await.unwrap_or_else(|e| Err(format!("Image job task failed: {}", e))) }.boxed().shared();
    jobs.insert(key, job.clone());
    (job, true)
  }
}

/// source_bytes is either the original image or a cached (JPEG) rendition of it. Renditions are oriented and carry no
/// EXIF, so decoding them applies no further rotation.
///
/// CPU intensive - must not be called on an async worker thread.
fn resize_image_to_jpeg(
  source_bytes: Vec<u8>,
  uid: &str,
  name: &str,
  original_dimensions_px: Dimensions<i64>,
  requested_width: u32,
) -> InfuResult<Vec<u8>> {
  let mut img =
    decode_image(&source_bytes, uid).map_err(|e| format!("Could not read source image for '{}': {}", name, e))?;

  // Calculate the height for passing into the image resize method. The resize method makes the image as large as possible
  // whilst preserving the image aspect ratio. So calculate the exact height, then bump it up a bit to be 100% sure width
  // is the constraining factor in that calc.
  let aspect = original_dimensions_px.w as f64 / original_dimensions_px.h as f64;
  let requested_height = (requested_width as f64 / aspect).ceil() as u32 + 1;

  // Using Langczos3 for down scaling, as recommended by: https://crates.io/crates/resize
  img = img.resize(requested_width, requested_height, FilterType::Lanczos3);
  encode_image_jpeg(&img, JPEG_QUALITY)
    .map_err(|e| format!("Could not create cached JPEG image for '{}': {}", name, e).into())
}

async fn get_file(
  config: Arc<Config>,
  db: &Arc<Mutex<Db>>,
  object_store: Arc<object::ObjectStore>,
  session_user_id_maybe: &Option<String>,
  uid: &str,
) -> InfuResult<Response<BoxBody<Bytes, hyper::Error>>> {
  if !is_uid(uid) {
    return Ok(not_found_response());
  }

  let (item, object_encryption_key, data_dir) = {
    let db = db.lock().await;
    let Some(item) = file_item(&db, uid).cloned() else { return Ok(not_found_response()) };
    if let Err(e) = authorize_item(&db, &item, session_user_id_maybe, 0) {
      warn!("Denied file request for item '{}': {}", uid, e);
      return Ok(forbidden_response());
    }
    let object_encryption_key =
      db.user.get(&item.owner_id).ok_or(format!("User '{}' not found.", item.owner_id))?.object_encryption_key.clone();
    (item, object_encryption_key, db.item.data_dir().to_owned())
  };

  let mime_type_string = item.mime_type.as_ref().ok_or(format!("Mime type is not available for item '{}'.", uid))?;
  let filename = response_filename(uid, item.title.as_deref());

  // Text items are served from the local copy the fragment pipeline keeps of them, rather than from object storage.
  // Opening one waits on this response before its document page is arranged, and the object storage round trip was
  // a noticeable delay. Other files are cached browser side only.
  let data = if is_local_text_copy_item(&item) {
    read_or_create_local_text_copy(&data_dir, object_store, &item, &object_encryption_key, "text file").await?
  } else {
    object::get(object_store, item.owner_id, String::from(uid), &object_encryption_key).await?
  };

  let browser_cache_max_age_seconds =
    config.get_int(CONFIG_BROWSER_CACHE_MAX_AGE_SECONDS).map_err(|e| e.to_string())?;

  METRIC_CACHED_IMAGE_REQUESTS_TOTAL.with_label_values(&[LABEL_FULL]).inc();

  let (content_type, content_disposition) = response_content_headers(&filename, mime_type_string);
  let content_type = with_utf8_charset_if_text(content_type, &data);

  Ok(
    Response::builder()
      .header(hyper::header::CONTENT_TYPE, content_type)
      .header("Content-Disposition", content_disposition)
      .header("X-Content-Type-Options", "nosniff")
      .header(hyper::header::CACHE_CONTROL, calc_cache_control(browser_cache_max_age_seconds))
      .body(full_body(data))
      .unwrap(),
  )
}

async fn get_item_text(
  db: &Arc<Mutex<Db>>,
  session_user_id_maybe: &Option<String>,
  uid: &str,
  version: PdfVersion,
) -> InfuResult<Response<BoxBody<Bytes, hyper::Error>>> {
  if !is_uid(uid) {
    return Ok(not_found_response());
  }

  let (item, data_dir) = {
    let db = db.lock().await;
    let Some(item) = file_item(&db, uid).cloned() else { return Ok(not_found_response()) };
    if let Err(e) = authorize_item(&db, &item, session_user_id_maybe, 0) {
      warn!("Denied generated text request for item '{}': {}", uid, e);
      return Ok(forbidden_response());
    }
    (item, db.item.data_dir().to_owned())
  };

  if item.mime_type.as_deref() == Some("application/pdf") {
    return match read_pdf_text(&data_dir, &item.owner_id, uid, version).await? {
      Some(text) => Ok(generated_text_response(uid, text.into_bytes(), "text/markdown")),
      None => Ok(text_not_available_response()),
    };
  }
  let manifest_path = item_text_manifest_path(&data_dir, &item.owner_id, uid)?;
  let manifest_bytes = match fs::read(&manifest_path).await {
    Ok(bytes) => bytes,
    Err(_) => return Ok(text_not_available_response()),
  };
  let manifest: ItemTextManifest = match serde_json::from_slice(&manifest_bytes) {
    Ok(manifest) => manifest,
    Err(_) => return Ok(text_not_available_response()),
  };
  if manifest.status != "succeeded" {
    return Ok(text_not_available_response());
  }

  let text_path = item_text_content_path(&data_dir, &item.owner_id, uid)?;
  let text_data = match fs::read(&text_path).await {
    Ok(bytes) => bytes,
    Err(_) => return Ok(text_not_available_response()),
  };

  let (data, response_mime_type) = if manifest.content_mime_type == "application/json"
    && is_supported_image_tagging_mime_type(item.mime_type.as_deref())
  {
    let geo_data = match fs::read(item_geo_content_path(&data_dir, &item.owner_id, uid)?).await {
      Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
      Err(_) => GEO_INFO_NOT_AVAILABLE_MESSAGE.to_owned(),
    };
    (format!("{}\n\n{}", String::from_utf8_lossy(&text_data), geo_data).into_bytes(), "text/plain".to_owned())
  } else {
    (text_data, manifest.content_mime_type.clone())
  };

  Ok(generated_text_response(uid, data, &response_mime_type))
}

fn generated_text_response(uid: &str, data: Vec<u8>, mime: &str) -> Response<BoxBody<Bytes, hyper::Error>> {
  let filename = item_text_filename(uid, mime);
  let (content_type, content_disposition) = response_content_headers_for_generated_item_text(&filename, mime);
  Response::builder()
    .header(hyper::header::CONTENT_TYPE, content_type)
    .header("Content-Disposition", content_disposition)
    .header("X-Content-Type-Options", "nosniff")
    .header(hyper::header::CACHE_CONTROL, "no-cache")
    .body(full_body(data))
    .unwrap()
}

async fn get_item_fragments(
  db: &Arc<Mutex<Db>>,
  session_user_id_maybe: &Option<String>,
  uid: &str,
) -> InfuResult<Response<BoxBody<Bytes, hyper::Error>>> {
  if !is_uid(uid) {
    return Ok(not_found_response());
  }

  let (item, data_dir) = {
    let db = db.lock().await;
    let Some(item) = file_item(&db, uid).cloned() else { return Ok(not_found_response()) };
    if let Err(e) = authorize_item(&db, &item, session_user_id_maybe, 0) {
      warn!("Denied fragments request for item '{}': {}", uid, e);
      return Ok(forbidden_response());
    }
    (item, db.item.data_dir().to_owned())
  };

  let mut fragments = match crate::ai::fragment::read_item_fragments(&data_dir, &item.owner_id, uid).await {
    Ok(fragments) => fragments.records,
    Err(_) => return Ok(fragments_not_available_response()),
  };
  if fragments.is_empty() {
    return Ok(fragments_not_available_response());
  }
  fragments.sort_by_key(|f| f.ordinal);
  let fragments_text = fragments.into_iter().map(render_fragment_text).collect::<String>().into_bytes();

  let filename = item_fragments_filename(uid);
  let (content_type, content_disposition) = response_content_headers_for_generated_item_text(&filename, "text/plain");

  Ok(
    Response::builder()
      .header(hyper::header::CONTENT_TYPE, content_type)
      .header("Content-Disposition", content_disposition)
      .header("X-Content-Type-Options", "nosniff")
      .header(hyper::header::CACHE_CONTROL, "no-cache")
      .body(full_body(fragments_text))
      .unwrap(),
  )
}

/// Current outstanding search work for one item, as reported by the workers.
async fn get_item_search_status(
  db: &Arc<Mutex<Db>>,
  session_user_id_maybe: &Option<String>,
  uid: &str,
) -> InfuResult<Response<BoxBody<Bytes, hyper::Error>>> {
  let item = {
    let db = db.lock().await;
    let Some(item) = file_item(&db, uid).cloned() else { return Ok(not_found_response()) };
    if let Err(e) = authorize_item(&db, &item, session_user_id_maybe, 0) {
      warn!("Denied search status request for item '{}': {}", uid, e);
      return Ok(forbidden_response());
    }
    item
  };

  let content = match SearchContentKind::from_item(&item) {
    Some(SearchContentKind::Pdf) => "PDF",
    Some(SearchContentKind::Image) => "image",
    Some(SearchContentKind::Markdown) => "Markdown",
    Some(SearchContentKind::Text) => "plain text",
    Some(SearchContentKind::Chat) => "chat (the visible conversation)",
    None => "not supported (title only)",
  };
  let mut lines =
    vec![format!("Search status: {}", item.title.as_deref().unwrap_or(uid)), format!("Content: {}", content)];
  let now = unix_now_secs_i64().unwrap_or(0);
  let updating = crate::ai::fragment_indexing::pdf_search_pending(&item.owner_id, uid);
  if updating {
    lines.push("Updating search".to_owned());
  }
  let stages = item_activity(&item.owner_id, uid);
  for stage in &stages {
    let phase = match stage.phase {
      Phase::Queued => "queued",
      Phase::Processing => "processing",
      Phase::Waiting => "waiting",
      Phase::NeedsAttention => "needs attention",
    };
    lines.push(String::new());
    lines.push(format!("{}: {}", stage.label, phase));
    if let Some(detail) = &stage.detail {
      lines.push(format!("  {}", detail));
    }
    if let Some(retry_at) = stage.retry_at_unix_secs {
      lines.push(format!("  Next attempt in about {} minute(s).", ((retry_at - now).max(0) + 59) / 60));
    }
  }
  if stages.is_empty() && !updating {
    lines.push(String::new());
    lines.push(if user_summary(&item.owner_id).checking {
      "Startup checks are still running; outstanding work may not be listed yet.".to_owned()
    } else {
      "No outstanding search processing.".to_owned()
    });
  }
  lines.push(String::new());

  Ok(
    Response::builder()
      .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
      .header("X-Content-Type-Options", "nosniff")
      .header(hyper::header::CACHE_CONTROL, "no-cache")
      .header("X-Infumap-Updating-Search", if updating { "1" } else { "0" })
      .body(full_body(lines.join("\n")))
      .unwrap(),
  )
}

async fn get_item_fragment(
  db: &Arc<Mutex<Db>>,
  session_user_id_maybe: &Option<String>,
  uid: &str,
  ordinal: usize,
) -> InfuResult<Response<BoxBody<Bytes, hyper::Error>>> {
  if !is_uid(uid) {
    return Ok(not_found_response());
  }

  let (item, data_dir) = {
    let db = db.lock().await;
    let Some(item) = file_item(&db, uid).cloned() else { return Ok(not_found_response()) };
    if let Err(e) = authorize_item(&db, &item, session_user_id_maybe, 0) {
      warn!("Denied fragment request for item '{}': {}", uid, e);
      return Ok(forbidden_response());
    }
    (item, db.item.data_dir().to_owned())
  };

  let fragments = match crate::ai::fragment::read_item_fragments(&data_dir, &item.owner_id, uid).await {
    Ok(fragments) => fragments.records,
    Err(_) => return Ok(fragments_not_available_response()),
  };
  let Some(fragment) = fragments.into_iter().find(|f| f.ordinal == ordinal) else {
    return Ok(fragments_not_available_response());
  };
  let fragment_text = render_fragment_text(fragment).into_bytes();

  let filename = item_fragment_filename(uid, ordinal);
  let (content_type, content_disposition) = response_content_headers_for_generated_item_text(&filename, "text/plain");

  Ok(
    Response::builder()
      .header(hyper::header::CONTENT_TYPE, content_type)
      .header("Content-Disposition", content_disposition)
      .header("X-Content-Type-Options", "nosniff")
      .header(hyper::header::CACHE_CONTROL, "no-cache")
      .body(full_body(fragment_text))
      .unwrap(),
  )
}

fn text_not_available_response() -> Response<BoxBody<Bytes, hyper::Error>> {
  Response::builder()
    .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
    .header("Content-Disposition", content_disposition_header("text", true))
    .header("X-Content-Type-Options", "nosniff")
    .header(hyper::header::CACHE_CONTROL, "no-cache")
    .body(full_body(TEXT_NOT_AVAILABLE_MESSAGE))
    .unwrap()
}

fn fragments_not_available_response() -> Response<BoxBody<Bytes, hyper::Error>> {
  Response::builder()
    .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
    .header("Content-Disposition", content_disposition_header("fragments", true))
    .header("X-Content-Type-Options", "nosniff")
    .header(hyper::header::CACHE_CONTROL, "no-cache")
    .body(full_body(FRAGMENTS_NOT_AVAILABLE_MESSAGE))
    .unwrap()
}

fn parse_item_fragment_route(name: &str) -> Option<(&str, usize)> {
  let (uid, suffix) = name.split_once("/fragments/")?;
  if !is_uid(uid) || suffix.is_empty() || suffix.contains('/') {
    return None;
  }
  suffix.parse::<usize>().ok().map(|ordinal| (uid, ordinal))
}

fn render_fragment_text(fragment: crate::ai::fragment::ItemFragmentRecord) -> String {
  let text = fragment.text.trim();
  let mut metadata = vec![format!("Ordinal: {}", fragment.ordinal)];
  if let Some(page_label) = fragment_page_label(fragment.page_start, fragment.page_end) {
    metadata.push(page_label);
  }
  format!("{FRAGMENT_VIEW_RULE}\n{}\n{FRAGMENT_VIEW_RULE}\n\n{text}\n\n\n", metadata.join("\n"))
}

fn fragment_page_label(page_start: Option<usize>, page_end: Option<usize>) -> Option<String> {
  match (page_start, page_end) {
    (Some(start), Some(end)) if start == end => Some(format!("Page: {start}")),
    (Some(start), Some(end)) => Some(format!("Pages: {start}-{end}")),
    _ => None,
  }
}

fn item_text_filename(uid: &str, content_mime_type: &str) -> String {
  let extension = match content_mime_type {
    "text/markdown" => ".md",
    "application/json" => ".json",
    "text/plain" => ".txt",
    _ => "",
  };
  format!("{}_text{}", uid, extension)
}

fn item_fragments_filename(uid: &str) -> String {
  format!("{}_fragments.txt", uid)
}

fn item_fragment_filename(uid: &str, ordinal: usize) -> String {
  format!("{}_fragment_{}.txt", uid, ordinal)
}

fn calc_cache_control(max_age: i64) -> String {
  if max_age == 0 { "no-cache".to_owned() } else { format!("private, max-age={}", max_age) }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::atomic::{AtomicUsize, Ordering};
  use tokio::sync::oneshot;

  #[tokio::test]
  async fn transcript_objects_and_cached_text_are_unavailable_regardless_of_filename() {
    use crate::ai::fragment::sources::write_local_text_copy;
    use crate::ai::fragment::{FragmentInput, FragmentSourceKind, write_item_fragments};
    use crate::util::mime::CHAT_TRANSCRIPT_MIME_TYPE;
    use crate::web::routes::command::TestDb;
    use infusdk::item::RelationshipToParent;
    use infusdk::util::geometry::{GRID_SIZE, Vector};

    let mut t = TestDb::new().await;
    let dir = t.db.item.data_dir().to_owned();
    let store =
      object::new(&dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None).unwrap();
    let config =
      Arc::new(Config::builder().set_override(CONFIG_BROWSER_CACHE_MAX_AGE_SECONDS, 0).unwrap().build().unwrap());
    let key = t.db.user.get(&t.user_id).unwrap().object_encryption_key.clone();
    let bytes = b"private transcript".to_vec();
    let text = |title, mime| {
      Item::new_text(
        &t.home_id,
        vec![],
        Vector { x: 0, y: 0 },
        GRID_SIZE,
        RelationshipToParent::Child,
        title,
        mime,
        bytes.len() as i64,
      )
    };
    let legacy = text("renamed.txt", CHAT_TRANSCRIPT_MIME_TYPE);
    let plain = text("notes.chat", "text/plain");
    let id = t.add(legacy).await;
    let plain_id = t.add(plain).await;
    object::put(store.clone(), &t.user_id, &id, &bytes, &key).await.unwrap();
    let item = t.db.item.get(&id).unwrap();
    write_local_text_copy(&dir, item, &bytes).await.unwrap();
    write_item_fragments(
      &dir,
      item,
      FragmentSourceKind::Chat,
      vec![FragmentInput::new("old conversation".into())],
      None,
    )
    .await
    .unwrap();
    write_local_text_copy(&dir, t.db.item.get(&plain_id).unwrap(), b"ordinary text").await.unwrap();

    let db = Arc::new(Mutex::new(t.db));
    let owner = Some(t.user_id);
    for response in [
      get_file(config.clone(), &db, store.clone(), &owner, &id).await.unwrap(),
      get_item_text(&db, &owner, &id, PdfVersion::Active).await.unwrap(),
      get_item_fragments(&db, &owner, &id).await.unwrap(),
      get_item_fragment(&db, &owner, &id, 0).await.unwrap(),
    ] {
      assert_eq!(response.status(), hyper::StatusCode::NOT_FOUND);
    }
    assert_eq!(get_file(config, &db, store, &owner, &plain_id).await.unwrap().status(), hyper::StatusCode::OK);
  }

  #[test]
  fn utf8_charset_only_for_valid_utf8_text() {
    let utf8 = "Shareholders\u{2019} equity".as_bytes();
    assert_eq!(with_utf8_charset_if_text("text/markdown".to_owned(), utf8), "text/markdown; charset=utf-8");
    assert_eq!(with_utf8_charset_if_text("text/markdown".to_owned(), b"caf\xe9"), "text/markdown");
    assert_eq!(with_utf8_charset_if_text("application/pdf".to_owned(), utf8), "application/pdf");
  }

  fn job_count(jobs: &Arc<ImageJobs>) -> usize {
    jobs.jobs.lock().unwrap().len()
  }

  #[tokio::test]
  async fn concurrent_requests_share_one_job() {
    let jobs = Arc::new(ImageJobs::new());
    let runs = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = oneshot::channel::<()>();

    let runs_for_work = runs.clone();
    let (job1, started1) = jobs.get_or_start("a_100".to_owned(), async move {
      runs_for_work.fetch_add(1, Ordering::SeqCst);
      rx.await.unwrap();
      Ok(Bytes::from_static(b"data"))
    });
    let runs_for_work = runs.clone();
    let (job2, started2) = jobs.get_or_start("a_100".to_owned(), async move {
      runs_for_work.fetch_add(1, Ordering::SeqCst);
      Ok(Bytes::from_static(b"other"))
    });
    assert!(started1);
    assert!(!started2);

    tx.send(()).unwrap();
    assert_eq!(job1.await.unwrap(), Bytes::from_static(b"data"));
    assert_eq!(job2.await.unwrap(), Bytes::from_static(b"data"));
    assert_eq!(runs.load(Ordering::SeqCst), 1);
  }

  #[tokio::test]
  async fn job_is_removed_when_complete() {
    let jobs = Arc::new(ImageJobs::new());
    let (job, _) = jobs.get_or_start("a_100".to_owned(), async { Ok(Bytes::from_static(b"data")) });
    job.await.unwrap();
    assert_eq!(job_count(&jobs), 0);
    let (_, started) = jobs.get_or_start("a_100".to_owned(), async { Ok(Bytes::from_static(b"data")) });
    assert!(started);
  }

  #[tokio::test]
  async fn job_runs_to_completion_when_not_awaited() {
    let jobs = Arc::new(ImageJobs::new());
    let (tx, rx) = oneshot::channel::<()>();
    let (job, _) = jobs.get_or_start("a_100".to_owned(), async move {
      tx.send(()).unwrap();
      Ok(Bytes::from_static(b"data"))
    });
    drop(job);
    rx.await.unwrap();
  }

  #[tokio::test]
  async fn failed_job_reports_error_and_is_removed() {
    let jobs = Arc::new(ImageJobs::new());
    let (job, _) = jobs.get_or_start("a_100".to_owned(), async { Err("failed".to_owned()) });
    assert_eq!(job.await.unwrap_err(), "failed");
    assert_eq!(job_count(&jobs), 0);
  }

  #[tokio::test]
  async fn panicked_job_reports_error_and_is_removed() {
    let jobs = Arc::new(ImageJobs::new());
    let (job, _) = jobs.get_or_start("a_100".to_owned(), async {
      if true {
        panic!("deliberate test panic");
      }
      Ok(Bytes::new())
    });
    assert!(job.await.unwrap_err().starts_with("Image job task failed"));
    assert_eq!(job_count(&jobs), 0);
  }
}

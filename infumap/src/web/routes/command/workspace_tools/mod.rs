// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Workspace operations shared by interactive chat, unattended work and item exports.
//! Callers select capabilities, approve calls and record results. Read access
//! never implies permission to modify an item.
use super::scope::{ResolvedScope, ScopeSource};
use crate::ai::inference::{OpenAiToolFunctionSpec, OpenAiToolSpec};
use crate::query_configuration::ScopeRef;
use crate::storage::db::Db;
use infusdk::item::{ItemType, is_container_item_type, is_data_item_type};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

mod access;
mod activity;
mod add;
mod column;
mod container_fragments;
mod fields;
mod full_text;
mod geometry;
pub(super) mod help;
mod inspect;
mod markdown;
mod preview;
pub(super) mod read;
mod search;
pub(super) mod topics;
mod update;
mod work;
pub(super) mod write;
use write::WriteContext;

pub(super) use access::{Access, Grant};
#[cfg(test)]
pub(super) use activity::fragment_result_position;
pub(super) use activity::tool_finished_activity;
pub(crate) use add::web_download_url_from_config;
pub(super) use add::{
  At as BuildAt, Build, Holder, MAX_TEXT_BYTES, NoteSpec, Spec, SpecKind, TableSpec, TextSpec, note_spec,
};
pub(super) use container_fragments::{
  document_body_markdown, document_note_markdown, is_tabular, item_heading, item_label, item_lines, item_link,
  item_markdown, mapped_row, page_export_markdown, readable_children_in_display_order,
};
pub(super) use fields::{
  ColumnSpec, Fields, MAX_SIZE_BL, NoteStyle, Problem, ProblemCode, Report, STYLES, Sort, block_markdown, describe,
};
pub(super) use full_text::{item_attachment_text, item_full_text};
pub(super) use markdown::chat_response_items_json;
pub(super) use markdown::markdown_answer_notes;
pub(super) use topics::{authorized_topics, queued_topics};

/// Text per infumap_get_fragment call. A call returns one fragment: given two in one result, a model used only the
/// first.
const FRAGMENT_TOOL_MAX_CHARS: usize = 2_500;
pub(super) const ATTACHMENT_MAX_BYTES: usize = 1024 * 1024;

fn clamp_text_chars(text: &str, max_chars: usize) -> (String, bool) {
  if max_chars == 0 {
    return (String::new(), !text.is_empty());
  }

  let mut chars = text.chars();
  let truncated: String = chars.by_ref().take(max_chars).collect();
  (truncated, chars.next().is_some())
}

/// A scope as errors name it: "the collection \"Trip\"". None for a scope that limits nothing.
fn scope_name(scope: &ResolvedScope) -> Option<String> {
  match &scope.source {
    ScopeSource::Collection { name, .. } => Some(format!("the collection {}", serde_json::Value::String(name.clone()))),
    ScopeSource::Except { name, .. } => {
      Some(format!("everything but the collection {}", serde_json::Value::String(name.clone())))
    }
    ScopeSource::Items(_) => Some("the items chosen for this chat".to_owned()),
    ScopeSource::All | ScopeSource::Unavailable => None,
  }
}

/// The item id in a tool argument: the first run of exactly 32 hex digits. Models pass the link from a result, but
/// also a bare id, the whole Markdown link, or the link in quotes or brackets or followed by punctuation.
fn item_id_argument(value: &str) -> Option<Uid> {
  let chars = value.chars().collect::<Vec<_>>();
  let mut start = 0;
  while start < chars.len() {
    let end = (start..chars.len()).find(|index| !chars[*index].is_ascii_hexdigit()).unwrap_or(chars.len());
    if end - start == 32 {
      return Some(chars[start..end].iter().collect::<String>().to_ascii_lowercase());
    }
    start = end + 1;
  }
  None
}

/// How a tool result with more to read ends, after a blank line: the call to make next, then the value to make it
/// with. An item's says it is unfinished, since reading on is not optional before claiming to have read it all. A
/// search's says to keep its arguments, which appear nowhere in the result, so a weak model may otherwise change
/// them; a link is in every fragment header.
pub(super) const FRAGMENT_MORE_LINE: &str =
  "The item continues. For the next fragment, call infumap_get_fragment again with fragmentOrdinal ";
const INSPECT_MORE_LINE: &str =
  "The item continues. For the next fragment, call infumap_get_fragment again with inspect true and fragmentOrdinal ";
const SEARCH_MORE_LINE: &str = "For more results, call infumap_search again with the same arguments and pageNum ";
const FRAGMENT_OPEN_TAG: &str = "<fragment>";
const FRAGMENT_CLOSE_TAG: &str = "</fragment>";
/// Follows a stored fragment's text where it was cut, then the length it was cut at.
const FRAGMENT_CUT_MARKER: &str = "… (cut at ";

fn more_line(lead: &str, value: usize) -> String {
  format!("\n\n{lead}{value}.")
}

/// A tool result without its more line, which starts with `lead`, and the value that line gives.
pub(super) fn split_more_line<'a>(text: &'a str, lead: &str) -> (&'a str, Option<usize>) {
  let Some((rest, more)) = text.rsplit_once(&format!("\n\n{lead}")) else {
    return (text, None);
  };
  let value = more.trim().strip_suffix('.').and_then(|value| value.parse().ok());
  if value.is_some() { (rest, value) } else { (text, None) }
}

/// The label of the first Markdown link in `text`, unescaped.
fn first_link_label(text: &str) -> Option<String> {
  let (_, rest) = text.split_once('[')?;
  let mut label = String::new();
  let mut chars = rest.chars();
  while let Some(ch) = chars.next() {
    match ch {
      '\\' => label.extend(chars.next()),
      ']' => return Some(label),
      ch => label.push(ch),
    }
  }
  None
}

pub(super) fn tool_error_json(message: &str) -> String {
  serde_json::json!({ "error": message }).to_string()
}

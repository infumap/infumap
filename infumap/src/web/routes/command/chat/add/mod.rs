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

//! The `infumap_add` chat tool: a model adds notes, pages, composites, tables, ratings, links and dividers to the
//! user's pages and tables, and attachments to items.
//!
//! `spec` reads a call into specs and makes every check that needs no database. `plan` resolves the specs against the
//! database into the items to add and the result, with the checks that depend on where items go. `write` plans and
//! writes a call under one lock. `download` gets the text of text items given "fromUrl".

mod build;
mod download;
mod plan;
mod spec;
mod write;

use std::collections::HashSet;
use std::sync::Arc;

use infusdk::item::work::WorkModel;
use infusdk::item::{ItemType, RelationshipToParent};
use infusdk::util::uid::Uid;
use serde_json::{Value, json};

use super::column;
use super::container_fragments::{children_order, is_tabular, item_label};
use super::preview::{Entry, labels, preview_json, problems_preview};
use super::{OpenAiToolFunctionSpec, OpenAiToolSpec};
use crate::storage::db::Db;
use crate::storage::object::ObjectStore;
use crate::web::routes::command::scope::ResolvedScope;
pub(in crate::web::routes::command) use build::{At, Build, Holder};
pub(super) use download::Downloader;
pub(crate) use download::web_download_url_from_config;
pub(super) use plan::{Grant, problems_json, visible_columns};
pub(super) use spec::{Destination, InputSpec, Place, destination, parse_call, parse_work_inputs};
pub(in crate::web::routes::command) use spec::{NoteSpec, Spec, SpecKind, TableSpec, note_spec};
use write::{Failed, write};

pub(super) const TOOL_NAME: &str = "infumap_add";

/// This tool's part of the write section of the system prompt, after the part it shares with update. The section is
/// fixed with the rest of the prompt when a chat starts. The tool's description is short and points here: the
/// explanation of how Infumap places items is what lets a model use the tool well.
pub(super) const SYSTEM_PROMPT: &str = include_str!("explanation.md");
/// Added to `SYSTEM_PROMPT` when a download service is set up (`web_download_url`), so a model is only told of
/// "fromUrl" where it works.
pub(super) const DOWNLOAD_SYSTEM_PROMPT: &str = include_str!("download_explanation.md");
pub(super) const FILE_DOWNLOAD_SYSTEM_PROMPT: &str = include_str!("file_download_explanation.md");

/// Loose on purpose: the call is checked strictly when it runs, and every problem is reported at its path. Deep
/// recursive schemas are where providers and llama-server's grammar support differ. `downloads` is whether an item
/// can use "fromUrl", the one thing that can fail for an item on its own.
pub(super) fn tool_spec(downloads: bool) -> OpenAiToolSpec {
  let mut description = "Add items to the user's Infumap pages, tables and composites, and attachments to items. How \
    is in the system prompt's \"Writing to Infumap\". A call is checked whole: with any problem, nothing is added."
    .to_owned();
  if downloads {
    description.push_str(
      " Only a download (\"fromUrl\") can fail on its own: that item isn't added, and the result's notAdded says why.",
    );
  }
  OpenAiToolSpec {
    tool_type: "function".to_owned(),
    function: OpenAiToolFunctionSpec {
      name: TOOL_NAME.to_owned(),
      description,
      parameters: json!({
        "type": "object",
        "properties": {
          "version": { "type": "integer", "enum": [crate::ai::write_contract::VERSION] },
          "additions": {
            "type": "array",
            "minItems": 1,
            "items": {
              "type": "object",
              "properties": {
                "at": {
                  "type": "object",
                  "description": "Use into (with optional position, after or before), attachTo (with field for a named attachment, column for a row or index elsewhere), or below."
                },
                "items": { "type": "array", "minItems": 1, "items": { "type": "object" }, "description": "Item specs. In attachments, field names a value. Each column name after the row heading selects that field. Column 0 shows the row item." }
              },
              "required": ["at", "items"],
              "additionalProperties": false
            }
          }
        },
        "required": ["version", "additions"],
        "additionalProperties": false
      }),
    },
  }
}

/// Runs a call: the result for the model, or its problems, as JSON, and the pages it made, which the chat may then
/// fill (see `Grant`). `work_model`, the chat's model, is given to the work items it makes that inherit from nothing.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run<'a>(
  db: &Arc<tokio::sync::Mutex<Db>>,
  object_store: Option<&Arc<ObjectStore>>,
  downloader: Option<&Downloader>,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  context: impl Into<super::WriteContext<'a>>,
  arguments: &Value,
  work_model: Option<&WorkModel>,
) -> (String, Vec<Uid>) {
  let mut call = match parse_call(arguments) {
    Ok(call) => call,
    Err(problems) => return (problems_json(&problems).to_string(), vec![]),
  };
  if let Some(model) = work_model {
    call.give_work_model(model);
  }
  let context = context.into();
  let grant = Grant { user_id, scope, granted: context.granted };
  let result = match write(db, object_store, downloader, &grant, &mut call).await {
    Ok(mut done) => {
      context.record_work(
        done.plan.items.iter().filter(|item| item.item_type == ItemType::Work).map(|item| item.id.clone()).collect(),
      );
      done.finish().await;
      let pages = done.plan.items.iter().filter(|item| item.item_type == ItemType::Page).map(|item| item.id.clone());
      return (done.plan.result_json().to_string(), pages.collect());
    }
    Err(Failed::Problems(problems)) => problems_json(&problems).to_string(),
    Err(Failed::NotStored(e)) => {
      json!({ "error": format!("An item's data couldn't be stored, so nothing was added: {e}") }).to_string()
    }
    Err(Failed::PartWay(e)) => json!({
      "error": format!(
        "Writing failed part way, so some of the call may have been added: {e}. Read the destinations before trying \
         again."
      )
    })
    .to_string(),
  };
  (result, vec![])
}

/// Whether a call requests a download ("fromUrl"), so needs the user's approval. A call that can't be read downloads
/// nothing: it is refused when it runs.
pub(super) fn downloads(arguments: &Value) -> bool {
  parse_call(arguments).is_ok_and(|call| !call.downloads().is_empty())
}

/// What a call would add, for the user to approve: planned as it would run, without writing anything.
pub(super) fn preview(
  db: &Db,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  granted: &HashSet<Uid>,
  arguments: &Value,
) -> Value {
  let call = match parse_call(arguments) {
    Ok(call) => call,
    Err(problems) => return problems_preview(&problems),
  };
  let grant = Grant { user_id, scope, granted };
  let plan = match plan::plan(db, &grant, &call) {
    Ok(plan) => plan,
    Err(problems) => return problems_preview(&problems),
  };
  let mut entries = Vec::new();
  for (old, _) in &plan.moved {
    entries.push(Entry {
      label: item_label(old),
      lines: vec!["goes into a new composite in its place, with the new items below it".to_owned()],
    });
  }
  for created in &plan.created {
    let item = plan.items.iter().find(|item| item.id == created.item_id);
    // A composite made in this call has no title to give, so it is named for what it is.
    let destination = match db.item.get(&created.in_id) {
      Ok(item) => item_label(item),
      Err(_) => match plan.items.iter().find(|item| item.id == created.in_id) {
        Some(item) if item.item_type != ItemType::Composite => item_label(item),
        _ => "a new composite".to_owned(),
      },
    };
    let attached = item.is_some_and(|item| item.relationship_to_parent == RelationshipToParent::Attachment);
    let mut line = match attached {
      true => format!("new {}, attached to {destination}", created.item_type.as_str()),
      false => format!("new {} in {destination}", created.item_type.as_str()),
    };
    if let Some(column) = &created.column {
      line.push_str(&format!(", {column}"));
    } else if let Some(field) = &created.field {
      line.push_str(&format!(", field {field:?}"));
    }
    if let Some(geometry) = &created.geometry {
      line.push_str(&format!(", {geometry}"));
    }
    // Downloading is a request to the web, whose address the model chose, so the user sees each one.
    if let Some(source) = &created.source {
      line.push_str(&format!(", downloaded from {source}"));
    }
    let mut lines = vec![line];
    if let Some(item) = item {
      if is_tabular(item)
        && item.order_children_by.as_ref().is_some_and(|order| !order.is_empty())
        && let Some(order) = children_order(item)
      {
        lines.push(order);
      }
      for (index, _) in item.table_columns.iter().flatten().enumerate().skip(1) {
        lines.push(column::label(item, index));
      }
      for input in item.work.iter().flat_map(|work| work.inputs.iter().flatten()) {
        lines.push(format!("Reads {}", super::work::input_label(db, &grant.access(), input)));
      }
    }
    entries.push(Entry { label: item.map_or_else(|| created.item_type.as_str().to_owned(), item_label), lines });
  }
  preview_json(&plan.summary, entries, &plan.warnings)
}

/// The activity line for a call's result, with its links as their labels, and the part of the result to show.
pub(super) fn activity(result: &str) -> (String, Value) {
  write_activity(result, "Nothing added", "created")
}

/// The activity line for a write tool's result: `nothing` starts the line for a call with problems, and `listed` is the
/// result's list of what was written, shown as its length.
pub(super) fn write_activity(result: &str, nothing: &str, listed: &str) -> (String, Value) {
  let Ok(parsed) = serde_json::from_str::<Value>(result) else {
    return ("Completed".to_owned(), json!({ "text": result }));
  };
  if let Some(problems) = parsed.get("problems").and_then(Value::as_array) {
    let first = problems.first().and_then(|problem| problem["message"].as_str()).unwrap_or("");
    let count = problems.len();
    let summary = format!("{nothing}: {count} problem{} · {}", if count == 1 { "" } else { "s" }, labels(first));
    return (summary, parsed);
  }
  if let Some(error) = parsed.get("error").and_then(Value::as_str) {
    return (error.to_owned(), parsed);
  }
  let summary = parsed.get("summary").and_then(Value::as_str).map_or_else(|| "Completed".to_owned(), labels);
  let mut preview = json!({ "summary": parsed["summary"], listed: parsed[listed].as_array().map_or(0, Vec::len) });
  if let Some(warnings) = parsed.get("warnings") {
    preview["warnings"] = warnings.clone();
  }
  (summary, preview)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::web::routes::command::scope::resolve_item_scope;
  use crate::web::routes::command::scope::test_db::TestDb;
  use infusdk::web::WebApiJsonSerializable;

  /// The pages a call makes are given back, so the chat may fill them; nothing else is.
  #[tokio::test]
  async fn the_pages_a_call_makes_are_given_back() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let trip = t.page(&home, "Trip").await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let call = json!({"additions": [{"at": {"into": format!("infumap://{trip}")}, "items": [
      {"type": "page", "title": "Day 1", "layout": "list", "items": [{"type": "page", "title": "Morning", "layout": "list"}]},
      {"type": "note", "text": "Packing list"}]}]});
    let (result, pages) = run(&db, None, None, &user_id, None, &HashSet::from([trip.clone()]), &call, None).await;
    let parsed: Value = serde_json::from_str(&result).unwrap();
    let created = parsed["created"].as_array().unwrap_or_else(|| panic!("{result}"));
    let id = |index: usize| created[index]["link"].as_str().unwrap().strip_prefix("infumap://").unwrap().to_owned();
    let made = (0..created.len()).filter(|&index| created[index]["type"] == "page").map(id).collect::<Vec<_>>();
    assert_eq!(made.len(), 2, "{result}");
    assert_eq!(pages.iter().collect::<HashSet<_>>(), made.iter().collect::<HashSet<_>>());
    let (refused, pages) = run(&db, None, None, &user_id, None, &HashSet::new(), &call, None).await;
    assert!(refused.contains("\"problems\"") && pages.is_empty(), "{refused}");
  }

  #[tokio::test]
  async fn the_preview_lists_what_would_be_made_and_makes_nothing() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let trip = t.page(&home, "Trip").await;
    let anchor = t.note(&trip, "Day 1", RelationshipToParent::Child).await;
    let link = |id: &Uid| format!("infumap://{id}");
    let scope = resolve_item_scope(&t.db, &t.user_id, std::slice::from_ref(&home)).unwrap();
    let count = t.db.item.get_children(&trip).unwrap().len();
    let was = t.db.item.get(&anchor).unwrap().to_api_json().unwrap();
    let shown = preview(
      &t.db,
      &t.user_id,
      Some(&scope),
      &HashSet::from([trip.clone()]),
      &json!({"additions": [
        {"at": {"into": link(&trip)}, "items": [
          {"type": "note", "text": "Packing list", "attachments": [{"type": "rating", "value": 4}]}]},
        {"at": {"below": link(&anchor)}, "items": [{"type": "note", "text": "Kyoto"}]}]}),
    );
    assert!(!shown["summary"].as_str().unwrap().contains("infumap://"), "{shown}");
    assert_eq!(
      shown["entries"],
      json!([
        {"label": "Day 1", "lines": ["goes into a new composite in its place, with the new items below it"]},
        {"label": "Packing list", "lines": ["new note in Trip"]},
        {"label": "untitled rating", "lines": ["new rating, attached to Packing list"]},
        {"label": "Kyoto", "lines": ["new note in a new composite"]},
      ])
    );
    assert_eq!(t.db.item.get_children(&trip).unwrap().len(), count);
    assert_eq!(t.db.item.get(&anchor).unwrap().to_api_json().unwrap(), was);

    let refused = preview(
      &t.db,
      &t.user_id,
      Some(&scope),
      &HashSet::new(),
      &json!({"additions": [{"at": {"into": link(&anchor)}, "items": [{"type": "note", "text": "A"}]}]}),
    );
    assert!(refused["problems"][0].as_str().unwrap().starts_with("additions[0].at.into: "), "{refused}");
  }

  /// A download asks for a page at an address the model chose, so the user is asked first and sees each address.
  #[tokio::test]
  async fn a_download_is_approved_with_its_address() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let trip = t.page(&home, "Trip").await;
    let call = |item: Value| json!({"additions": [{"at": {"into": format!("infumap://{trip}")}, "items": [item]}]});
    let download = call(json!({"type": "text", "title": "a.md", "fromUrl": "https://acme.example/news/1"}));
    assert!(downloads(&download));
    assert!(!downloads(&call(json!({"type": "text", "title": "a.md", "text": "x"}))));
    assert!(!downloads(&json!({"additions": "not a call"})));
    let shown = preview(&t.db, &t.user_id, None, &HashSet::from([trip.clone()]), &download);
    assert_eq!(
      shown["entries"],
      json!([{"label": "a.md", "lines": ["new text in Trip, downloaded from https://acme.example/news/1"]}])
    );
  }

  #[test]
  fn activity_lines_give_links_as_labels() {
    let result = json!({
      "summary": "Added 2 items: 1 to [Trip](infumap://0123456789abcdef0123456789abcdef), 1 attached to [A [b]](infumap://fedcba9876543210fedcba9876543210).",
      "created": [{}, {}],
    });
    let (line, preview) = activity(&result.to_string());
    assert_eq!(line, "Added 2 items: 1 to Trip, 1 attached to A [b].");
    assert_eq!(preview["created"], 2);
    let problems = json!({"error": "not_found", "problems": [{"path": "additions[0].at.into", "message": "No item has this link."}, {"path": "x", "message": "y"}]});
    let (line, _) = activity(&problems.to_string());
    assert_eq!(line, "Nothing added: 2 problems · No item has this link.");
    let (line, _) = activity(&json!({"error": "Infumap writes are not enabled for this chat."}).to_string());
    assert_eq!(line, "Infumap writes are not enabled for this chat.");
  }
}

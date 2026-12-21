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

//! `infumap_add` and `infumap_import` share placement, previews and storage.
//!
//! `spec` reads a call into specs and makes every check that needs no database. `plan` resolves the specs against the
//! database into the items to add and the result, with the checks that depend on where items go. `write` plans and
//! writes a call under one lock. `download` fetches Markdown and original PDFs for imports.

mod build;
mod download;
mod plan;
mod spec;
mod write;

use std::collections::HashSet;
use std::sync::Arc;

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
pub(in crate::web::routes::command) use download::Downloader;
pub(crate) use download::web_download_url_from_config;
pub(super) use plan::{Grant, problems_json, visible_columns};
pub(super) use spec::{Destination, InputSpec, Place, destination, parse_call, parse_import, parse_work_inputs};
pub(in crate::web::routes::command) use spec::{NoteSpec, Spec, SpecKind, TableSpec, note_spec};
use write::{Failed, write};

pub(super) const TOOL_NAME: &str = "infumap_add";

pub(in crate::web::routes::command) const IMPORT_TOOL_NAME: &str = "infumap_import";

/// The provider sees only the envelope. Recursive schemas vary in support
/// across providers, so the server checks each item and reports its path.
pub(super) fn tool_spec() -> OpenAiToolSpec {
  let description =
    "Add items and attachments, including reusable recipes (type recipe) and single tasks (type work). \
    Use infumap_help for item properties, placement or recipe examples."
      .to_owned();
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
                "at": super::fields::destination_schema(false),
                "items": { "type": "array", "minItems": 1, "items": { "type": "object" }, "description": "Each item needs type. Nest children in items. Put field on each named item in attachments. See tables help for rows and columns." }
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

pub(super) fn import_tool_spec() -> OpenAiToolSpec {
  OpenAiToolSpec {
    tool_type: "function".to_owned(),
    function: OpenAiToolFunctionSpec {
      name: IMPORT_TOOL_NAME.to_owned(),
      description: "Save web pages or PDFs from URLs. See infumap_help topic downloads for syntax.".to_owned(),
      parameters: json!({
        "type": "object",
        "properties": {
          "version": { "type": "integer", "enum": [crate::ai::write_contract::VERSION] },
          "at": { "type": "object" },
          "items": { "type": "array", "minItems": 1, "items": { "type": "object" } }
        },
        "required": ["version", "at", "items"],
        "additionalProperties": false
      }),
    },
  }
}

type Parsed = Result<spec::AddCall, Vec<spec::Problem>>;

/// The caller may grant the returned pages to later calls. New recipes and
/// standalone work inherit the model supplied by the caller.
pub(super) async fn run<'a>(
  db: &Arc<tokio::sync::Mutex<Db>>,
  object_store: Option<&Arc<ObjectStore>>,
  downloader: Option<&Downloader>,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  context: impl Into<super::WriteContext<'a>>,
  parsed: Parsed,
) -> (String, Vec<Uid>) {
  let mut call = match parsed {
    Ok(call) => call,
    Err(problems) => return (problems_json(&problems).to_string(), vec![]),
  };
  let context = context.into();
  if let Some(model) = context.model {
    call.give_work_model(model);
  }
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

/// Review the whole batch together, disclosing only the requested addresses and formats.
pub(super) fn download_requests(arguments: &Value) -> Option<Value> {
  let call = parse_import(arguments).ok()?;
  let requests = call
    .downloads()
    .into_iter()
    .map(|spec| match &spec.kind {
      SpecKind::Text(text) => json!({"url": text.from_url}),
      SpecKind::File(file) => json!({"url": file.from_url, "format": "pdf"}),
      _ => unreachable!("only text and PDF items can download"),
    })
    .collect::<Vec<_>>();
  (!requests.is_empty()).then_some(Value::Array(requests))
}

/// What a call would add, for the user to approve: planned as it would run, without writing anything.
pub(super) fn preview(
  db: &Db,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  granted: &HashSet<Uid>,
  parsed: Parsed,
) -> Value {
  let call = match parsed {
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
      true => format!("new {}, attached to {destination}", created.type_name),
      false => format!("new {} in {destination}", created.type_name),
    };
    if let Some(field) = &created.field {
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
      if let Some(work) = &item.work
        && !work.tools.is_empty()
      {
        lines.push(super::work::tools_label(&work.tools));
      }
      for input in item.work.iter().flat_map(|work| work.inputs.iter().flatten()) {
        lines.push(format!("Reads {}", super::work::input_label(db, &grant.access(), input)));
      }
    }
    entries.push(Entry { label: item.map_or_else(|| created.type_name.to_owned(), item_label), lines });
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

  #[test]
  fn import_and_its_help_are_offered_only_with_downloads() {
    let config = config::Config::default();
    for enabled in [false, true] {
      let tools = super::super::write::specs(enabled);
      assert!(tools.iter().any(|tool| tool.function.name == TOOL_NAME));
      assert_eq!(tools.iter().any(|tool| tool.function.name == IMPORT_TOOL_NAME), enabled);
      let help = tools.iter().find(|tool| tool.function.name == "infumap_help").unwrap();
      let topics = &help.function.parameters["properties"]["topic"]["enum"];
      assert_eq!(topics.as_array().unwrap().iter().any(|topic| topic == "downloads"), enabled);
      let text = super::super::help::run(&json!({"topic":"downloads"}), enabled, &config);
      assert_eq!(text.contains("infumap_import"), enabled);
    }
    assert!(!tool_spec().function.description.contains("fromUrl"));
  }

  /// The pages a call makes are given back, so the chat may fill them; nothing else is.
  #[tokio::test]
  async fn the_pages_a_call_makes_are_given_back() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let trip = t.page(&home, "Trip").await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let call = write_request!({"additions": [{"at": {"into": format!("infumap://{trip}")}, "items": [
      {"type": "page", "title": "Day 1", "layout": "list", "items": [{"type": "page", "title": "Morning", "layout": "list"}]},
      {"type": "note", "text": "Packing list"}]}]});
    let (result, pages) = run(&db, None, None, &user_id, None, &HashSet::from([trip.clone()]), parse_call(&call)).await;
    let parsed: Value = serde_json::from_str(&result).unwrap();
    let created = parsed["created"].as_array().unwrap_or_else(|| panic!("{result}"));
    let id = |index: usize| created[index]["link"].as_str().unwrap().strip_prefix("infumap://").unwrap().to_owned();
    let made = (0..created.len()).filter(|&index| created[index]["type"] == "page").map(id).collect::<Vec<_>>();
    assert_eq!(made.len(), 2, "{result}");
    assert_eq!(pages.iter().collect::<HashSet<_>>(), made.iter().collect::<HashSet<_>>());
    let (refused, pages) = run(&db, None, None, &user_id, None, &HashSet::new(), parse_call(&call)).await;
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
      parse_call(&write_request!({"additions": [
        {"at": {"into": link(&trip)}, "items": [
          {"type": "note", "text": "Packing list", "attachments": [{"type": "rating", "value": 4}]}]},
        {"at": {"below": link(&anchor)}, "items": [{"type": "note", "text": "Kyoto"}]}]})),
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
      parse_call(
        &write_request!({"additions": [{"at": {"into": link(&anchor)}, "items": [{"type": "note", "text": "A"}]}]}),
      ),
    );
    assert!(refused["problems"][0].as_str().unwrap().starts_with("additions[0].at.into: "), "{refused}");
  }

  /// A download asks for a page at an address the model chose, so the user is asked first and sees each address.
  #[tokio::test]
  async fn a_download_is_approved_with_its_address() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let trip = t.page(&home, "Trip").await;
    let download = write_request!({"at": {"into": format!("infumap://{trip}")}, "items": [
      {"format":"markdown", "title":"a.md", "url":"https://acme.example/news/1"},
      {"format":"pdf", "title":"b.pdf", "url":"https://acme.example/report"}
    ]});
    assert_eq!(
      download_requests(&download),
      Some(json!([
        {"url":"https://acme.example/news/1"}, {"url":"https://acme.example/report", "format":"pdf"}
      ]))
    );
    assert!(download_requests(&write_request!({"items": "not a call"})).is_none());
    let shown = preview(&t.db, &t.user_id, None, &HashSet::from([trip.clone()]), parse_import(&download));
    assert_eq!(
      shown["entries"],
      json!([
        {"label":"a.md", "lines":["new text in Trip, downloaded from https://acme.example/news/1"]},
        {"label":"b.pdf", "lines":["new file in Trip, downloaded from https://acme.example/report"]}
      ])
    );
    let refused = preview(&t.db, &t.user_id, None, &HashSet::new(), parse_import(&download));
    assert!(refused["problems"][0].as_str().unwrap().starts_with("at.into: "), "{refused}");
  }
}

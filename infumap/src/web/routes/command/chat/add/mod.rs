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
//! writes a call under one lock.

mod plan;
mod spec;
mod write;

use std::collections::HashSet;
use std::sync::Arc;

use infusdk::util::uid::Uid;
use serde_json::{Value, json};

use super::{OpenAiToolFunctionSpec, OpenAiToolSpec};
use crate::storage::db::Db;
use crate::storage::object::ObjectStore;
use crate::web::routes::command::scope::ResolvedScope;
pub(super) use plan::{Grant, problems_json, visible_columns};
pub(super) use spec::{Destination, Place, destination, parse_call};
use write::{Failed, write};

pub(super) const TOOL_NAME: &str = "infumap_add";

/// This tool's part of the write section of the system prompt, after the part it shares with update. The section is
/// fixed with the rest of the prompt when a chat starts. The tool's description is short and points here: the
/// explanation of how Infumap places items is what lets a model use the tool well.
pub(super) const SYSTEM_PROMPT: &str = include_str!("explanation.md");

/// Loose on purpose: the call is checked strictly when it runs, and every problem is reported at its path. Deep
/// recursive schemas are where providers and llama-server's grammar support differ.
pub(super) fn tool_spec() -> OpenAiToolSpec {
  OpenAiToolSpec {
    tool_type: "function".to_owned(),
    function: OpenAiToolFunctionSpec {
      name: TOOL_NAME.to_owned(),
      description: "Add items to the user's Infumap pages, tables and composites, and attachments to items. How is in \
        the system prompt's \"Writing to Infumap\". A call is checked whole: with any problem, nothing is added."
        .to_owned(),
      parameters: json!({
        "type": "object",
        "properties": {
          "additions": {
            "type": "array",
            "minItems": 1,
            "items": {
              "type": "object",
              "properties": {
                "at": {
                  "type": "object",
                  "description": "Destination: into (with position, after or before), attachTo (with index) or below."
                },
                "items": { "type": "array", "minItems": 1, "items": { "type": "object" }, "description": "Item specs." }
              },
              "required": ["at", "items"],
              "additionalProperties": false
            }
          }
        },
        "required": ["additions"],
        "additionalProperties": false
      }),
    },
  }
}

/// Runs a call: the result for the model, or its problems, as JSON.
pub(super) async fn run(
  db: &Arc<tokio::sync::Mutex<Db>>,
  object_store: Option<&Arc<ObjectStore>>,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  attached: &HashSet<Uid>,
  arguments: &Value,
) -> String {
  let call = match parse_call(arguments) {
    Ok(call) => call,
    Err(problems) => return problems_json(&problems).to_string(),
  };
  let grant = Grant { user_id, scope, attached };
  match write(db, object_store, &grant, &call).await {
    Ok(mut done) => {
      done.finish().await;
      done.plan.result_json().to_string()
    }
    Err(Failed::Problems(problems)) => problems_json(&problems).to_string(),
    Err(Failed::NotStored(e)) => {
      json!({ "error": format!("The text of the text items couldn't be stored, so nothing was added: {e}") })
        .to_string()
    }
    Err(Failed::PartWay(e)) => json!({
      "error": format!(
        "Writing failed part way, so some of the call may have been added: {e}. Read the destinations before trying \
         again."
      )
    })
    .to_string(),
  }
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

/// Text with each `[label](infumap://…)` link as its label, for a plain line.
fn labels(text: &str) -> String {
  let mut result = String::new();
  let mut rest = text;
  while let Some(start) = rest.find('[') {
    let after = &rest[start + 1..];
    let Some(close) = after.find("](infumap://") else { break };
    let Some(end) = after[close..].find(')') else { break };
    result.push_str(&rest[..start]);
    result.push_str(&after[..close]);
    rest = &after[close + end + 1..];
  }
  result.push_str(rest);
  result
}

#[cfg(test)]
mod tests {
  use super::*;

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

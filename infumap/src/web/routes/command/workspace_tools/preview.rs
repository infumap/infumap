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

//! What a write call would do, for the user to approve before it runs: the call planned without writing, as a summary,
//! a few lines per item, and the plan's warnings, or the problems that would stop it. The plan is made again when the
//! call runs, so what changed meanwhile is checked then.

use serde_json::{Value, json};

use super::fields::Problem;

/// The most items a preview lists; the rest are counted.
const MAX_ENTRIES: usize = 200;
/// The most characters of a text a preview line shows.
const MAX_TEXT_CHARS: usize = 60;

/// One item in a preview: what it is, and what would happen to it.
pub struct Entry {
  pub label: String,
  pub lines: Vec<String>,
}

pub fn preview_json(summary: &str, entries: Vec<Entry>, warnings: &[String]) -> Value {
  let more = entries.len().saturating_sub(MAX_ENTRIES);
  let entries = entries
    .into_iter()
    .take(MAX_ENTRIES)
    .map(|entry| json!({ "label": entry.label, "lines": entry.lines }))
    .collect::<Vec<_>>();
  let mut preview = json!({ "summary": labels(summary), "entries": entries });
  if more > 0 {
    preview["more"] = Value::from(more);
  }
  if !warnings.is_empty() {
    preview["warnings"] = Value::from(warnings.iter().map(|warning| labels(warning)).collect::<Vec<_>>());
  }
  preview
}

/// A call that would fail: nothing would be written, and the model would be told why.
pub fn problems_preview(problems: &[Problem]) -> Value {
  let problems = problems
    .iter()
    .map(|problem| match problem.path.as_str() {
      "" => labels(&problem.message),
      path => format!("{path}: {}", labels(&problem.message)),
    })
    .collect::<Vec<_>>();
  json!({ "problems": problems })
}

/// A text cut to a line's length.
pub fn short(text: &str) -> String {
  let line = text.lines().next().unwrap_or("").trim();
  let cut = line.chars().take(MAX_TEXT_CHARS).collect::<String>();
  if cut.len() < line.len() || text.trim().lines().count() > 1 { format!("{cut}…") } else { cut }
}

/// A field's value as a preview line shows it: texts quoted and cut short, columns by their names.
pub fn value(value: Option<&Value>) -> String {
  match value {
    None | Some(Value::Null) => "(none)".to_owned(),
    Some(Value::String(text)) => format!("“{}”", short(text)),
    Some(Value::Array(columns)) if columns.is_empty() => "(none)".to_owned(),
    Some(Value::Array(columns)) if columns.iter().all(|column| column.get("name").is_some()) => {
      columns.iter().map(|column| column["name"].as_str().unwrap_or("").to_owned()).collect::<Vec<_>>().join(" | ")
    }
    Some(other) => other.to_string(),
  }
}

/// Text with each `[label](infumap://<item_id>)` link as its label, for a plain line.
pub fn labels(text: &str) -> String {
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

// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Shared by live write preflight and the read-only migration inventory.

use serde_json::Value;

pub const VERSION: u64 = 2;
pub const TOOLS: [&str; 3] = ["infumap_add", "infumap_update", "infumap_work"];

pub fn obsolete(arguments: &Value) -> Option<(String, &'static str)> {
  // Give the specific repair before the version error. Simply adding the
  // version to a v1 request can turn positional cells into inline values.
  if let Some(issue) = check(arguments, "") {
    return Some(issue);
  }
  if arguments.get("version").and_then(Value::as_u64) != Some(VERSION) {
    let example = if arguments.get("changes").is_some() {
      r#"Review the original change and undo data. Use {"version":2,"changes":[{"item":"infumap://<item>","set":{"title":"New title"}}]}."#
    } else if arguments.get("action").is_some() {
      r#"Review the original selectors. Use {"version":2,"action":"apply","recipe":"infumap://<recipe>","container":"infumap://<table>","field":"Summary"}."#
    } else {
      r#"Review unnamed attachments first. They now appear inline. Use {"version":2,"additions":[{"at":{"attachTo":"infumap://<row>","field":"Summary"},"items":[{"type":"note","text":"Example"}]}]}."#
    };
    return Some(("version".into(), example));
  }
  None
}

fn check(value: &Value, path: &str) -> Option<(String, &'static str)> {
  let map = value.as_object()?;
  if map.get("action").and_then(Value::as_str) == Some("apply") {
    let retired = ["column", "table", "rows"].into_iter().find(|key| map.contains_key(*key));
    if retired.is_some() || map.get("field").and_then(Value::as_str).is_none_or(|s| s.trim().is_empty()) {
      return Some((
        retired.unwrap_or("field").into(),
        r#"Choose an output field and either a container or specific items. Use {"version":2,"action":"apply","recipe":"infumap://<recipe>","container":"infumap://<companies>","field":"Summary"}."#,
      ));
    }
  }
  for (key, value) in map {
    let prefix = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
    match key.as_str() {
      "at" | "moveTo" => {
        for key in ["column", "index"] {
          if value.get(key).is_some() {
            return Some((
              format!("{prefix}.{key}"),
              r#"Choose the field by name, for example {"attachTo":"infumap://<row>","field":"Rating"}. Omit field for a new unnamed attachment."#,
            ));
          }
        }
      }
      "set" | "undo" => {
        if let Some(issue) = check(value, &prefix) {
          return Some(issue);
        }
      }
      "additions" | "items" | "changes" | "attachments" | "columns" | "inputs" => {
        for (index, entry) in value.as_array().into_iter().flatten().enumerate() {
          let here = format!("{prefix}[{index}]");
          match key.as_str() {
            "inputs" if entry.get("cell").is_some() => {
              return Some((
                format!("{here}.cell"),
                r#"Choose {"attached":true} for the row or {"field":"Summary"} for a sibling."#,
              ));
            }
            "inputs" if entry.get("column").is_some() || entry.get("table").is_some() => {
              return Some((
                format!("{here}.column"),
                r#"Check coverage and use {"children":"infumap://<table>","field":"Summary"}."#,
              ));
            }
            "columns" if entry.get("field").is_some() => {
              return Some((format!("{here}.field"), r#"Use one field name, for example {"name":"Summary"}."#));
            }
            "attachments" if entry.is_null() => {
              return Some((
                here,
                r#"Omit missing values. Give populated cells a field, for example {"type":"note","field":"Country","text":"Japan"}."#,
              ));
            }
            _ => {
              if let Some(issue) = check(entry, &here) {
                return Some(issue);
              }
            }
          }
        }
      }
      _ => {}
    }
  }
  None
}

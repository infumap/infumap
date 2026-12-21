// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Shared by live write preflight and the read-only migration inventory.

use serde_json::Value;

pub const VERSION: u64 = 2;
pub const TOOLS: [&str; 5] = ["infumap_add", "infumap_import", "infumap_update", "infumap_apply", "infumap_work"];

pub fn obsolete(arguments: &Value) -> Option<(String, &'static str)> {
  // Give the specific repair before the version error. Simply adding the
  // version to a v1 request can turn positional cells into inline values.
  if let Some(issue) = check(arguments, "") {
    return Some(issue);
  }
  if arguments.get("version").and_then(Value::as_u64) != Some(VERSION) {
    let example = if arguments.get("changes").is_some() {
      r#"Review the original change and undo data. Use {"version":2,"changes":[{"item":"infumap://<item>","set":{"title":"New title"}}]}."#
    } else if arguments.get("at").is_some() && arguments.get("items").is_some() {
      r#"Use "version":2 with infumap_import. See the downloads topic in infumap_help."#
    } else if arguments.get("action").is_some() {
      r#"Review the original selectors. For example, use infumap_work with {"version":2,"action":"status","items":["infumap://<work>"]}."#
    } else if arguments.get("recipe").is_some() {
      APPLY_EXAMPLE
    } else {
      r#"Review unnamed attachments first. They now appear inline. Use {"version":2,"additions":[{"at":{"attachTo":"infumap://<row>","field":"Summary"},"items":[{"type":"note","text":"Example"}]}]}."#
    };
    return Some(("version".into(), example));
  }
  None
}

const APPLY_EXAMPLE: &str = r#"Use infumap_apply without "action", for example {"version":2,"recipe":"infumap://<recipe>","items":["infumap://<holder>"],"field":"Summary"}. For direct children replace "items" with "children":"infumap://<table>". If this chat lacks infumap_apply, start a new chat."#;

fn check(value: &Value, path: &str) -> Option<(String, &'static str)> {
  let map = value.as_object()?;
  let action = map.get("action").and_then(Value::as_str);
  // Only top-level work selectors changed. A recipe input can still read a single "item".
  if path.is_empty() {
    match action {
      Some("run" | "detach" | "status") if map.contains_key("container") => {
        return Some((
          "container".into(),
          r#"Use "children" for direct children only. Select each nested container separately. Add "field" or "instancesOf" to narrow the selection."#,
        ));
      }
      Some("run" | "detach" | "status") if map.contains_key("item") => {
        return Some((
          "item".into(),
          r#"Use "items":["infumap://<work>"] for exact work links. Use "instancesOf":"infumap://<recipe>" for a recipe's instances, with "children" to limit the location."#,
        ));
      }
      Some("fill" | "remove") if map.contains_key("item") => {
        return Some(("item".into(), r#"Use "items":["infumap://<work>"]. Fill takes exactly one source."#));
      }
      _ => {}
    }
  }
  if map.get("fromUrl").is_some_and(|url| !url.is_null()) {
    return Some((
      format!("{path}.fromUrl"),
      "Use infumap_import to save URLs. If this chat lacks infumap_import, start a new chat with writing enabled.",
    ));
  }
  if action == Some("apply") {
    return Some(("action".into(), APPLY_EXAMPLE));
  }
  if matches!(map.get("type").and_then(Value::as_str), Some("work" | "recipe")) {
    if map.contains_key("archetype") {
      return Some((
        format!("{path}.archetype"),
        r#"Use {"type":"work","recipe":"infumap://<recipe>"} for an instance. A reusable recipe defines its own settings."#,
      ));
    }
    if map.get("recipe").is_some_and(|v| v.is_boolean() || matches!(v.as_str(), Some("true" | "false"))) {
      return Some((
        format!("{path}.recipe"),
        r#"Use "type":"recipe" for a reusable recipe or "type":"work" for runnable work. Omit the boolean. "recipe" takes an existing recipe's link."#,
      ));
    }
    if map.contains_key("recipe") {
      if map.get("type").and_then(Value::as_str) == Some("recipe") {
        return Some((format!("{path}.recipe"), "A recipe must define its own settings. Omit the recipe link."));
      }
      for key in ["instruction", "inputs", "answer", "columns", "allowNotRelevant", "model"] {
        if map.contains_key(key) {
          return Some((
            format!("{path}.{key}"),
            r#"Use {"type":"work","recipe":"infumap://<recipe>"} for an instance or omit the recipe link and provide a standalone definition."#,
          ));
        }
      }
    }
  }
  if path.is_empty() && action.is_none() && map.contains_key("recipe") && !map.contains_key("type") {
    let retired = ["column", "table", "rows", "container"].into_iter().find(|key| map.contains_key(*key));
    if retired.is_some() || map.get("field").and_then(Value::as_str).is_none_or(|s| s.trim().is_empty()) {
      return Some((retired.unwrap_or("field").into(), APPLY_EXAMPLE));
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
      "additions" | "items" | "changes" | "attachments" | "columns" | "hiddenColumns" | "inputs" => {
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
            "columns" | "hiddenColumns" if entry.get("from").is_some() => {
              return Some((
                format!("{here}.from"),
                r#"Use names in "columns", starting with the row heading, e.g. ["Company","Summary"]. Use set.showColumn or set.hideColumn to change the view, or renameField to rename attachments."#,
              ));
            }
            "columns" | "hiddenColumns" if entry.get("field").is_some() => {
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

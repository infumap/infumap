// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! References for writing chats. A topic enters the conversation only when the model asks for it.

use serde_json::{Value, json};

use super::{OpenAiToolFunctionSpec, OpenAiToolSpec, tool_error_json};

pub(in crate::web::routes::command) const TOOL_NAME: &str = "infumap_help";

struct Topic {
  name: &'static str,
  covers: &'static str,
  text: &'static str,
}

// Use the same catalogue for discovery and lookup, including when downloads are unavailable.
fn topics(downloads: bool) -> impl Iterator<Item = Topic> {
  [
    Topic {
      name: "items",
      covers: "creating items, notes, files and attachments",
      text: include_str!("add/explanation.md"),
    },
    Topic {
      name: "placement",
      covers: "layouts, coordinates, dates and ordering",
      text: include_str!("help/placement.md"),
    },
    Topic { name: "appearance", covers: "toolbar settings and sizes", text: include_str!("help/appearance.md") },
    Topic { name: "tables", covers: "rows, fields, columns, rename and sort", text: include_str!("help/tables.md") },
    Topic {
      name: "update",
      covers: "edit, move, convert, trash and undo",
      text: include_str!("update/explanation.md"),
    },
    Topic {
      name: "recipes",
      covers: "create work or recipes, choose inputs, try one and apply",
      text: include_str!("work_explanation.md"),
    },
    Topic {
      name: "work",
      covers: "manage work, edit shared recipes and fill missing fields",
      text: include_str!("help/work.md"),
    },
  ]
  .into_iter()
  .chain(downloads.then_some(Topic {
    name: "downloads",
    covers: "save web pages and PDFs from URLs",
    text: concat!(include_str!("add/download_explanation.md"), "\n", include_str!("add/file_download_explanation.md")),
  }))
}

pub(in crate::web::routes::command) fn tool_spec(downloads: bool) -> OpenAiToolSpec {
  let names = topics(downloads).map(|topic| topic.name).collect::<Vec<_>>();
  let guide =
    topics(downloads).map(|topic| format!("{} ({})", topic.name, topic.covers)).collect::<Vec<_>>().join(", ");
  OpenAiToolSpec {
    tool_type: "function".to_owned(),
    function: OpenAiToolFunctionSpec {
      name: TOOL_NAME.to_owned(),
      description: "Look up Infumap write syntax and examples for one topic. Includes configured source ids for work."
        .to_owned(),
      parameters: json!({
        "type": "object",
        "properties": { "topic": { "type": "string", "enum": names, "description": guide } },
        "required": ["topic"],
        "additionalProperties": false
      }),
    },
  }
}

pub(in crate::web::routes::command) fn run(arguments: &Value, downloads: bool, config: &config::Config) -> String {
  if let Some(args) = arguments.as_object()
    && args.len() == 1
    && let Some(name) = arguments["topic"].as_str()
    && let Some(topic) = topics(downloads).find(|topic| topic.name == name)
  {
    let mut text = topic.text.trim().to_owned();
    if matches!(name, "recipes" | "work") {
      let mut sources = vec![crate::query_configuration::CAPABILITY_INFUMAP_DATA.to_owned()];
      let servers = crate::ai::inference::mcp::chat_tool_servers_from_config(config).unwrap_or_default();
      sources.extend(servers.into_iter().map(|server| server.id));
      text.push_str(&format!(
        "\n\nConfigured source ids for work are {}. MCP sources must advertise read-only tools at run time.",
        sources.join(", ")
      ));
    }
    return text;
  }
  let names = topics(downloads).map(|topic| topic.name).collect::<Vec<_>>().join(", ");
  tool_error_json(&format!(r#"Give one topic, e.g. {{"topic":"tables"}}. Available topics are {names}."#))
}

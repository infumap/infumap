// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Saved calls are evidence for manual repair, never a queue to replay.
//! Return locations and fixed advice only. Prompts, arguments, undo payloads
//! and tool results may all contain private item contents.

use std::io::{BufRead, BufReader};
use std::path::Path;

use infusdk::item::ItemType;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_uid};
use serde::Serialize;
use serde_json::Value;

use super::{LegacyLog, candidate::Gaps};
use crate::ai::artifact_paths::item_text_content_path;
use crate::ai::write_contract::{TOOLS, VERSION, obsolete};
use crate::util::mime::is_transcript_mime_type;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CallRepair<'a> {
  item_id: &'a Uid,
  path: String,
  advice: &'static str,
}

struct Inventory<'a> {
  item_id: &'a Uid,
  findings: Vec<CallRepair<'a>>,
}

impl Inventory<'_> {
  fn flag(&mut self, path: String, advice: &'static str) {
    self.findings.push(CallRepair { item_id: self.item_id, path, advice });
  }

  fn call(&mut self, path: &str, arguments: &Value) {
    if let Some((key, advice)) = obsolete(arguments) {
      self.flag(format!("{path}.{key}"), advice);
    }
  }

  fn text(&mut self, path: &str, text: &str) {
    // Only recognize complete JSON objects. A mention of "column" in
    // prose or in a note the model wrote is not enough to identify a call.
    let mut cursor = 0;
    while let Some(start) = text[cursor..].find('{') {
      let offset = cursor + start;
      let mut stream = serde_json::Deserializer::from_str(&text[offset..]).into_iter::<Value>();
      let Some(Ok(object)) = stream.next() else {
        cursor = offset + 1;
        continue;
      };
      cursor = offset + stream.byte_offset();
      let at = format!("{path}@{offset}");
      if object.get("additions").is_some()
        || object.get("changes").is_some()
        || matches!(object["action"].as_str(), Some("apply" | "edit" | "run" | "remove" | "fill" | "detach" | "status"))
      {
        self.call(&at, &object);
        continue;
      }
      // A saved instruction can contain just the work spec or a single
      // selector, without the enclosing call.
      if matches!(object["type"].as_str(), Some("work" | "recipe")) {
        self.call(&at, &serde_json::json!({"version": VERSION, "items":[object]}));
      } else if let Some(inputs) = object.get("inputs") {
        self.call(&at, &serde_json::json!({"version": VERSION, "inputs":inputs}));
      } else if object.get("cell").is_some()
        || object.get("column").is_some()
          && (object.get("index").is_some() || object.get("table").is_some() && object.get("action").is_none())
      {
        self.call(&at, &serde_json::json!({"version": VERSION, "inputs":[object]}));
      }
      if object["command"] == "fill-work-item" {
        self.flag(format!("{at}.command"), "Choose an output field and use Fill like this one.");
      }
      if matches!(
        object["command"].as_str(),
        Some("add-item" | "update-item" | "apply-recipe" | "fill-like" | "run-work-items" | "remap-column-inputs")
      ) && object["version"] != VERSION
      {
        self.flag(
          format!("{at}.version"),
          "Discard this queued command. Reload Infumap and reapply the edit after reviewing fields.",
        );
      }
      if let Some(changes) = object["changed"].as_array() {
        for (index, change) in changes.iter().enumerate() {
          if let Some(undo) = change.get("undo")
            && object["version"] == VERSION
          {
            self
              .call(&format!("{at}.changed[{index}].undo"), &serde_json::json!({"version": VERSION, "changes":[undo]}));
          } else if change.get("undo").is_some() {
            self.flag(
              format!("{at}.changed[{index}].undo"),
              "Read the current items and rebuild this undo as a version 2 change.",
            );
          }
        }
      }
      if object.get("undo").is_some() && object["version"] != VERSION {
        self.flag(format!("{at}.undo"), "Review the original undo before creating a version 2 change.");
      }
      if object["name"].as_str().is_some_and(|name| TOOLS.contains(&name)) {
        self.arguments(&at, &object["arguments"]);
      }
    }
  }

  fn arguments(&mut self, path: &str, arguments: &Value) {
    match arguments {
      Value::String(raw) => match serde_json::from_str(raw) {
        Ok(value) => self.call(path, &value),
        Err(_) => self.flag(path.to_owned(), "Incomplete write arguments. Check the original chat."),
      },
      value => self.call(path, value),
    }
  }

  fn transcript(&mut self, path: &Path, saved: bool, gaps: &mut Gaps<'_>) -> InfuResult<()> {
    let file = match std::fs::File::open(path) {
      Ok(file) => file,
      Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
        if saved {
          self.flag("transcript".into(), "No local transcript copy. Review the saved chat before reusing its calls.");
        }
        return Ok(());
      }
      Err(error) => return Err(error.into()),
    };
    for (index, line) in BufReader::new(file).split(b'\n').enumerate() {
      let path = format!("transcript[{}]", index + 1);
      let line = line?;
      gaps.check_text(&String::from_utf8_lossy(&line), self.item_id);
      let Ok(record) = serde_json::from_slice::<Value>(&line) else {
        self.flag(path, "Could not inspect this transcript record. Review it manually.");
        continue;
      };
      if let Some(tools) = record["setup"]["tools"].as_array() {
        for (i, tool) in tools.iter().enumerate() {
          let function = &tool["function"];
          if function["name"].as_str().is_some_and(|name| TOOLS.contains(&name))
            && function["parameters"]["properties"]["version"]["enum"][0] != VERSION
          {
            self.flag(
              format!("{path}.setup.tools[{i}]"),
              "This chat pins an older write tool. Start a new chat for writes.",
            );
          }
        }
      }
      let message = &record["message"];
      if let Some(calls) = message["toolCalls"].as_array() {
        for (i, call) in calls.iter().enumerate() {
          let function = &call["function"];
          if function["name"].as_str().is_some_and(|name| TOOLS.contains(&name)) {
            self.arguments(&format!("{path}.message.toolCalls[{i}].function.arguments"), &function["arguments"]);
          }
        }
      }
      for (key, value) in [
        ("content", &record["content"]),
        ("setup.systemPrompt", &record["setup"]["systemPrompt"]),
        ("message.content", &message["content"]),
      ] {
        if let Some(text) = value.as_str() {
          self.text(&format!("{path}.{key}"), text);
        }
      }
    }
    Ok(())
  }
}

impl LegacyLog {
  pub(super) fn call_repairs(&self, source: &Path, gaps: &mut Gaps<'_>) -> InfuResult<Vec<CallRepair<'_>>> {
    let mut repairs = Vec::new();
    let mut items = self.items.values().collect::<Vec<_>>();
    items.sort_unstable_by_key(|item| &item.id);
    for item in items {
      let mut inventory = Inventory { item_id: &item.id, findings: Vec::new() };
      if let Some(instruction) = item.work.as_ref().and_then(|w| w.instruction.as_deref()) {
        inventory.text("instruction", instruction);
      }
      // Prompt and skill blocks may be linked from anywhere in the account.
      if item.item_type == ItemType::Note {
        if let Some(text) = &item.title {
          inventory.text("title", text);
        }
        if let Some(text) = &item.text {
          inventory.text("text", text);
        }
      }
      let saved = item.mime_type.as_deref().is_some_and(is_transcript_mime_type);
      if (item.item_type == ItemType::Search || saved) && is_uid(&item.id) && is_uid(&item.owner_id) {
        // An arbitrary copy of items.json must not cause us to inspect a
        // different account's chats. Only use the matching sibling tree.
        let account = source
          .parent()
          .filter(|dir| dir.file_name().and_then(|name| name.to_str()) == Some(&format!("user_{}", item.owner_id)));
        if let Some(dir) = account {
          let path = if saved {
            let root = dir.parent().and_then(Path::to_str).ok_or("Invalid account directory.")?;
            item_text_content_path(root, &item.owner_id, &item.id)?
          } else {
            dir.join("chats").join(format!("{}.chat", item.id))
          };
          inventory.transcript(&path, saved, gaps)?;
        } else {
          inventory.flag("transcript".into(), "Check this chat separately. The log was outside its account directory.");
        }
      }
      repairs.extend(inventory.findings);
    }
    Ok(repairs)
  }
}

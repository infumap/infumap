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

//! `infumap_update`: changes to existing items, in the add tool's terms. A call is a list of changes, each naming an
//! item, with the fields to `set` and the fields to `clear`. Everything is checked before anything is written, and
//! reversible changes come back with an `undo`.
//!
//! Offered with `infumap_add` under the `infumap_write` capability.

mod current;
mod plan;
mod spec;
mod write;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infusdk::item::{Item, ItemType, RelationshipToParent};
use infusdk::util::uid::Uid;
use serde_json::{Value, json};

use super::access::Grant;
use super::add::{problems_json, write_activity};
use super::container_fragments::{children_order, is_tabular, item_label};
use super::preview::{Entry, preview_json, problems_preview, value};
use super::{OpenAiToolFunctionSpec, OpenAiToolSpec};
use crate::storage::db::Db;
use crate::web::routes::command::scope::ResolvedScope;
pub(super) use plan::{UpdatePlan, plan_work_trash};
use spec::parse_call;
use write::execute;
pub(super) use write::{Done, write_plan};

/// An item's fields as a change, `{"item": …, "set": {…}}`, for a read with `"fields": true`; None for an item no change
/// can be made to.
pub(super) fn item_fields(db: &Db, item: &Item) -> Option<Value> {
  if !current::changeable(item.item_type) {
    return None;
  }
  let parent = item.parent_id.as_ref().and_then(|id| db.item.get(id).ok());
  let dock_page_id = db.user.get(&item.owner_id).map(|user| user.dock_page_id.clone()).unwrap_or_default();
  Some(current::item_fields(item, parent, &dock_page_id))
}

pub(super) const TOOL_NAME: &str = "infumap_update";

/// Loose, as add's is: the call is checked strictly when it runs, with every problem at its path.
pub(super) fn tool_spec() -> OpenAiToolSpec {
  OpenAiToolSpec {
    tool_type: "function".to_owned(),
    function: OpenAiToolFunctionSpec {
      name: TOOL_NAME.to_owned(),
      description: "Edit, move, convert or trash items. Use infumap_help for update or tables examples. \
        Validation errors prevent the whole call. Reversible changes include an undo."
        .to_owned(),
      parameters: json!({
        "type": "object",
        "properties": {
          "changes": {
            "type": "array",
            "minItems": 1,
            "items": {
              "type": "object",
              "properties": {
                "item": { "type": "string", "description": "The item's infumap:// link." },
                "set": { "type": "object", "description": "Properties to change. For column edits, give the full visible list in \"columns\", row heading first. Omitted fields become hidden." },
                "renameField": {
                  "type": "object",
                  "description": "Rename a field column and matching attachments on direct rows. Use alone in a call. No automatic undo.",
                  "properties": {
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "includeLinks": { "type": "boolean", "description": "Include editable linked rows you own. Default false." }
                  },
                  "required": ["from", "to"],
                  "additionalProperties": false
                },
                "clear": { "type": "array", "items": { "type": "string" }, "description": "Optional properties to remove." },
                "moveTo": super::fields::destination_schema(true),
                "trash": { "type": "boolean", "description": "true to move the item to the trash." },
                "convertTo": {
                  "type": "string",
                  "enum": ["page", "table", "composite"],
                  "description": "The type to convert the item to: a table-layout page and a table, a document page \
                    and a composite, convert to each other."
                }
              },
              "required": ["item"],
              "additionalProperties": false
            }
          }
        },
        "required": ["changes"],
        "additionalProperties": false
      }),
    },
  }
}

/// The activity line for a call's result, and the part of the result to show.
pub(super) fn activity(result: &str) -> (String, Value) {
  write_activity(result, "Nothing changed", "changed")
}

/// A move replaces these fields. Size can change independently.
const PLACE: &[&str] = &["x", "y", "date", "endDate", "pinned"];

/// What a call would change, for the user to approve: planned as it would run, without writing anything. Each change
/// is the item's fields as a `fields` read gives them, before and after, where they differ, and where it goes.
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
  let Some(user) = db.user.get(user_id) else { return problems_preview(&[]) };
  let new = plan.items.iter().map(|(_, item)| (&item.id, item)).chain(plan.created.iter().map(|item| (&item.id, item)));
  let new = new.collect::<HashMap<_, _>>();
  let created = plan.created.iter().map(|item| &item.id).collect::<HashSet<_>>();
  let find = |id: &Uid| new.get(id).copied().or_else(|| db.item.get(id).ok());
  let place = |id: Option<&Uid>| match id {
    Some(id) if *id == user.trash_page_id => "the trash".to_owned(),
    Some(id) if created.contains(id) => "a new composite".to_owned(),
    Some(id) => find(id).map_or_else(|| "its container".to_owned(), item_label),
    None => "its container".to_owned(),
  };
  let fields = |item: &Item| {
    let parent = item.parent_id.as_ref().and_then(find);
    match current::item_fields(item, parent, &user.dock_page_id) {
      Value::Object(mut map) => map.remove("set").and_then(|set| set.as_object().cloned()).unwrap_or_default(),
      _ => Default::default(),
    }
  };
  let mut entries = Vec::new();
  for changed in &plan.changed {
    let Ok(old) = db.item.get(&changed.item_id) else { continue };
    let mut lines = Vec::new();
    match new.get(&changed.item_id) {
      None => lines.push("its items join the composite below the item, and it is deleted".to_owned()),
      Some(_) if changed.trashed => lines.push(format!("to the trash, from {}", place(old.parent_id.as_ref()))),
      Some(item) => {
        let converted = old.item_type != item.item_type;
        if converted {
          lines.push(format!("converted from {} to {}", old.item_type.as_str(), item.item_type.as_str()));
        }
        let moved = old.parent_id != item.parent_id || old.relationship_to_parent != item.relationship_to_parent;
        if moved {
          let (from, to) = (place(old.parent_id.as_ref()), place(item.parent_id.as_ref()));
          lines.push(match item.relationship_to_parent {
            RelationshipToParent::Attachment => format!("moved from {from}, attached to {to}"),
            _ => format!("moved from {from} to {to}"),
          });
        } else if old.ordering != item.ordering {
          lines.push(format!("moved to another place in {}", place(item.parent_id.as_ref())));
        }
        if let Some(field) = &changed.field {
          lines.push(format!("Output field {field:?}"));
        }
        let (was, now) = (fields(old), fields(item));
        let names = was.keys().chain(now.keys().filter(|name| !was.contains_key(*name))).collect::<Vec<_>>();
        for name in names {
          let both = was.contains_key(name) && now.contains_key(name);
          let replaced = (moved || converted) && PLACE.contains(&name.as_str());
          if replaced || (converted && !both) || was.get(name) == now.get(name) {
            continue;
          }
          if name == "sort"
            && is_tabular(item)
            && let Some(order) = children_order(item)
          {
            lines.push(format!("sort: {} → {order}", children_order(old).unwrap_or_default()));
          } else if matches!(name.as_str(), "columns" | "hiddenColumns") && both {
            let label = if name == "columns" { "Visible columns" } else { "Hidden columns" };
            let before = value(was.get(name));
            let after = value(now.get(name));
            if let (Value::Array(previous), Value::Array(current)) = (&was[name], &now[name])
              && previous.len() == current.len()
              && previous.iter().zip(current).all(|(old, new)| old["name"] == new["name"])
            {
              // The names alone would make a resize or an alignment change look like a no-op.
              let settings = |col: &Value| format!("{} blocks, {}", col["w"], col["align"].as_str().unwrap_or("left"));
              for (old, new) in previous.iter().zip(current) {
                if old != new {
                  lines.push(format!("{}: {} → {}", new["name"], settings(old), settings(new)));
                }
              }
            } else {
              lines.push(format!("{label}: {before} → {after}"));
            }
          } else {
            lines.push(format!("{name}: {} → {}", value(was.get(name)), value(now.get(name))));
          }
        }
        if lines.is_empty() {
          lines.push("nothing that shows changes".to_owned());
        }
      }
    }
    entries.push(Entry { label: item_label(old), lines });
  }
  let mut preview = preview_json(&plan.summary, entries, &plan.warnings);
  if let Some(token) = plan.rename_token {
    preview["renameToken"] = Value::String(token);
  }
  preview
}

/// Runs a call: its result, or its problems, as JSON for the model, and the items it made pages, by converting them,
/// which the chat may then fill (see `Grant`): what was in reach before a conversion would otherwise fall out of it.
#[cfg(test)]
pub(super) async fn run(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  granted: &HashSet<Uid>,
  arguments: &Value,
) -> (String, Vec<Uid>) {
  run_with_approval(db, user_id, scope, granted, arguments, None).await
}

pub(super) async fn run_with_approval(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  granted: &HashSet<Uid>,
  arguments: &Value,
  approved_rename: Option<&str>,
) -> (String, Vec<Uid>) {
  let call = match parse_call(arguments) {
    Ok(call) => call,
    Err(problems) => return (problems_json(&problems).to_string(), vec![]),
  };
  let grant = Grant { user_id, scope, granted };
  let done = {
    let mut db = db.lock().await;
    execute(&mut db, &grant, &call, approved_rename).await
  };
  let result = match done {
    Ok(Ok(done)) => {
      let plan = done.finish();
      let made_pages =
        plan.items.iter().filter(|(old, new)| old.item_type != ItemType::Page && new.item_type == ItemType::Page);
      let created_pages = plan.created.iter().filter(|item| item.item_type == ItemType::Page);
      let pages = made_pages.map(|(_, new)| new.id.clone()).chain(created_pages.map(|item| item.id.clone())).collect();
      return (plan.result_json().to_string(), pages);
    }
    Ok(Err(problems)) => problems_json(&problems).to_string(),
    Err(e) => json!({
      "error": format!(
        "Writing failed part way, so some of the changes may have been made: {e}. Read the items before trying again."
      )
    })
    .to_string(),
  };
  (result, vec![])
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::storage::db::container_sync::ContainerSyncLookup;
  use crate::web::routes::command::scope::resolve_item_scope;
  use crate::web::routes::command::scope::test_db::TestDb;
  use crate::web::routes::command::workspace_tools::access::pages_below;
  use infusdk::item::{
    ArrangeAlgorithm, CompositeFlags, DividerDirection, Item, ItemIconMode, ItemType, NoteFlags, NoteUrl, PinnedTo,
    RatingType, RelationshipToParent, TableColumn, TableFlags,
  };
  use infusdk::util::geometry::{Dimensions, GRID_SIZE, Vector};
  use infusdk::web::WebApiJsonSerializable;
  use serde_json::json;

  fn link(id: &Uid) -> String {
    format!("infumap://{id}")
  }

  struct Fixture {
    db: Arc<tokio::sync::Mutex<Db>>,
    user_id: Uid,
    _dir: Box<dyn std::any::Any>,
  }

  impl Fixture {
    async fn new(build: impl AsyncFnOnce(&mut TestDb)) -> Fixture {
      let mut t = TestDb::new().await;
      build(&mut t).await;
      let TestDb { db, user_id, dir, .. } = t;
      Fixture { db: Arc::new(tokio::sync::Mutex::new(db)), user_id, _dir: Box::new(dir) }
    }

    /// In a chat limited to the home page, so to everything below it, with every page below it granted, so it may
    /// write anywhere below it.
    async fn call(&self, arguments: Value) -> Value {
      let (scope, granted) = {
        let db = self.db.lock().await;
        let home = db.user.get(&self.user_id).unwrap().home_page_id.clone();
        (resolve_item_scope(&db, &self.user_id, std::slice::from_ref(&home)).unwrap(), pages_below(&db, &home))
      };
      self.call_with(Some(&scope), &granted, arguments).await
    }

    async fn call_with(&self, scope: Option<&ResolvedScope>, granted: &HashSet<Uid>, arguments: Value) -> Value {
      serde_json::from_str(&run(&self.db, &self.user_id, scope, granted, &arguments).await.0).unwrap()
    }

    async fn item(&self, id: &Uid) -> Item {
      self.db.lock().await.item.get(id).unwrap().clone()
    }

    /// Sends back every change's `undo`, in reverse order.
    async fn undo(&self, result: &Value) -> Value {
      let mut undos =
        result["changed"].as_array().unwrap().iter().map(|changed| changed["undo"].clone()).collect::<Vec<_>>();
      undos.reverse();
      self.call(json!({ "changes": undos })).await
    }
  }

  /// An item as stored, without the date a change stamps.
  fn stored(item: &Item) -> Value {
    let mut json = Value::Object(item.to_api_json().unwrap());
    json.as_object_mut().unwrap().remove("lastModifiedDate");
    json
  }

  fn problems(result: &Value) -> Vec<(String, String, String)> {
    let code = result["error"].as_str().unwrap_or_default().to_owned();
    result["problems"]
      .as_array()
      .unwrap_or_else(|| panic!("no problems: {result}"))
      .iter()
      .map(|problem| {
        (
          problem["code"].as_str().map_or_else(|| code.clone(), str::to_owned),
          problem["path"].as_str().unwrap().to_owned(),
          problem["message"].as_str().unwrap().to_owned(),
        )
      })
      .collect()
  }

  async fn spatial_page(t: &mut TestDb, parent: &Uid, title: &str) -> Uid {
    let page = t.page(parent, title).await;
    let mut item = t.db.item.get(&page).unwrap().clone();
    item.arrange_algorithm = Some(ArrangeAlgorithm::SpatialStretch);
    t.db.item.update(&item).await.unwrap();
    page
  }

  async fn file(t: &mut TestDb, parent: &Uid, title: &str, mime_type: &str) -> Uid {
    let mut item = Item::new_text(
      parent,
      vec![],
      Vector { x: 0, y: 0 },
      8 * GRID_SIZE,
      RelationshipToParent::Child,
      title,
      mime_type,
      10,
    );
    if mime_type == "application/pdf" {
      item.item_type = ItemType::File;
    }
    t.add(item).await
  }

  impl Fixture {
    async fn preview(&self, arguments: Value) -> Value {
      let db = self.db.lock().await;
      let home = db.user.get(&self.user_id).unwrap().home_page_id.clone();
      let scope = resolve_item_scope(&db, &self.user_id, std::slice::from_ref(&home)).unwrap();
      preview(&db, &self.user_id, Some(&scope), &pages_below(&db, &home), &arguments)
    }
  }

  #[tokio::test]
  async fn the_preview_says_what_would_change_and_changes_nothing() {
    let (mut trip, mut ideas, mut a, mut b, mut c, mut hotels) = Default::default();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      trip = t.page(&home, "Trip").await;
      ideas = t.page(&home, "Ideas").await;
      a = t.note(&trip, "A", RelationshipToParent::Child).await;
      b = t.note(&trip, "B", RelationshipToParent::Child).await;
      c = t.note(&trip, "C", RelationshipToParent::Child).await;
      hotels = t.page(&home, "Hotels").await;
      let mut item = t.db.item.get(&hotels).unwrap().clone();
      item.arrange_algorithm = Some(ArrangeAlgorithm::Table);
      t.db.item.update(&item).await.unwrap();
    })
    .await;
    let before = [&trip, &ideas, &a, &b, &c, &hotels].map(|id| f.db.try_lock().unwrap().item.get(id).unwrap().clone());
    let preview = f
      .preview(json!({"changes": [
        {"item": link(&a), "set": {"text": "Alpha\nsecond line"}},
        {"item": link(&b), "moveTo": {"into": link(&ideas)}},
        {"item": link(&c), "trash": true},
        {"item": link(&hotels), "convertTo": "table"},
      ]}))
      .await;
    assert!(preview.get("problems").is_none(), "{preview}");
    // Links in the summary become their labels: the preview is read by a person, not the model.
    assert!(!preview["summary"].as_str().unwrap().contains("infumap://"), "{preview}");
    let entries = preview["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 4, "{preview}");
    assert_eq!(entries[0], json!({"label": "A", "lines": ["text: “A” → “Alpha…”"]}));
    assert_eq!(entries[1], json!({"label": "B", "lines": ["moved from Trip to Ideas"]}));
    assert_eq!(entries[2], json!({"label": "C", "lines": ["to the trash, from Trip"]}));
    assert_eq!(entries[3]["label"], "Hotels");
    assert_eq!(entries[3]["lines"][0], "converted from page to table");
    for (item, was) in [&trip, &ideas, &a, &b, &c, &hotels].iter().zip(before) {
      assert_eq!(stored(&f.item(item).await), stored(&was));
    }

    let refused = f
      .preview(json!({"changes": [{"item": link(&a), "set": {"text": "D"}}, {"item": link(&b), "set": {"x": 1}}]}))
      .await;
    assert_eq!(refused.as_object().unwrap().keys().collect::<Vec<_>>(), ["problems"], "{refused}");
    assert!(refused["problems"][0].as_str().unwrap().starts_with("changes[1].set"), "{refused}");
    assert!(f.preview(json!({"changes": "no"})).await["problems"].as_array().is_some());
  }

  #[tokio::test]
  async fn titles_change_and_the_undo_puts_them_back() {
    let (mut page, mut pdf, mut text) = Default::default();
    let f = Fixture::new(async |t| {
      page = t.page(&t.home_id.clone(), "Press releases").await;
      pdf = file(t, &page, "Acme expands into Europe.pdf", "application/pdf").await;
      text = file(t, &page, "notes.md", "text/markdown").await;
    })
    .await;
    let before = (stored(&f.item(&pdf).await), stored(&f.item(&text).await));
    let result = f
      .call(json!({"changes": [
        {"item": link(&pdf), "set": {"title": "20240312_Acme expands into Europe.pdf"}},
        {"item": link(&text), "set": {"title": "notes.txt", "type": "text"}},
      ]}))
      .await;
    assert_eq!(result["summary"], format!("Changed 2 items in [Press releases]({}).", link(&page)));
    assert_eq!(
      result["changed"][0],
      json!({"path": "changes[0]", "undo": {"item": link(&pdf), "set": {"title": "Acme expands into Europe.pdf"}}})
    );
    // The stored type was set from the old name, and doesn't follow.
    assert_eq!(result["warnings"].as_array().unwrap().len(), 1, "{result}");
    assert!(result["warnings"][0].as_str().unwrap().starts_with("changes[1]: the file name's extension changed"));
    assert_eq!(f.item(&pdf).await.title.as_deref(), Some("20240312_Acme expands into Europe.pdf"));
    assert_eq!(f.item(&text).await.mime_type.as_deref(), Some("text/markdown"));

    let undone = f.undo(&result).await;
    assert!(undone.get("error").is_none(), "{undone}");
    assert_eq!((stored(&f.item(&pdf).await), stored(&f.item(&text).await)), before);
  }

  #[tokio::test]
  async fn undo_preserves_literal_markdown_in_bookmark_titles_and_parentheses_in_urls() {
    let mut bookmark = Uid::default();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      bookmark = t
        .note_with(&home, "*Site*", |item| {
          item.urls = Some(vec![NoteUrl { start: 0, end: 6, url: "https://example.org/Site_(film)".into() }]);
        })
        .await;
    })
    .await;
    let before = stored(&f.item(&bookmark).await);
    let result = f.call(json!({"changes": [{"item": link(&bookmark), "set": {"text": "New"}}]})).await;
    assert_eq!(result["changed"][0]["undo"]["set"], json!({"text": r"[\*Site\*](https://example.org/Site_(film))"}));
    assert!(result.get("warnings").is_none(), "{result}");
    f.undo(&result).await;
    assert_eq!(stored(&f.item(&bookmark).await), before);
  }

  #[tokio::test]
  async fn note_links_are_part_of_the_text_when_editing_and_undoing() {
    let (mut home, mut note, mut linked) = Default::default();
    let f = Fixture::new(async |t| {
      home = t.home_id.clone();
      note = t
        .note_with(&home, "Kyoto Inn", |item| {
          item.inline_marks = Some(vec![0, 5, 1]);
        })
        .await;
      linked = t.note(&home, "Site", RelationshipToParent::Child).await;
    })
    .await;
    let before = stored(&f.item(&note).await);
    let result = f
      .call(json!({"changes": [
        {"item": link(&note), "set": {"text": "Gion *House*, [map](https://map.example)", "style": "heading2"}},
        {"item": link(&linked), "set": {"text": "[Site](https://site.example)"}},
      ]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(
      result["changed"][0]["undo"],
      json!({"item": link(&note), "set": {"style": "paragraph", "text": "**Kyoto** Inn"}})
    );
    assert_eq!(result["changed"][1]["undo"], json!({"item": link(&linked), "set": {"text": "Site"}}));
    let changed = f.item(&note).await;
    assert_eq!(changed.title.as_deref(), Some("Gion House, map"));
    assert_eq!(changed.flags, Some(NoteFlags::Heading2.bits()));
    assert_eq!(changed.urls.as_ref().unwrap()[0].url, "https://map.example");
    let site = f.item(&linked).await;
    assert_eq!((site.urls.as_ref().unwrap()[0].start, site.urls.as_ref().unwrap()[0].end), (0, 4));

    let restyled = f.call(json!({"changes": [{"item": link(&linked), "set": {"style": "heading1"}}]})).await;
    assert_eq!(f.item(&linked).await.urls, site.urls);
    f.undo(&restyled).await;

    let unlinked = f.call(json!({"changes": [{"item": link(&linked), "set": {"text": "Site"}}]})).await;
    assert_eq!(unlinked["changed"][0]["undo"]["set"], json!({"text": "[Site](https://site.example)"}));
    assert!(f.item(&linked).await.urls.as_ref().unwrap().is_empty());
    f.undo(&unlinked).await;
    assert_eq!(stored(&f.item(&linked).await), stored(&site));

    let replaced =
      f.call(json!({"changes": [{"item": link(&linked), "set": {"text": "See [x](https://x.example)"}}]})).await;
    assert_eq!(f.item(&linked).await.urls, Some(vec![NoteUrl { start: 4, end: 5, url: "https://x.example".into() }]));
    f.undo(&replaced).await;
    assert_eq!(stored(&f.item(&linked).await), stored(&site));
    let found = problems(&f.call(json!({"changes": [{"item": link(&note), "set": {"text": "# Title"}}]})).await);
    assert_eq!(found[0].1, "changes[0].set.text");
    let found = problems(
      &f.call(json!({"changes": [
        {"item": link(&note), "set": {"url": "https://site.example"}},
        {"item": link(&linked), "clear": ["url"]}
      ]}))
      .await,
    );
    assert_eq!(found[0].1, "changes[0].set.url");
    assert_eq!(found[1].1, "changes[1].clear[0]");
    assert_eq!(stored(&f.item(&linked).await), stored(&site));

    f.undo(&result).await;
    assert!(f.item(&linked).await.urls.as_ref().unwrap().is_empty());
    assert_eq!(stored(&f.item(&note).await), before);

    // Literal * and [ in the old text are escaped, so the undo doesn't turn them into formatting.
    f.call(json!({"changes": [{"item": link(&note), "set": {"text": "a\\*b\\* [c]"}}]})).await;
    assert_eq!(f.item(&note).await.title.as_deref(), Some("a*b* [c]"));
    let result = f.call(json!({"changes": [{"item": link(&note), "set": {"text": "plain"}}]})).await;
    assert_eq!(result["changed"][0]["undo"]["set"]["text"], "a\\*b\\* \\[c\\]");
    f.undo(&result).await;
    assert_eq!(f.item(&note).await.title.as_deref(), Some("a*b* [c]"));
  }

  #[tokio::test]
  async fn spatial_positions_and_sizes_come_back_with_geometry() {
    let (mut canvas, mut list, mut note, mut other, mut listed, mut table) = Default::default();
    let f = Fixture::new(async |t| {
      canvas = spatial_page(t, &t.home_id.clone(), "Canvas").await;
      list = t.page(&t.home_id.clone(), "List").await;
      note = t.note(&canvas, "Kyoto", RelationshipToParent::Child).await;
      other = t
        .note_with(&canvas, "Budget", |item| item.spatial_position_gr = Some(Vector { x: 10 * GRID_SIZE, y: 0 }))
        .await;
      listed = t.note(&list, "Listed", RelationshipToParent::Child).await;
      table = t
        .add(Item::new_table(
          &canvas,
          vec![],
          Vector { x: 0, y: 20 * GRID_SIZE },
          10 * GRID_SIZE,
          4 * GRID_SIZE,
          RelationshipToParent::Child,
          "Inns",
          TableFlags::None,
          vec![TableColumn { width_gr: 10 * GRID_SIZE, name: "Inn".to_owned(), align: None }],
          1,
          "",
        ))
        .await;
    })
    .await;
    let before = (stored(&f.item(&note).await), stored(&f.item(&table).await));
    let result = f
      .call(json!({"changes": [
        {"item": link(&note), "set": {"x": 9, "y": 0, "w": 6, "h": 3}},
        {"item": link(&table), "set": {"h": 8}},
      ]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["changed"][0]["geometry"], "@9,0 6×3");
    assert_eq!(result["changed"][0]["undo"]["set"], json!({"x": 0.0, "y": 0.0, "w": 1.0}));
    assert_eq!(result["changed"][0]["undo"]["clear"], json!(["h"]));
    assert_eq!(
      result["warnings"],
      json!([format!("changes[0]: may overlap [Budget]({}) (text heights are estimates).", link(&other))])
    );
    let moved = f.item(&note).await;
    assert_eq!(moved.spatial_position_gr, Some(Vector { x: 9 * GRID_SIZE, y: 0 }));
    assert_ne!(moved.flags.unwrap() & NoteFlags::ExplicitHeight.bits(), 0, "fixed height");
    assert_eq!(f.item(&table).await.spatial_height_gr, Some(8 * GRID_SIZE));
    f.undo(&result).await;
    assert_eq!((stored(&f.item(&note).await), stored(&f.item(&table).await)), before);

    let found = problems(&f.call(json!({"changes": [{"item": link(&listed), "set": {"x": 1, "w": 4}}]})).await);
    assert_eq!(found.len(), 1);
    assert_eq!(
      found[0].2,
      format!("This item is on [List]({}), which shows its items in order. Omit \"x\".", link(&list))
    );
    let found = problems(&f.call(json!({"changes": [{"item": link(&note), "set": {"x": -1}}]})).await);
    assert_eq!(found[0].2, "\"x\" is in blocks, from 0 to 1000.");
  }

  #[tokio::test]
  async fn undo_restores_fixed_and_automatic_height_when_moving_back_to_a_grid() {
    let (mut grid, mut canvas, mut fixed, mut auto) = Default::default();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      canvas = spatial_page(t, &home, "Canvas").await;
      grid = t.page(&home, "Grid").await;
      let mut page = t.db.item.get(&grid).unwrap().clone();
      page.arrange_algorithm = Some(ArrangeAlgorithm::Grid);
      t.db.item.update(&page).await.unwrap();
      fixed = t
        .note_with(&grid, "Fixed", |item| {
          item.spatial_width_gr = Some(6 * GRID_SIZE);
          item.spatial_height_gr = Some(2 * GRID_SIZE);
          item.flags = Some(NoteFlags::ExplicitHeight.bits());
        })
        .await;
      auto = t.note(&grid, "Auto", RelationshipToParent::Child).await;
    })
    .await;
    let read = async |id: &Uid| {
      let item = f.item(id).await;
      assert_eq!(item.parent_id.as_ref(), Some(&grid));
      item_fields(&*f.db.lock().await, &item).unwrap()
    };
    let before = (read(&fixed).await, read(&auto).await);
    assert_eq!(before.0["set"]["w"], 6.0);
    assert_eq!(before.0["set"]["h"], 2.0);
    assert!(before.1["set"].get("h").is_none());

    let change = json!({"changes": [
      {"item": link(&fixed), "moveTo": {"into": link(&canvas)}, "set": {"x": 1, "y": 3, "w": 12, "h": 5}},
      {"item": link(&auto), "moveTo": {"into": link(&canvas)}, "set": {"x": 1, "y": 9, "w": 10, "h": 4}}
    ]});
    let preview = f.preview(change.clone()).await;
    assert!(preview["entries"][1]["lines"].as_array().unwrap().contains(&json!("h: (none) → 4.0")), "{preview}");
    let moved = f.call(change).await;
    assert!(moved.get("error").is_none(), "{moved}");
    let undone = f.undo(&moved).await;
    assert!(undone.get("error").is_none(), "{undone}");
    assert_eq!((read(&fixed).await, read(&auto).await), before);

    let cleared = f.call(json!({"changes": [{"item": link(&fixed), "clear": ["h"]}]})).await;
    assert!(read(&fixed).await["set"].get("h").is_none());
    let undone = f.undo(&cleared).await;
    assert!(undone.get("error").is_none(), "{undone}");
    assert_eq!(read(&fixed).await, before.0);
  }

  #[tokio::test]
  async fn resizing_a_table_link_changes_only_the_link() {
    let (mut table, mut placement) = Default::default();
    let f = Fixture::new(async |t| {
      let list = t.page(&t.home_id.clone(), "List").await;
      table = hotels(t).await;
      placement = t.link(&list, &table).await;
    })
    .await;
    let before = stored(&f.item(&placement).await);
    let original = stored(&f.item(&table).await);
    let resized = f.call(json!({"changes": [{"item": link(&placement), "set": {"w": 12, "h": 8}}]})).await;
    assert!(resized.get("error").is_none(), "{resized}");
    let item = f.item(&placement).await;
    let fields = item_fields(&*f.db.lock().await, &item).unwrap();
    assert_eq!(fields["set"]["w"], 12.0);
    assert_eq!(fields["set"]["h"], 8.0);
    assert_eq!(stored(&f.item(&table).await), original);
    f.undo(&resized).await;
    assert_eq!(stored(&f.item(&placement).await), before);
  }

  #[tokio::test]
  async fn tables_can_be_resized_on_ordered_pages_and_undo_restores_their_size_after_a_move() {
    let (mut home, mut list, mut table) = Default::default();
    let f = Fixture::new(async |t| {
      home = t.home_id.clone();
      list = t.page(&home, "List").await;
      table = hotels(t).await;
    })
    .await;
    let change = json!({"changes": [{
      "item": link(&table), "moveTo": {"into": link(&list)}, "set": {"w": 18, "h": 10, "pinned": "top"}
    }]});
    let preview = f.preview(change.clone()).await;
    let lines = preview["entries"][0]["lines"].as_array().unwrap();
    assert!(lines.contains(&json!("w: 16.0 → 18.0")) && lines.contains(&json!("h: 6.0 → 10.0")), "{preview}");
    let result = f.call(change).await;
    assert!(result.get("error").is_none(), "{result}");
    let item = f.item(&table).await;
    let fields = item_fields(&*f.db.lock().await, &item).unwrap();
    let set = &fields["set"];
    assert_eq!(set["w"], 18.0);
    assert_eq!(set["h"], 10.0);
    assert_eq!(set["pinned"], "top");
    assert!(set.get("x").is_none() && set.get("y").is_none());
    let change = |set: Value| json!({"changes":[{"item":link(&table),"set":set}]});
    let found = problems(&f.call(change(json!({"x":3,"h":0}))).await);
    assert_eq!(found[0].1, "changes[0].set.x");
    assert_eq!(found[1].1, "changes[0].set.h");
    let resized = f.call(change(json!({"h":12}))).await;
    assert_eq!(resized["changed"][0]["undo"]["set"], json!({"h":10.0}));
    let moved = f
      .call(json!({"changes": [{
        "item": link(&table), "moveTo": {"into": link(&home)}, "set": {"x": 1, "y": 2, "w": 14, "h": 7}
      }]}))
      .await;
    assert!(moved.get("error").is_none(), "{moved}");
    let undone = f.undo(&moved).await;
    assert!(undone.get("error").is_none(), "{undone}");
    let restored = f.item(&table).await;
    assert_eq!(restored.parent_id.as_ref(), Some(&list));
    assert_eq!(restored.spatial_width_gr, Some(18 * GRID_SIZE));
    assert_eq!(restored.spatial_height_gr, Some(12 * GRID_SIZE));
  }

  #[tokio::test]
  async fn later_changes_see_earlier_ones_and_one_problem_stops_them_all() {
    let (mut page, mut note) = Default::default();
    let f = Fixture::new(async |t| {
      page = t.page(&t.home_id.clone(), "Plan").await;
      note = t.note(&page, "Kyoto", RelationshipToParent::Child).await;
    })
    .await;
    // The page is a list page until the first change makes it spatial.
    let result = f
      .call(json!({"changes": [
        {"item": link(&page), "set": {"layout": "spatial"}},
        {"item": link(&note), "set": {"x": 4, "y": 2}},
      ]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["changed"][0]["undo"], json!({"item": link(&page), "set": {"layout": "list"}}));
    assert!(result["changed"][1]["geometry"].as_str().unwrap().starts_with("@4,2 1×~"), "{result}");

    let before = (stored(&f.item(&page).await), stored(&f.item(&note).await));
    let result = f
      .call(json!({"changes": [
        {"item": link(&page), "set": {"title": "Renamed"}},
        {"item": link(&note), "set": {"style": "loud"}},
      ]}))
      .await;
    assert_eq!(problems(&result)[0].1, "changes[1].set.style");
    assert_eq!((stored(&f.item(&page).await), stored(&f.item(&note).await)), before, "nothing written");
  }

  #[tokio::test]
  async fn fields_are_checked_against_the_type() {
    let (mut home, mut note, mut text, mut rating, mut page) = Default::default();
    let f = Fixture::new(async |t| {
      home = t.home_id.clone();
      page = t.page(&home, "Trip").await;
      note = t.note(&home, "Kyoto", RelationshipToParent::Child).await;
      text = file(t, &home, "notes.md", "text/markdown").await;
      rating = t
        .add(Item::new_rating(&home, vec![], Vector { x: 0, y: 0 }, RelationshipToParent::Child, 3, RatingType::Star))
        .await;
    })
    .await;
    let found = problems(
      &f.call(json!({"changes": [
        {"item": link(&note), "set": {"type": "page", "title": "Kyoto"}},
        {"item": link(&text), "set": {"text": "new"}},
        {"item": link(&rating), "set": {"value": 9, "w": 3}},
        {"item": link(&page), "set": {"sort": "title", "columns": []}, "clear": ["title", "endDate"]},
      ]}))
      .await,
    );
    let found = found.iter().map(|(code, path, message)| format!("{code} {path}: {message}")).collect::<Vec<_>>();
    assert_eq!(
      found,
      [
        "invalid_input changes[0].set.type: This item is a note, and \"set\" doesn't change an item's type. The conversions the UI offers are \"convertTo\": a table-layout page to a table and back, and a document page to a composite and back.",
        "invalid_input changes[0].set.title: A note has no property \"title\". Its properties are \"type\", \"text\", \"style\", \"indent\", \"align\", \"border\", \"copyButton\", \"icon\", \"x\", \"y\", \"w\", \"h\", \"date\", \"endDate\", \"pinned\".",
        "invalid_input changes[1].set.text: A text item's content can't be changed. Add a new text item with the new content, and trash this one if it is no longer wanted.",
        "invalid_input changes[2].set.value: A rating's \"value\" is a whole number from 0 to 5.",
        "invalid_input changes[2].set.w: A rating has no property \"w\". Its properties are \"type\", \"value\", \"display\", \"x\", \"y\", \"date\", \"endDate\", \"pinned\".",
        "invalid_input changes[3].set.columns: Only a table or a page with the table layout has columns.",
        "invalid_input changes[3].clear[0]: \"title\" can't be cleared: give it a new value in \"set\" instead. A page has no optional properties to clear.",
        "invalid_input changes[3].clear[1]: \"endDate\" can't be cleared: give it a new value in \"set\" instead. A page has no optional properties to clear.",
      ]
    );
    // A list page sorts; the toolbar's options read and restore as add gives them.
    let result = f
      .call(json!({"changes": [
        {"item": link(&page), "set": {"sort": "title_desc", "color": 3}},
        {"item": link(&note), "set": {"align": "center", "icon": "🏯"}},
        {"item": link(&rating), "set": {"value": 5, "display": "number"}},
      ]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["changed"][0]["undo"]["set"], json!({"sort": "manual", "color": 0}));
    assert_eq!(result["changed"][1]["undo"]["set"], json!({"align": "left", "icon": "auto"}));
    assert_eq!(result["changed"][2]["undo"]["set"], json!({"value": 3, "display": "stars"}));
    assert_eq!(f.item(&page).await.order_children_by.as_deref(), Some("value[DESC]"));
    assert_eq!(f.item(&note).await.emoji.as_deref(), Some("🏯"));
  }

  #[tokio::test]
  async fn dividers_links_pins_and_dates_change_where_they_apply() {
    let (mut canvas, mut list, mut calendar, mut divider, mut target, mut other, mut link_item, mut listed, mut dated) =
      Default::default();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      canvas = spatial_page(t, &home, "Canvas").await;
      list = t.page(&home, "List").await;
      calendar = t.page(&home, "Calendar").await;
      let mut page = t.db.item.get(&calendar).unwrap().clone();
      page.arrange_algorithm = Some(ArrangeAlgorithm::Calendar);
      t.db.item.update(&page).await.unwrap();
      divider = t
        .add(Item::new_divider(
          &canvas,
          vec![],
          Vector { x: 0, y: 0 },
          6 * GRID_SIZE,
          GRID_SIZE,
          RelationshipToParent::Child,
          DividerDirection::Horizontal,
        ))
        .await;
      target = t.note(&home, "Target", RelationshipToParent::Child).await;
      other = t.note(&home, "Other", RelationshipToParent::Child).await;
      link_item = t.link(&canvas, &target).await;
      listed = t.note(&list, "Listed", RelationshipToParent::Child).await;
      // As add stores a date: at midday UTC, which the undo restores.
      dated = t.note_with(&calendar, "Trip", |item| item.datetime = 1_767_268_800).await;
    })
    .await;
    let before = [&divider, &link_item, &listed, &dated];
    let mut stored_before = Vec::new();
    for id in before {
      stored_before.push(stored(&f.item(id).await));
    }
    let result = f
      .call(json!({"changes": [
        {"item": link(&divider), "set": {"direction": "vertical", "h": 9}},
        {"item": link(&link_item), "set": {"target": link(&other)}},
        {"item": link(&listed), "set": {"pinned": "top"}},
        {"item": link(&dated), "set": {"date": "2026-03-01", "endDate": "2026-03-04"}},
      ]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["changed"][0]["undo"]["set"], json!({"direction": "horizontal", "w": 6.0}));
    let turned = f.item(&divider).await;
    assert_eq!((turned.spatial_width_gr, turned.spatial_height_gr), (Some(GRID_SIZE), Some(9 * GRID_SIZE)));
    assert_eq!(f.item(&link_item).await.link_to.as_ref(), Some(&other));
    assert_eq!(f.item(&listed).await.pinned_to, Some(PinnedTo::Top));
    assert!(f.item(&dated).await.end_datetime.is_some());
    f.undo(&result).await;
    for (id, before) in [&divider, &link_item, &listed, &dated].into_iter().zip(stored_before) {
      assert_eq!(stored(&f.item(id).await), before);
    }

    let moved = f
      .call(json!({"changes": [{
        "item": link(&divider), "moveTo": {"into": link(&list)}, "set": {"w": 8}
      }]}))
      .await;
    assert!(moved.get("error").is_none(), "{moved}");
    let horizontal = f.item(&divider).await;
    let fields = item_fields(&*f.db.lock().await, &horizontal).unwrap();
    assert_eq!(fields["set"]["w"], 8.0);
    assert!(fields["set"].get("h").is_none());
    let wrong_axis = f.call(json!({"changes": [{"item": link(&divider), "set": {"h": 2}}]})).await;
    assert_eq!(problems(&wrong_axis)[0].1, "changes[0].set.h");
    f.undo(&moved).await;
    assert_eq!(f.item(&divider).await.spatial_width_gr, Some(6 * GRID_SIZE));

    let found = problems(
      &f.call(json!({"changes": [
        {"item": link(&divider), "set": {"w": 3}},
        {"item": link(&link_item), "set": {"target": link(&link_item)}},
        {"item": link(&dated), "set": {"pinned": "top", "endDate": "2020-01-01"}},
        {"item": link(&listed), "set": {"date": "2026-01-01"}},
      ]}))
      .await,
    );
    let found = found.iter().map(|(_, path, message)| format!("{path}: {message}")).collect::<Vec<_>>();
    assert_eq!(
      found,
      [
        "changes[1].set.target: A link can't show a link. Use the item the other link shows.",
        "changes[2].set.endDate: \"endDate\" is the last day, so it can't be before \"date\".",
        "changes[2].set.pinned: \"pinned\" is for items in a list page: its top or bottom band.",
        "changes[3].set.date: \"date\" is only for items on a calendar page, and this item isn't on one.",
      ]
    );
  }

  #[tokio::test]
  async fn only_what_the_chat_may_write_can_be_changed() {
    let (mut attached_page, mut inner, mut deep_note, mut on_page, mut elsewhere) = Default::default();
    let (mut trash, mut trashed, mut queries, mut dock) = Default::default();
    let mut scope = None;
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      attached_page = t.page(&home, "Attached").await;
      on_page = t.note(&attached_page, "On it", RelationshipToParent::Child).await;
      inner = t.page(&attached_page, "Inner").await;
      deep_note = t.note(&inner, "Deep", RelationshipToParent::Child).await;
      elsewhere = t.note(&home, "Elsewhere", RelationshipToParent::Child).await;
      trash = t.trash_id.clone();
      trashed = t.note(&trash, "Old", RelationshipToParent::Child).await;
      queries = t.db.user.get(&t.user_id).unwrap().queries_page_id.clone();
      dock = t.dock_id.clone();
      let unrelated = t.page(&home, "Unrelated").await;
      scope = Some(t.scope_hiding(&[&unrelated], &[]).await);
    })
    .await;
    // Attached, which doesn't get past the trash, the Chats page or the dock.
    let special = HashSet::from([trash.clone(), queries.clone(), dock.clone()]);
    let call = json!({"changes": [
      {"item": link(&trashed), "set": {"text": "x"}},
      {"item": link(&queries), "set": {"title": "x"}},
      {"item": link(&dock), "set": {"title": "x"}},
      {"item": "infumap://0123456789abcdef0123456789abcdef", "set": {"text": "x"}},
    ]});
    let result = f.call_with(None, &special, call).await;
    let found = problems(&result).into_iter().map(|(code, path, _)| format!("{code} {path}")).collect::<Vec<_>>();
    assert_eq!(
      found,
      [
        "invalid_input changes[0].item",
        "protected changes[1].item",
        "protected changes[2].item",
        "not_found changes[3].item"
      ]
    );

    // In a chat limited to a collection, the given page's own items can be changed, but not the pages in it, and
    // not what is in the scope: a scope says what to read.
    let attached = HashSet::from([attached_page.clone()]);
    let change = |id: &Uid| json!({"changes": [{"item": link(id), "set": {"text": "Changed"}}]});
    let result = f.call_with(scope.as_ref(), &attached, change(&on_page)).await;
    assert!(result.get("error").is_none(), "{result}");
    let found = problems(&f.call_with(scope.as_ref(), &attached, change(&deep_note)).await);
    assert_eq!(found[0].0, "outside_scope");
    assert!(found[0].2.contains(&format!("[Inner]({}) is none of these", link(&inner))), "{found:?}");
    let found = problems(&f.call_with(scope.as_ref(), &attached, change(&elsewhere)).await);
    assert_eq!(found[0].0, "outside_scope");
    assert!(found[0].2.starts_with("This item is outside this chat's scope"), "{found:?}");

    // A chat that reads everything changes only what it was given too.
    let result = f.call_with(None, &attached, change(&on_page)).await;
    assert!(result.get("error").is_none(), "{result}");
    let found = problems(&f.call_with(None, &attached, change(&elsewhere)).await);
    assert_eq!(found[0].0, "outside_scope");
    assert!(
      found[0].2.starts_with(
        "This chat can change only what is directly on a page a user message was sent from, on an item the user \
         attached, or on a page this chat made."
      ),
      "{found:?}"
    );
    let found = problems(&f.call_with(None, &attached, change(&deep_note)).await);
    assert!(found[0].2.contains(&format!("[Inner]({}) is none of these", link(&inner))), "{found:?}");
  }

  #[tokio::test]
  async fn every_item_read_as_fields_sends_back_unchanged() {
    let mut ids: Vec<Uid> = Vec::new();
    let (mut note, mut attached, mut row) = Default::default();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      let at = |x: i64, y: i64| Vector { x: x * GRID_SIZE, y: y * GRID_SIZE };
      let canvas = spatial_page(t, &home, "Canvas").await;
      // Marks, a link over the whole note, a fixed height, centered, with its own icon.
      note = t
        .note_with(&canvas, "Kyoto Inn", |item| {
          item.inline_marks = Some(vec![0, 5, 1]);
          item.urls = Some(vec![NoteUrl { start: 0, end: 9, url: "https://inn.example".to_owned() }]);
          item.flags = Some((NoteFlags::ExplicitHeight | NoteFlags::AlignCenter).bits());
          item.spatial_width_gr = Some(6 * GRID_SIZE);
          item.spatial_height_gr = Some(3 * GRID_SIZE);
          item.emoji = Some("🏯".to_owned());
          item.icon_mode = Some(ItemIconMode::Symbol);
        })
        .await;
      let page = t.page(&canvas, "Trip").await;
      let mut item = t.db.item.get(&page).unwrap().clone();
      (item.spatial_position_gr, item.spatial_width_gr, item.background_color_index) =
        (Some(at(10, 0)), Some(4 * GRID_SIZE), Some(3));
      t.db.item.update(&item).await.unwrap();
      // With no alignment of its own, the note follows the page, and the read leaves "align" out.
      attached = t.note(&page, "Booked", RelationshipToParent::Attachment).await;
      let mut item = Item::new_table(
        &canvas,
        vec![],
        at(20, 0),
        10 * GRID_SIZE,
        4 * GRID_SIZE,
        RelationshipToParent::Child,
        "Inns",
        TableFlags::ShowColHeader,
        vec![
          TableColumn { width_gr: 5 * GRID_SIZE, name: "Inn".to_owned(), align: None },
          TableColumn { width_gr: 5 * GRID_SIZE, name: "Price".to_owned(), align: None },
        ],
        2,
        "",
      );
      item.order_children_by = Some("value@1[DESC]".to_owned());
      let table = t.add(item).await;
      row = t.note(&table, "Gion House", RelationshipToParent::Child).await;
      let mut item = Item::new_composite(&canvas, vec![], at(0, 10), 8 * GRID_SIZE, RelationshipToParent::Child);
      (item.title, item.flags) = (Some("Day 1".to_owned()), Some(CompositeFlags::ShowTitle.bits()));
      let composite = t.add(item).await;
      t.note(&composite, "Temple", RelationshipToParent::Child).await;
      let mut item = Item::new_rating(&canvas, vec![], at(10, 10), RelationshipToParent::Child, 4, RatingType::Number);
      item.spatial_position_gr = Some(at(10, 10));
      let rating = t.add(item).await;
      let link_item = t.link(&canvas, &note).await;
      let mut item = t.db.item.get(&link_item).unwrap().clone();
      item.spatial_position_gr = Some(at(14, 10));
      t.db.item.update(&item).await.unwrap();
      let divider = t
        .add(Item::new_divider(
          &canvas,
          vec![],
          at(18, 10),
          GRID_SIZE,
          5 * GRID_SIZE,
          RelationshipToParent::Child,
          DividerDirection::Vertical,
        ))
        .await;
      let pdf = file(t, &canvas, "Booking.pdf", "application/pdf").await;
      let text = file(t, &canvas, "notes.md", "text/markdown").await;
      let mut item = Item::new_text(
        &canvas,
        vec![],
        at(0, 30),
        8 * GRID_SIZE,
        RelationshipToParent::Child,
        "Gate.jpg",
        "image/jpeg",
        10,
      );
      (item.item_type, item.image_size_px, item.thumbnail, item.icon_mode) =
        (ItemType::Image, Some(Dimensions { w: 400, h: 300 }), Some(String::new()), None);
      let image = t.add(item).await;
      for (id, position) in [(&pdf, at(0, 20)), (&text, at(10, 20))] {
        let mut item = t.db.item.get(id).unwrap().clone();
        item.spatial_position_gr = Some(position);
        t.db.item.update(&item).await.unwrap();
      }

      let calendar = t.page(&home, "Calendar").await;
      let mut item = t.db.item.get(&calendar).unwrap().clone();
      item.arrange_algorithm = Some(ArrangeAlgorithm::Calendar);
      t.db.item.update(&item).await.unwrap();
      let dated = t
        .note_with(&calendar, "Trip", |item| (item.datetime, item.end_datetime) = (1_767_268_800, Some(1_767_528_000)))
        .await;
      let list = t.page(&home, "Packing").await;
      let pinned = t
        .note_with(&list, "Passport", |item| {
          item.flags = Some((NoteFlags::Bullet1 | NoteFlags::Indent1).bits());
          item.pinned_to = Some(PinnedTo::Top);
        })
        .await;
      let document = t.page(&home, "Report").await;
      let mut item = t.db.item.get(&document).unwrap().clone();
      item.arrange_algorithm = Some(ArrangeAlgorithm::Document);
      t.db.item.update(&item).await.unwrap();

      ids = vec![
        note.clone(),
        page,
        attached.clone(),
        table,
        row.clone(),
        composite,
        rating,
        link_item,
        divider,
        pdf,
        text,
        image,
        dated,
        pinned,
        document,
      ];
    })
    .await;

    let mut changes = Vec::new();
    let mut before = Vec::new();
    {
      let db = f.db.lock().await;
      for id in &ids {
        let item = db.item.get(id).unwrap();
        changes.push(item_fields(&db, item).unwrap());
        before.push(stored(item));
      }
    }
    assert_eq!(
      changes[0]["set"],
      json!({
        "text": "[**Kyoto** Inn](https://inn.example)", "style": "paragraph", "align": "center",
        "border": true, "copyButton": false, "icon": "🏯", "x": 0.0, "y": 0.0, "w": 6.0, "h": 3.0,
      })
    );
    // Notes that follow an alignment, of their page or their column, read without one.
    let set = |id: &Uid| &changes[ids.iter().position(|known| known == id).unwrap()]["set"];
    assert!(set(&attached).get("align").is_none(), "{}", set(&attached));
    assert_eq!(
      set(&row),
      &json!({"text": "Gion House", "style": "paragraph", "border": true, "copyButton": false, "icon": "auto", "w": 1.0})
    );

    let result = f.call(json!({ "changes": changes })).await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["changed"].as_array().unwrap().len(), ids.len());
    // The pages on the home page overlap, as they did before: nothing moved, so nothing is said.
    assert!(result.get("warnings").is_none(), "{result}");
    for (id, before) in ids.iter().zip(before) {
      assert_eq!(stored(&f.item(id).await), before, "{id}");
    }
  }

  #[tokio::test]
  async fn open_views_are_sent_the_changes() {
    let (mut page, mut note) = Default::default();
    let f = Fixture::new(async |t| {
      page = t.page(&t.home_id.clone(), "Trip").await;
      note = t.note(&page, "Kyoto", RelationshipToParent::Child).await;
      t.db.container_sync.mark_client_access(&t.user_id, &page);
    })
    .await;
    let (epoch, version) = {
      let db = f.db.lock().await;
      (db.container_sync.epoch_for_user(&f.user_id), db.container_sync.version_for_container(&f.user_id, &page))
    };
    f.call(json!({"changes": [{"item": link(&note), "set": {"text": "Gion"}}]})).await;
    let mut db = f.db.lock().await;
    match db.container_sync.sync_lookup(&f.user_id, &page, Some(epoch), Some(version)) {
      ContainerSyncLookup::Delta { delta, .. } => {
        let upserts = delta.child_upserts();
        assert_eq!(upserts.len(), 1);
        assert_eq!(upserts[0]["title"], "Gion");
      }
      _ => panic!("no delta recorded"),
    }
  }

  /// The titles of a container's children, or its attachments, in order; an empty cell as "·".
  async fn titles(f: &Fixture, parent: &Uid, attachments: bool) -> Vec<String> {
    let db = f.db.lock().await;
    let mut items =
      if attachments { db.item.get_attachments(parent).unwrap() } else { db.item.get_children(parent).unwrap() };
    items.sort_by(|a, b| crate::util::ordering::compare_orderings(&a.ordering, &b.ordering).cmp(&0));
    items
      .iter()
      .map(|item| match item.item_type {
        ItemType::Placeholder => "·".to_owned(),
        _ => item.title.clone().unwrap_or_default(),
      })
      .collect()
  }

  async fn composite(t: &mut TestDb, parent: &Uid, x: i64, y: i64, width_bl: i64) -> Uid {
    t.add(Item::new_composite(
      parent,
      vec![],
      Vector { x: x * GRID_SIZE, y: y * GRID_SIZE },
      width_bl * GRID_SIZE,
      RelationshipToParent::Child,
    ))
    .await
  }

  #[tokio::test]
  async fn items_move_between_containers_and_the_undo_moves_them_back() {
    let (mut trip, mut ideas, mut canvas, mut a, mut b, mut c) = Default::default();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      trip = t.page(&home, "Trip").await;
      ideas = t.page(&home, "Ideas").await;
      canvas = spatial_page(t, &home, "Canvas").await;
      a = t.note(&trip, "A", RelationshipToParent::Child).await;
      b = t.note(&trip, "B", RelationshipToParent::Child).await;
      c = t.note(&trip, "C", RelationshipToParent::Child).await;
      t.note(&ideas, "Z", RelationshipToParent::Child).await;
    })
    .await;
    let result = f
      .call(json!({"changes": [
        {"item": link(&b), "moveTo": {"into": link(&ideas), "position": "start"}},
        {"item": link(&c), "moveTo": {"into": link(&canvas)}, "set": {"x": 3, "y": 4}}]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(
      result["summary"],
      format!("Moved 2 items: 1 to [Ideas]({}), 1 to [Canvas]({}).", link(&ideas), link(&canvas))
    );
    assert_eq!(result["changed"][0]["in"], link(&ideas));
    assert_eq!(
      result["changed"][0]["undo"],
      json!({"item": link(&b), "moveTo": {"into": link(&trip), "after": link(&a)}})
    );
    assert_eq!(
      result["changed"][1]["undo"],
      // B has gone by then, so the way back is after A; undone in reverse order, B goes back between them.
      json!({"item": link(&c), "moveTo": {"into": link(&trip), "after": link(&a)}})
    );
    assert_eq!(result["changed"][1]["geometry"], "@3,4 1×~1");
    assert_eq!(titles(&f, &trip, false).await, ["A"]);
    assert_eq!(titles(&f, &ideas, false).await, ["B", "Z"]);
    assert_eq!(f.item(&c).await.spatial_position_gr, Some(Vector { x: 3 * GRID_SIZE, y: 4 * GRID_SIZE }));

    let undone = f.undo(&result).await;
    assert!(undone.get("error").is_none(), "{undone}");
    assert_eq!(titles(&f, &trip, false).await, ["A", "B", "C"]);
    assert_eq!(titles(&f, &ideas, false).await, ["Z"]);
    // The way back to a spatial page has the place it had there.
    let there = f
      .call(json!({"changes": [{"item": link(&a), "moveTo": {"into": link(&canvas)}, "set": {"x": 1, "y": 2}}]}))
      .await;
    let back = f.undo(&there).await;
    assert!(back.get("error").is_none(), "{back}");
    let again = f.undo(&back).await;
    assert!(again.get("error").is_none(), "{again}");
    assert_eq!(f.item(&a).await.spatial_position_gr, Some(Vector { x: GRID_SIZE, y: 2 * GRID_SIZE }));
    assert_eq!(again["changed"][0]["undo"]["moveTo"], json!({"into": link(&trip), "before": link(&b)}));

    let found = problems(&f.call(json!({"changes": [{"item": link(&b), "moveTo": {"into": link(&canvas)}}]})).await);
    assert_eq!(found[0].1, "changes[0].set");
    assert!(found[0].2.contains("\"x\" and \"y\""), "{}", found[0].2);
  }

  #[tokio::test]
  async fn moving_an_attachment_and_undoing_restores_its_order() {
    let (mut trip, mut note, mut first, mut second, mut third) = Default::default();
    let f = Fixture::new(async |t| {
      trip = t.page(&t.home_id.clone(), "Trip").await;
      note = t.note(&trip, "Note", RelationshipToParent::Child).await;
      first = t.note(&note, "1", RelationshipToParent::Attachment).await;
      second = t.note(&note, "2", RelationshipToParent::Attachment).await;
      third = t.note(&note, "3", RelationshipToParent::Attachment).await;
    })
    .await;
    let result = f.call(json!({"changes": [{"item": link(&second), "moveTo": {"into": link(&trip)}}]})).await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(titles(&f, &note, true).await, ["1", "3"]);
    assert_eq!(
      result["changed"][0]["undo"]["moveTo"],
      json!({"attachTo": link(&note), "before": link(&third), "field": ""})
    );
    // Undo restores the original order.
    f.undo(&result).await;
    assert_eq!(titles(&f, &note, true).await, ["1", "2", "3"]);

    f.call(json!({"changes": [{"item": link(&second), "moveTo": {"into": link(&trip)}}]})).await;
    f.call(json!({"changes": [{"item": link(&third), "moveTo": {"into": link(&trip)}}]})).await;
    assert_eq!(titles(&f, &note, true).await, ["1"]);
    // Move the former third attachment before the first.
    let result = f
      .call(json!({"changes": [{"item": link(&third), "moveTo": {"attachTo": link(&note), "before": link(&first)}}]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(titles(&f, &note, true).await, ["3", "1"]);
    assert_eq!(titles(&f, &trip, false).await, ["Note", "2"]);
    assert_eq!(f.item(&third).await.spatial_position_gr, Some(Vector { x: 0, y: 0 }));
    let found =
      problems(&f.call(json!({"changes": [{"item": link(&note), "moveTo": {"attachTo": link(&third)}}]})).await);
    assert!(found[0].2.contains("to itself"), "{found:?}");
  }

  #[tokio::test]
  async fn stack_below_creates_and_merges_composites_and_undo_rebuilds_them() {
    let (mut canvas, mut list, mut kyoto, mut nara, mut osaka, mut stack, mut one, mut two) = Default::default();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      canvas = spatial_page(t, &home, "Canvas").await;
      list = t.page(&home, "List").await;
      kyoto = t
        .note_with(&canvas, "Kyoto", |item| {
          item.spatial_position_gr = Some(Vector { x: 2 * GRID_SIZE, y: 3 * GRID_SIZE });
          item.spatial_width_gr = Some(8 * GRID_SIZE);
        })
        .await;
      nara = t.note(&list, "Nara", RelationshipToParent::Child).await;
      osaka = t.note(&list, "Osaka", RelationshipToParent::Child).await;
      stack = composite(t, &canvas, 20, 1, 6).await;
      one = t.note(&stack, "One", RelationshipToParent::Child).await;
      two = t.note(&stack, "Two", RelationshipToParent::Child).await;
    })
    .await;
    // Below an item not in a composite: a composite takes its place, with the item first.
    let result = f.call(json!({"changes": [{"item": link(&nara), "moveTo": {"stackBelow": link(&kyoto)}}]})).await;
    assert!(result.get("error").is_none(), "{result}");
    let made = f.item(&kyoto).await.parent_id.unwrap();
    assert_ne!(made, canvas);
    let made_item = f.item(&made).await;
    assert_eq!(made_item.item_type, ItemType::Composite);
    assert_eq!(made_item.parent_id, Some(canvas.clone()));
    assert_eq!(made_item.spatial_position_gr, Some(Vector { x: 2 * GRID_SIZE, y: 3 * GRID_SIZE }));
    assert_eq!(made_item.spatial_width_gr, Some(8 * GRID_SIZE));
    assert_eq!(titles(&f, &made, false).await, ["Kyoto", "Nara"]);
    assert_eq!(result["changed"][0]["in"], link(&made));
    // Below an item in a composite: directly below it.
    f.call(json!({"changes": [{"item": link(&osaka), "moveTo": {"stackBelow": link(&kyoto)}}]})).await;
    assert_eq!(titles(&f, &made, false).await, ["Kyoto", "Osaka", "Nara"]);

    // A composite left with one member gives it its place; the undo stacks the item below it again.
    let result = f.call(json!({"changes": [{"item": link(&two), "moveTo": {"into": link(&list)}}]})).await;
    assert!(result.get("error").is_none(), "{result}");
    assert!(f.db.lock().await.item.get(&stack).is_err());
    let one_item = f.item(&one).await;
    assert_eq!(one_item.parent_id, Some(canvas.clone()));
    assert_eq!(one_item.spatial_position_gr, Some(Vector { x: 20 * GRID_SIZE, y: GRID_SIZE }));
    assert_eq!(one_item.spatial_width_gr, Some(6 * GRID_SIZE));
    assert_eq!(result["changed"][0]["undo"]["moveTo"], json!({"stackBelow": link(&one)}));
    let undone = f.undo(&result).await;
    assert!(undone.get("error").is_none(), "{undone}");
    let restacked = f.item(&one).await.parent_id.unwrap();
    assert_eq!(titles(&f, &restacked, false).await, ["One", "Two"]);
    assert_eq!(f.item(&restacked).await.spatial_position_gr, Some(Vector { x: 20 * GRID_SIZE, y: GRID_SIZE }));

    // A composite moved below an item in a composite is merged into it.
    let result = f.call(json!({"changes": [{"item": link(&restacked), "moveTo": {"stackBelow": link(&kyoto)}}]})).await;
    assert!(result.get("error").is_none(), "{result}");
    assert!(f.db.lock().await.item.get(&restacked).is_err());
    assert_eq!(titles(&f, &made, false).await, ["Kyoto", "One", "Two", "Osaka", "Nara"]);
    assert!(result["changed"][0].get("undo").is_none(), "{result}");

    let found = problems(&f.call(json!({"changes": [{"item": link(&made), "moveTo": {"into": link(&made)}}]})).await);
    assert!(found[0].2.contains("into itself"), "{found:?}");
    let found =
      problems(&f.call(json!({"changes": [{"item": link(&nara), "moveTo": {"stackBelow": link(&made)}}]})).await);
    assert_eq!(found[0].1, "changes[0].moveTo.stackBelow");
    assert!(found[0].2.contains("is a composite"), "{found:?}");
  }

  #[tokio::test]
  async fn trashed_items_come_back_with_the_undo_and_special_pages_stay() {
    let (mut trip, mut a, mut b, mut attachment, mut home, mut trash) = Default::default();
    let f = Fixture::new(async |t| {
      home = t.home_id.clone();
      trash = t.trash_id.clone();
      trip = t.page(&home, "Trip").await;
      a = t.note(&trip, "A", RelationshipToParent::Child).await;
      b = t.note(&trip, "B", RelationshipToParent::Child).await;
      attachment = t.note(&a, "Inside", RelationshipToParent::Attachment).await;
      t.note(&a, "Last", RelationshipToParent::Attachment).await;
    })
    .await;
    let result =
      f.call(json!({"changes": [{"item": link(&b), "trash": true}, {"item": link(&attachment), "trash": true}]})).await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["summary"], "Trashed 2 items.");
    assert_eq!(result["changed"][0]["trashed"], true);
    assert_eq!(
      result["changed"][0]["undo"],
      json!({"item": link(&b), "moveTo": {"into": link(&trip), "after": link(&a)}})
    );
    assert_eq!(f.item(&b).await.parent_id, Some(trash.clone()));
    assert_eq!(titles(&f, &a, true).await, ["Last"]);
    // An item in the trash can't be changed, only moved out.
    let found = problems(&f.call(json!({"changes": [{"item": link(&b), "set": {"text": "C"}}]})).await);
    assert!(found[0].2.contains("restores it from the trash"), "{found:?}");
    let undone = f.undo(&result).await;
    assert!(undone.get("error").is_none(), "{undone}");
    assert_eq!(titles(&f, &trip, false).await, ["A", "B"]);
    assert_eq!(titles(&f, &a, true).await, ["Inside", "Last"]);
    assert_eq!(undone["changed"][0]["undo"], json!({"item": link(&attachment), "trash": true}));

    let user = f.db.lock().await.user.get(&f.user_id).unwrap().clone();
    for id in [&home, &trash, &user.dock_page_id, &user.queries_page_id] {
      let found = problems(&f.call(json!({"changes": [{"item": link(id), "trash": true}]})).await);
      assert_eq!(found.len(), 1, "{id}: {found:?}");
    }
    let found = problems(&f.call(json!({"changes": [{"item": link(&a), "moveTo": {"into": link(&trash)}}]})).await);
    assert!(found[0].2.contains("\"trash\": true"), "{found:?}");
    let found = problems(&f.call(json!({"changes": [{"item": link(&trip), "moveTo": {"into": link(&a)}}]})).await);
    assert_eq!(found[0].1, "changes[0].moveTo.into");
  }

  #[tokio::test]
  async fn groups_move_only_whole() {
    let (mut canvas, mut other, mut a, mut b, mut c) = Default::default();
    let group = infusdk::util::uid::new_uid();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      canvas = spatial_page(t, &home, "Canvas").await;
      other = spatial_page(t, &home, "Other").await;
      for (id, title) in [(&mut a, "A"), (&mut b, "B"), (&mut c, "C")] {
        let group = group.clone();
        *id = t.note_with(&canvas, title, |item| item.group_id = Some(group)).await;
      }
    })
    .await;
    let whole = f
      .call(json!({"changes": [
        {"item": link(&a), "moveTo": {"into": link(&other)}, "set": {"x": 1, "y": 1}},
        {"item": link(&b), "moveTo": {"into": link(&other)}, "set": {"x": 1, "y": 3}},
        {"item": link(&c), "moveTo": {"into": link(&other)}, "set": {"x": 1, "y": 5}}]}))
      .await;
    assert!(whole.get("warnings").is_none(), "{whole}");
    assert_eq!(f.item(&b).await.group_id, Some(group.clone()));
    let part = f
      .call(json!({"changes": [{"item": link(&a), "moveTo": {"into": link(&canvas)}, "set": {"x": 1, "y": 1}}]}))
      .await;
    assert!(part["warnings"][0].as_str().unwrap().contains("left its group"), "{part}");
    assert_eq!(f.item(&a).await.group_id, None);
    assert_eq!(f.item(&b).await.group_id, Some(group));
  }

  #[tokio::test]
  async fn moves_write_only_where_the_chat_may() {
    let (mut attached_page, mut other_page, mut note) = Default::default();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      attached_page = t.page(&home, "Attached").await;
      other_page = t.page(&home, "Other").await;
      note = t.note(&attached_page, "Note", RelationshipToParent::Child).await;
    })
    .await;
    let attached = HashSet::from([attached_page.clone()]);
    let call = json!({"changes": [{"item": link(&note), "moveTo": {"into": link(&other_page)}}]});
    let found = problems(&f.call_with(None, &attached, call).await);
    assert_eq!(found[0].0, "outside_scope", "{found:?}");
    assert_eq!(found[0].1, "changes[0].moveTo.into");
    let both = HashSet::from([attached_page.clone(), other_page.clone()]);
    let call = json!({"changes": [{"item": link(&note), "moveTo": {"into": link(&other_page)}}]});
    let result = f.call_with(None, &both, call).await;
    assert!(result.get("error").is_none(), "{result}");
  }

  #[tokio::test]
  async fn open_views_of_both_parents_are_sent_a_move() {
    let (mut from, mut to, mut note, mut holder, mut cell, mut last) = Default::default();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      from = t.page(&home, "From").await;
      to = t.page(&home, "To").await;
      note = t.note(&from, "Note", RelationshipToParent::Child).await;
      holder = t.note(&from, "Holder", RelationshipToParent::Child).await;
      cell = t.note(&holder, "Cell", RelationshipToParent::Attachment).await;
      last = t.note(&holder, "Last", RelationshipToParent::Attachment).await;
      t.db.container_sync.mark_client_access(&t.user_id, &from);
      t.db.container_sync.mark_client_access(&t.user_id, &to);
    })
    .await;
    let versions = {
      let db = f.db.lock().await;
      let epoch = db.container_sync.epoch_for_user(&f.user_id);
      (
        epoch,
        db.container_sync.version_for_container(&f.user_id, &from),
        db.container_sync.version_for_container(&f.user_id, &to),
      )
    };
    let result = f
      .call(json!({"changes": [
        {"item": link(&note), "moveTo": {"into": link(&to)}}, {"item": link(&cell), "moveTo": {"into": link(&to)}}]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    let mut db = f.db.lock().await;
    let ContainerSyncLookup::Delta { delta: from_delta, .. } =
      db.container_sync.sync_lookup(&f.user_id, &from, Some(versions.0), Some(versions.1))
    else {
      panic!("no delta for the old parent");
    };
    assert_eq!(from_delta.child_deletes(), [note.clone()]);
    // Only the remaining attachment belongs in the snapshot.
    let snapshots = Value::Object(from_delta.attachment_snapshots_json());
    let remaining = snapshots[&holder].as_array().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["id"], last);
    let ContainerSyncLookup::Delta { delta: to_delta, .. } =
      db.container_sync.sync_lookup(&f.user_id, &to, Some(versions.0), Some(versions.2))
    else {
      panic!("no delta for the new parent");
    };
    let upserts = to_delta.child_upserts();
    let ids = upserts.iter().map(|item| item["id"].as_str().unwrap()).collect::<HashSet<_>>();
    assert_eq!(ids, HashSet::from([note.as_str(), cell.as_str()]));
  }

  /// A table of four columns on the home page, sorted by its second column, descending.
  async fn hotels(t: &mut TestDb) -> Uid {
    let columns = ["Inn", "Rating", "Website", "Notes"]
      .iter()
      .map(|name| TableColumn { width_gr: 4 * GRID_SIZE, name: (*name).to_owned(), align: None })
      .collect::<Vec<_>>();
    t.add(Item::new_table(
      &t.home_id.clone(),
      vec![],
      Vector { x: 0, y: 0 },
      16 * GRID_SIZE,
      6 * GRID_SIZE,
      RelationshipToParent::Child,
      "Hotels",
      TableFlags::None,
      columns,
      4,
      "value@1[DESC]",
    ))
    .await
  }

  fn headings(item: &Item) -> Vec<String> {
    let shown = item.number_of_visible_columns.unwrap() as usize;
    item.table_columns.as_ref().unwrap().iter().take(shown).map(|column| column.name.clone()).collect()
  }

  async fn hotel_row(t: &mut TestDb, table: &Uid) -> Uid {
    let row = t.note(table, "Kyoto Inn", RelationshipToParent::Child).await;
    for (field, text) in [("Rating", "4"), ("Website", "kyoto.example"), ("Notes", "Quiet")] {
      let cell = t.note(&row, text, RelationshipToParent::Attachment).await;
      t.set_field(&cell, field).await;
    }
    row
  }

  #[tokio::test]
  async fn reordering_columns_preserves_values_and_undo_restores_the_view() {
    let (mut table, mut row) = Default::default();
    let f = Fixture::new(async |t| {
      table = hotels(t).await;
      row = hotel_row(t, &table).await;
    })
    .await;
    let original = f.item(&table).await;
    let read = item_fields(&*f.db.lock().await, &original).unwrap();
    assert_eq!(read["set"]["columns"][1], json!({"name": "Rating", "w": 4.0, "align": "left"}));
    let values = async || {
      let db = f.db.lock().await;
      let mut values = db.item.get_attachments(&row).unwrap();
      values.sort_by_key(|item| item.ordering.clone());
      values.into_iter().map(stored).collect::<Vec<_>>()
    };
    let before = values().await;
    let result = f
      .call(json!({"changes": [{"item": link(&table), "set": {"columns": [
      "Inn", {"name": "Website", "align": "right"}, "Booked", "Rating"]}}]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    let changed = f.item(&table).await;
    assert_eq!(headings(&changed), ["Inn", "Website", "Booked", "Rating"]);
    assert_eq!(changed.order_children_by.as_deref(), Some("value@3[DESC]"));
    assert_eq!(changed.table_columns.unwrap()[4].name, "Notes");
    assert_eq!(values().await, before);
    assert_eq!(result["changed"].as_array().unwrap().len(), 1);
    let undone = f.undo(&result).await;
    assert!(undone.get("error").is_none(), "{undone}");
    assert_eq!(stored(&f.item(&table).await), stored(&original));
    let result = f.call(json!({"changes": [read]})).await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(stored(&f.item(&table).await), stored(&original));
    assert_eq!(values().await, before);
  }

  #[tokio::test]
  async fn hiding_a_column_changes_only_the_view() {
    let (mut table, mut row) = Default::default();
    let f = Fixture::new(async |t| {
      table = hotels(t).await;
      row = hotel_row(t, &table).await;
    })
    .await;
    let before = stored(&f.item(&table).await);
    let result = f.call(json!({"changes": [{"item": link(&table), "set": {"hideColumn": "Rating"}}]})).await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(headings(&f.item(&table).await), ["Inn", "Website", "Notes"]);
    assert_eq!(titles(&f, &row, true).await, ["4", "kyoto.example", "Quiet"]);
    let undone = f.undo(&result).await;
    assert!(undone.get("error").is_none(), "{undone}");
    assert_eq!(stored(&f.item(&table).await), before);
  }

  #[tokio::test]
  async fn work_inputs_follow_named_fields_through_column_reordering() {
    use crate::web::routes::command::work_items::resolve_references;
    use infusdk::item::work::{WorkFields, WorkInput};
    let (mut table, mut reader, mut row) = Default::default();
    let f = Fixture::new(async |t| {
      table = hotels(t).await;
      row = hotel_row(t, &table).await;
      let fields = WorkFields {
        instruction: Some("Read the website.".to_owned()),
        inputs: Some(vec![WorkInput::ChildrenField { container_id: table.clone(), field: "Website".to_owned() }]),
        ..Default::default()
      };
      reader = t
        .add(Item::new_work(
          &t.home_id.clone(),
          vec![],
          Vector { x: 0, y: 0 },
          6 * GRID_SIZE,
          RelationshipToParent::Child,
          fields,
        ))
        .await;
    })
    .await;
    let check = async || {
      let db = f.db.lock().await;
      let item = db.item.get(&reader).unwrap();
      let inputs = item.work.as_ref().unwrap().inputs.as_ref().unwrap();
      let access = super::super::Access { user_id: &f.user_id, scope: None, granted: None };
      let resolved = resolve_references(&db, &access, item, inputs);
      assert_eq!(resolved[0].items.len(), 1);
      let cell = &resolved[0].items[0];
      assert_eq!(cell.attached_to.as_ref(), Some(&row));
      assert_eq!(db.item.get(&cell.id).unwrap().title.as_deref(), Some("kyoto.example"));
    };
    check().await;
    let result = f
      .call(json!({"changes": [{"item": link(&table), "set": {"columns": ["Inn", "Website", "Booked", "Rating"]}}]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    check().await;
    let undone = f.undo(&result).await;
    assert!(undone.get("error").is_none(), "{undone}");
    check().await;
  }

  #[tokio::test]
  async fn column_changes_validate_names_and_respect_linked_row_access() {
    let (mut table, mut page, mut value, mut home) = Default::default();
    let f = Fixture::new(async |t| {
      home = t.home_id.clone();
      table = hotels(t).await;
      page = t.page(&home, "Trip").await;
      let other = t.page(&home, "Other").await;
      let elsewhere = t.note(&other, "Shown by a link", RelationshipToParent::Child).await;
      value = t.note(&elsewhere, "4", RelationshipToParent::Attachment).await;
      t.set_field(&value, "Rating").await;
      t.link(&table, &elsewhere).await;
    })
    .await;
    let attached = HashSet::from([home]);
    let rename = json!({"changes": [{"item": link(&table), "renameField": {"from": "Rating", "to": "Stars", "includeLinks": true}}]});
    let found = problems(&f.call_with(None, &attached, rename).await);
    assert_eq!(found[0].1, "changes[0].renameField", "{found:?}");
    assert_eq!(f.item(&value).await.field.as_deref(), Some("Rating"));
    assert_eq!(headings(&f.item(&table).await), ["Inn", "Rating", "Website", "Notes"]);
    for columns in [json!([]), json!(["Inn", "Rating", "rating"]), json!(["Inn", " "]), json!([{"from": 0}])] {
      let result = f.call(json!({"changes": [{"item": link(&table), "set": {"columns": columns}}]})).await;
      assert!(problems(&result)[0].1.starts_with("changes[0].set.columns"), "{result}");
    }
    let result = f
      .call(json!({"changes": [{"item": link(&page), "set": {"layout": "table", "columns": ["Place", "When"]}}]}))
      .await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(headings(&f.item(&page).await), ["Place", "When"]);
  }

  /// An item as stored, without what each form keeps of the other's settings, which a conversion and back adds.
  fn stored_kept(item: &Item) -> Value {
    let mut json = stored(item);
    for key in ["savedPageSettings", "savedTableSettings"] {
      json.as_object_mut().unwrap().remove(key);
    }
    json
  }

  async fn arranged(t: &mut TestDb, title: &str, layout: ArrangeAlgorithm) -> Uid {
    let page = t.page(&t.home_id.clone(), title).await;
    let mut item = t.db.item.get(&page).unwrap().clone();
    item.arrange_algorithm = Some(layout);
    t.db.item.update(&item).await.unwrap();
    page
  }

  #[tokio::test]
  async fn a_table_layout_page_converts_to_a_table_and_back() {
    let (mut page, mut row) = Default::default();
    let f = Fixture::new(async |t| {
      page = arranged(t, "Hotels", ArrangeAlgorithm::Table).await;
      row = t.note(&page, "Kyoto Inn", RelationshipToParent::Child).await;
    })
    .await;
    let before = f.item(&page).await;
    let result =
      f.call(json!({"changes": [{"item": link(&page), "convertTo": "table", "set": {"showTitle": false}}]})).await;
    assert!(result.get("error").is_none(), "{result}");
    let table = f.item(&page).await;
    assert_eq!(table.item_type, ItemType::Table);
    assert_eq!(f.item(&row).await.parent_id, Some(page.clone()));
    assert_eq!(result["changed"][0]["undo"], json!({"item": link(&page), "convertTo": "page"}), "{result}");
    assert!(result.get("warnings").is_none(), "{result}");
    let undone = f.undo(&result).await;
    assert!(undone.get("error").is_none(), "{undone}");
    assert_eq!(stored_kept(&f.item(&page).await), stored_kept(&before));
    assert_eq!(undone["changed"][0]["undo"]["convertTo"], "table");
  }

  /// A composite converted to a page is a page the chat made: what was in it was in reach, and would otherwise fall out
  /// of it, so the chat couldn't go on with what it was doing.
  #[tokio::test]
  async fn a_conversion_to_a_page_is_given_back_as_a_page_made() {
    let (mut home, mut composite, mut body) = Default::default();
    let f = Fixture::new(async |t| {
      home = t.home_id.clone();
      composite = t
        .add(Item::new_composite(&home, vec![], Vector { x: 0, y: 0 }, 10 * GRID_SIZE, RelationshipToParent::Child))
        .await;
      t.note(&composite, "Kyoto", RelationshipToParent::Child).await;
      body = t.note(&composite, "Temples and gardens.", RelationshipToParent::Child).await;
    })
    .await;
    let home_only = HashSet::from([home.clone()]);
    let convert = json!({"changes": [{"item": link(&composite), "convertTo": "page"}]});
    let (result, pages) = run(&f.db, &f.user_id, None, &home_only, &convert).await;
    assert!(!result.contains("\"error\""), "{result}");
    assert_eq!(pages, [composite.clone()]);
    let change = json!({"changes": [{"item": link(&body), "set": {"text": "Moss."}}]});
    assert!(f.call_with(None, &home_only, change.clone()).await.get("error").is_some());
    let granted = HashSet::from([home.clone(), composite.clone()]);
    let result = f.call_with(None, &granted, change).await;
    assert!(result.get("error").is_none(), "{result}");
    // A change that makes no page gives none back.
    let rename = json!({"changes": [{"item": link(&body), "set": {"text": "Moss and stone."}}]});
    assert!(run(&f.db, &f.user_id, None, &granted, &rename).await.1.is_empty());
  }

  #[tokio::test]
  async fn a_composite_converts_to_a_document_page_and_back() {
    let (mut composite, mut heading, mut body) = Default::default();
    let f = Fixture::new(async |t| {
      let home = t.home_id.clone();
      composite = t
        .add(Item::new_composite(&home, vec![], Vector { x: 0, y: 0 }, 10 * GRID_SIZE, RelationshipToParent::Child))
        .await;
      heading = t.note_with(&composite, "Kyoto", |item| item.flags = Some(NoteFlags::Heading2.bits())).await;
      body = t.note(&composite, "Temples and gardens.", RelationshipToParent::Child).await;
    })
    .await;
    let result = f.call(json!({"changes": [{"item": link(&composite), "convertTo": "page"}]})).await;
    assert!(result.get("error").is_none(), "{result}");
    let page = f.item(&composite).await;
    assert_eq!(page.item_type, ItemType::Page);
    assert_eq!(page.arrange_algorithm, Some(ArrangeAlgorithm::Document));
    assert_eq!(page.title.as_deref(), Some("Kyoto"));
    assert!(f.db.lock().await.item.get(&heading).is_err());
    assert_eq!(f.item(&body).await.parent_id, Some(composite.clone()));
    assert!(result["warnings"][0].as_str().unwrap().contains("can't bring the note back"), "{result}");
    assert_eq!(
      result["changed"][0]["undo"],
      json!({"item": link(&composite), "convertTo": "composite", "set": {"showTitle": false, "w": 10.0}, "clear": ["title"]})
    );
    let undone = f.undo(&result).await;
    assert!(undone.get("error").is_none(), "{undone}");
    let back = f.item(&composite).await;
    assert_eq!(back.item_type, ItemType::Composite);
    assert_eq!((back.title.as_deref(), back.spatial_width_gr), (Some(""), Some(10 * GRID_SIZE)));
    assert_eq!(titles(&f, &composite, false).await, ["Temples and gardens."]);

    // A document page made a composite loses its page settings; the undo gives back those a change can set.
    let result =
      f.call(json!({"changes": [{"item": link(&composite), "convertTo": "page", "set": {"color": 3}}]})).await;
    assert!(result.get("error").is_none(), "{result}");
    let result = f.call(json!({"changes": [{"item": link(&composite), "convertTo": "composite"}]})).await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(result["changed"][0]["undo"]["set"]["color"], 3, "{result}");
    let undone = f.undo(&result).await;
    assert!(undone.get("error").is_none(), "{undone}");
    assert_eq!(f.item(&composite).await.background_color_index, Some(3));
  }

  #[tokio::test]
  async fn only_the_uis_conversions_are_made() {
    let (mut list, mut document, mut empty, mut note, mut home, mut plain) = Default::default();
    let f = Fixture::new(async |t| {
      home = t.home_id.clone();
      list = arranged(t, "List", ArrangeAlgorithm::List).await;
      document = arranged(t, "Doc", ArrangeAlgorithm::Document).await;
      t.note(&document, "Text", RelationshipToParent::Child).await;
      t.note(&document, "Attached", RelationshipToParent::Attachment).await;
      empty = arranged(t, "Empty", ArrangeAlgorithm::Document).await;
      note = t.note(&list, "Note", RelationshipToParent::Child).await;
      plain = arranged(t, "Plain", ArrangeAlgorithm::Document).await;
      t.note(&plain, "Text", RelationshipToParent::Child).await;
    })
    .await;
    let message = async |id: &Uid, to: &str| {
      let found = problems(&f.call(json!({"changes": [{"item": link(id), "convertTo": to}]})).await);
      assert_eq!(found.len(), 1, "{found:?}");
      assert_eq!(found[0].1, "changes[0].convertTo");
      found[0].2.clone()
    };
    assert!(message(&list, "table").await.contains("table layout"));
    assert!(message(&list, "page").await.contains("already"));
    assert!(message(&note, "page").await.contains("add an item of the new type"));
    assert!(message(&document, "composite").await.contains("has attachments"));
    assert!(message(&empty, "composite").await.contains("is empty"));
    assert!(message(&home, "table").await.contains("can't be converted"));
    // Fields given with a conversion are for the new type.
    let found = problems(&f.call(json!({"changes": [{"item": link(&empty), "convertTo": "page"}]})).await);
    assert!(found[0].2.contains("already"), "{found:?}");
    let found = problems(
      &f.call(json!({"changes": [
      {"item": link(&plain), "convertTo": "composite", "set": {"layout": "list"}}]}))
        .await,
    );
    assert!(found.iter().any(|(_, path, _)| path == "changes[0].set.layout"), "{found:?}");
  }
}

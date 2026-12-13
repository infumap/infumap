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

//! An `infumap_update` call read into changes, with the checks that need no database: the shape of each change, a
//! field given beside `set` rather than in it, one change per item, a change that changes nothing, and the limit. The
//! fields in `set` and `clear` are checked when the item, and so its type and place, is known.

use std::collections::HashMap;

use infusdk::item::ItemType;
use infusdk::util::uid::Uid;
use serde_json::{Map, Value};

use super::super::add::{Destination, destination};
use super::super::fields::{Fields, Problem, ProblemCode, Report, SETTINGS, describe};

/// The most changes one call may make.
pub const MAX_CHANGES: usize = 500;

/// The fields `set` takes for some item type, other than the toolbar options, which `SETTINGS` names.
const FIELDS: &[&str] = &[
  "type",
  "title",
  "text",
  "style",
  "indent",
  "url",
  "layout",
  "sort",
  "columns",
  "hiddenColumns",
  "showColumn",
  "hideColumn",
  "removeColumn",
  "rowHeading",
  "value",
  "display",
  "target",
  "x",
  "y",
  "w",
  "h",
  "date",
  "endDate",
  "pinned",
];

/// The types `convertTo` names: the conversions the UI offers are between these.
const CONVERSIONS: &[(&str, ItemType)] =
  &[("page", ItemType::Page), ("table", ItemType::Table), ("composite", ItemType::Composite)];

#[derive(Debug)]
pub struct UpdateCall {
  pub changes: Vec<Change>,
}

#[derive(Debug)]
pub struct RenameField {
  pub from: String,
  pub to: String,
  pub include_links: bool,
}

#[derive(Debug)]
pub struct Change {
  pub rename_field: Option<RenameField>,
  /// `changes[0]`.
  pub path: String,
  pub item: Uid,
  /// The fields to set, read once the item's type is known. Nulls are left out, as in add.
  pub set: Map<String, Value>,
  /// The fields to clear, each with its path.
  pub clear: Vec<(String, String)>,
  /// Where the item goes, add's destinations.
  pub move_to: Option<Destination>,
  /// Whether the item goes to the trash. Alone in its change.
  pub trash: bool,
  /// The type the item is converted to, before its fields are set.
  pub convert_to: Option<ItemType>,
}

/// Reads a call's arguments. Every problem is reported, each at its path; with any, nothing is to be changed.
pub fn parse_call(arguments: &Value) -> Result<UpdateCall, Vec<Problem>> {
  let mut reader = Reader::default();
  let call = reader.call(arguments);
  match call {
    Some(call) if reader.problems.is_empty() => Ok(call),
    _ => Err(reader.problems),
  }
}

#[derive(Default)]
struct Reader {
  problems: Vec<Problem>,
}

impl Report for Reader {
  fn report(&mut self, problem: Problem) {
    self.problems.push(problem);
  }
}

impl Reader {
  fn problem(&mut self, code: ProblemCode, path: &str, message: impl Into<String>) {
    self.problems.push(Problem { code, path: path.to_owned(), message: message.into() });
  }

  fn call(&mut self, arguments: &Value) -> Option<UpdateCall> {
    let mut fields = Fields::write_arguments(arguments, "{\"changes\": […]}", self)?;
    let values = fields.array("changes", true, self);
    fields.finish(self);
    let values = values?;
    if values.is_empty() {
      self.problem(ProblemCode::InvalidInput, "changes", "\"changes\" is empty: give at least one change.");
      return None;
    }
    if values.len() > MAX_CHANGES {
      self.problem(
        ProblemCode::Limit,
        "changes",
        format!(
          "A call can make at most {MAX_CHANGES} changes; this one has {}. Split the work over several calls.",
          values.len()
        ),
      );
      return None;
    }
    let mut changes = Vec::new();
    let mut first_change_of = HashMap::<Uid, String>::new();
    for (index, value) in values.iter().enumerate() {
      let path = format!("changes[{index}]");
      let Some(change) = self.change(value, &path) else { continue };
      if change.rename_field.is_some() && values.len() != 1 {
        self.problem(ProblemCode::InvalidInput, &path, "A field rename must be the only change in the call.");
      }
      match first_change_of.get(&change.item) {
        Some(first) => self.problem(
          ProblemCode::InvalidInput,
          &format!("{path}.item"),
          format!("{first} changes this item too. Give one change per item, with everything that changes in it."),
        ),
        None => {
          first_change_of.insert(change.item.clone(), path.clone());
        }
      }
      changes.push(change);
    }
    Some(UpdateCall { changes })
  }

  fn change(&mut self, value: &Value, path: &str) -> Option<Change> {
    let mut fields = Fields::of(value, path, "A change", self)?;
    let item = fields.link("item", true, self);
    let rename_field = if let Some(value) = fields.value("renameField") {
      let name = fields.path("renameField");
      if ["set", "clear", "moveTo", "convertTo", "trash"].iter().any(|key| fields.has(key)) {
        self.problem(ProblemCode::InvalidInput, &name, "Give only item and renameField in this change.");
      }
      let mut rename = Fields::of(value, &name, "A field rename", self)?;
      let from = rename.string("from", true, self);
      let to = rename.string("to", true, self);
      let include_links = rename.boolean("includeLinks", self).unwrap_or(false);
      rename.finish(self);
      Some(RenameField { from: from?.trim().to_owned(), to: to?.trim().to_owned(), include_links })
    } else {
      None
    };
    let set = match fields.value("set") {
      None => Map::new(),
      Some(Value::Object(set)) => {
        set.iter().filter(|(_, value)| !value.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect()
      }
      Some(other) => {
        self.problem(
          ProblemCode::InvalidInput,
          &fields.path("set"),
          format!("\"set\" needs an object of properties and new values. Received {}.", describe(other)),
        );
        Map::new()
      }
    };
    let clear = match fields.value("clear") {
      None => Vec::new(),
      Some(Value::Array(names)) => {
        let mut clear = Vec::new();
        for (index, name) in names.iter().enumerate() {
          let name_path = format!("{}[{index}]", fields.path("clear"));
          match name {
            Value::String(name) => clear.push((name.clone(), name_path)),
            other => self.problem(
              ProblemCode::InvalidInput,
              &name_path,
              format!("\"clear\" needs property names as strings. Received {}.", describe(other)),
            ),
          }
        }
        clear
      }
      Some(other) => {
        self.problem(
          ProblemCode::InvalidInput,
          &fields.path("clear"),
          format!("\"clear\" needs a list of property names. Received {}.", describe(other)),
        );
        Vec::new()
      }
    };
    let move_to = fields.value("moveTo").map(|value| (value, fields.path("moveTo")));
    let move_to = move_to.and_then(|(value, path)| destination(value, &path, self));
    let trash = match fields.value("trash") {
      None | Some(Value::Bool(false)) => false,
      Some(Value::Bool(true)) => true,
      Some(other) => {
        self.problem(
          ProblemCode::InvalidInput,
          &fields.path("trash"),
          format!("\"trash\" is true, to move the item to the trash, not {}.", describe(other)),
        );
        false
      }
    };
    if trash {
      for name in ["set", "clear", "moveTo", "convertTo"].into_iter().filter(|name| fields.has(name)) {
        self.problem(
          ProblemCode::InvalidInput,
          &fields.path(name),
          format!("\"trash\" moves the item to the trash, so a change with it has nothing else; leave out \"{name}\"."),
        );
      }
    }
    let convert_to = fields.choice("convertTo", CONVERSIONS, false, self);
    if convert_to.is_some() && fields.has("moveTo") {
      // The convert commands replace an item in place, and a change makes one write per item.
      self.problem(
        ProblemCode::InvalidInput,
        &fields.path("moveTo"),
        "An item is converted where it is: convert it in one call and move it in the next, or the other way round.",
      );
    }
    // A field beside "set" is said to go inside it, rather than reported as unknown.
    for name in fields.names() {
      let field =
        FIELDS.iter().copied().chain(SETTINGS.iter().map(|setting| setting.name)).find(|field| *field == name);
      if let Some(field) = field
        && fields.value(field).is_some()
      {
        self.problem(
          ProblemCode::InvalidInput,
          &fields.path(field),
          format!("\"{field}\" goes inside \"set\": {{\"item\": …, \"set\": {{\"{field}\": …}}}}."),
        );
      }
    }
    fields.finish(self);
    let acts = rename_field.is_some() || trash || ["moveTo", "convertTo"].iter().any(|name| fields.has(name));
    if set.is_empty() && clear.is_empty() && !acts {
      self.problem(
        ProblemCode::Unchanged,
        path,
        "Use \"set\" to change properties, \"clear\" to remove them, \"moveTo\" to move the item, \
         \"convertTo\" to change its type, or \"trash\": true to trash it.",
      );
    }
    Some(Change { path: path.to_owned(), item: item?, rename_field, set, clear, move_to, trash, convert_to })
  }
}

#[cfg(test)]
mod tests {
  use super::super::super::add::Place;
  use super::*;
  use serde_json::json;

  const NOTE: &str = "infumap://fedcba9876543210fedcba9876543210";
  const PAGE: &str = "infumap://0123456789abcdef0123456789abcdef";

  fn problems(arguments: Value) -> Vec<(ProblemCode, String, String)> {
    parse_call(&arguments)
      .err()
      .unwrap_or_default()
      .into_iter()
      .map(|problem| (problem.code, problem.path, problem.message))
      .collect()
  }

  #[test]
  fn changes_are_read_with_their_fields_and_nulls_left_out() {
    let call = parse_call(&json!({"changes": [
      {"item": NOTE, "set": {"text": "Kyoto", "url": null}, "clear": ["h"]},
      {"item": PAGE, "set": {"title": "Trip"}, "clear": null},
    ]}))
    .unwrap_or_else(|problems| panic!("{problems:?}"));
    assert_eq!(call.changes.len(), 2);
    assert_eq!(call.changes[0].item, "fedcba9876543210fedcba9876543210");
    assert_eq!(Value::Object(call.changes[0].set.clone()), json!({"text": "Kyoto"}));
    assert_eq!(call.changes[0].clear, [("h".to_owned(), "changes[0].clear[0]".to_owned())]);
    assert!(call.changes[1].clear.is_empty());
  }

  #[test]
  fn a_change_is_shaped_as_the_tool_says() {
    assert_eq!(
      problems(json!({"changes": [{"item": NOTE, "title": "Trip"}]})),
      [
        (
          ProblemCode::InvalidInput,
          "changes[0].title".to_owned(),
          "\"title\" goes inside \"set\": {\"item\": …, \"set\": {\"title\": …}}.".to_owned()
        ),
        (
          ProblemCode::Unchanged,
          "changes[0]".to_owned(),
          "This change changes nothing: give the fields to change in \"set\", the fields to remove in \"clear\", where \
           to move it in \"moveTo\", what to convert it to in \"convertTo\", or \"trash\": true."
            .to_owned()
        )
      ]
    );
    let found = problems(json!({"changes": [{"item": NOTE, "set": "Trip", "clear": "url", "colour": 3}]}));
    let messages = found.iter().map(|(_, path, message)| format!("{path}: {message}")).collect::<Vec<_>>();
    assert_eq!(
      messages,
      [
        "changes[0].set: \"set\" is an object of the fields to change and their new values, not a string.",
        "changes[0].clear: \"clear\" is a list of field names, not a string.",
        "changes[0].colour: A change has no field \"colour\". Its fields are \"item\", \"set\", \"clear\", \"moveTo\", \"trash\", \"convertTo\".",
        "changes[0]: This change changes nothing: give the fields to change in \"set\", the fields to remove in \
         \"clear\", where to move it in \"moveTo\", what to convert it to in \"convertTo\", or \"trash\": true.",
      ]
    );
    assert_eq!(problems(json!({"changes": [{"set": {"title": "T"}}]}))[0].1, "changes[0].item");
    let call = parse_call(&json!({"changes": [
      {"item": NOTE, "moveTo": {"into": PAGE, "after": NOTE}}, {"item": PAGE, "trash": true}]}))
    .unwrap_or_else(|problems| panic!("{problems:?}"));
    assert!(matches!(&call.changes[0].move_to, Some(Destination::Into { place: Place::After(_), .. })));
    assert!(call.changes[1].trash && call.changes[1].move_to.is_none());
    assert_eq!(
      problems(json!({"changes": [{"item": NOTE, "trash": true, "moveTo": {"into": PAGE}}]}))[0].2,
      "\"trash\" moves the item to the trash, so a change with it has nothing else; leave out \"moveTo\"."
    );
    assert_eq!(problems(json!({"changes": [{"item": NOTE, "trash": false}]}))[0].0, ProblemCode::Unchanged);
    assert_eq!(problems(json!({"changes": [{"item": NOTE, "trash": "yes"}]}))[0].1, "changes[0].trash");
    assert_eq!(
      problems(json!({"changes": [{"item": NOTE, "moveTo": {"below": PAGE, "after": NOTE}}]}))[0].1,
      "changes[0].moveTo.after"
    );
    let call = parse_call(&json!({"changes": [{"item": NOTE, "convertTo": "page", "set": {"title": "Trip"}}]}))
      .unwrap_or_else(|problems| panic!("{problems:?}"));
    assert_eq!(call.changes[0].convert_to, Some(ItemType::Page));
    assert_eq!(problems(json!({"changes": [{"item": NOTE, "convertTo": "note"}]}))[0].1, "changes[0].convertTo");
    assert_eq!(
      problems(json!({"changes": [{"item": NOTE, "convertTo": "page", "moveTo": {"into": PAGE}}]}))[0].1,
      "changes[0].moveTo"
    );
    assert_eq!(
      problems(json!({"changes": [{"item": NOTE, "convertTo": "page", "trash": true}]}))[0].1,
      "changes[0].convertTo"
    );
    assert_eq!(problems(json!({"changes": [{"item": NOTE, "set": {}}]}))[0].0, ProblemCode::Unchanged);
    assert_eq!(problems(json!({"changes": [{"item": NOTE, "set": {"text": null}}]}))[0].0, ProblemCode::Unchanged);
  }

  #[test]
  fn one_change_per_item_and_at_most_the_limit() {
    let found = problems(json!({"changes": [
      {"item": NOTE, "set": {"text": "a"}}, {"item": PAGE, "set": {"title": "b"}}, {"item": NOTE, "clear": ["url"]}]}));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, "changes[2].item");
    assert_eq!(
      found[0].2,
      "changes[0] changes this item too. Give one change per item, with everything that changes in it."
    );

    let many = (0..=MAX_CHANGES).map(|_| json!({"item": NOTE, "set": {"text": "a"}})).collect::<Vec<_>>();
    let found = problems(json!({ "changes": many }));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, ProblemCode::Limit);
    assert_eq!(problems(json!({"changes": []}))[0].2, "\"changes\" is empty: give at least one change.");
    assert_eq!(problems(json!([]))[0].2, "The arguments are an object, {\"changes\": […]}, not a list.");
  }
}

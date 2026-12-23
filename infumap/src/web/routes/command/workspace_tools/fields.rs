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

//! What the write tools, `infumap_add` and `infumap_update`, share: problems, the reader for a call's JSON objects,
//! and the item fields with their names, values and checks, so a field reads the same in both. The settings at the
//! end, the item toolbars' options, are one table of name, value and how it is stored, which is also how an item's
//! current value is read back.
//!
//! The JSON is read by hand rather than with serde's derive. Serde stops at the first problem and reports it without
//! the field's path; a model fixes a call best when it is told every problem at once, each at its path, in words that
//! say what to do instead.

use infusdk::item::{
  ArrangeAlgorithm, CompositeFlags, DividerDirection, IMAGE_NO_CROP_FLAG, Item, ItemIconMode, ItemType, NoteFlags,
  PAGE_HIDE_DOCUMENT_TITLE_FLAG, PAGE_SHOW_TABLE_COL_HEADER_FLAG, PAGE_TABLE_WRAP_ROWS_FLAG, RatingType,
  RelationshipToParent, TableColumnAlign, TableFlags, is_x_sizeable_item_type,
};
use infusdk::util::geometry::GRID_SIZE;
use infusdk::util::uid::Uid;
use serde_json::{Map, Value};
use time::{Date, Month};

use super::column::Column;
use super::item_id_argument;

/// The largest size, in blocks, a write may give.
pub const MAX_SIZE_BL: f64 = 200.0;

/// What holds an item, which decides how it is placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::web::routes::command) enum Holder {
  Spatial,
  Calendar,
  /// A document, list, grid, catalog or justified page.
  Ordered,
  Composite,
  TableRows,
  Attachment,
  Root,
}

impl Holder {
  pub fn of_layout(layout: ArrangeAlgorithm) -> Holder {
    match layout {
      ArrangeAlgorithm::SpatialStretch => Holder::Spatial,
      ArrangeAlgorithm::Calendar => Holder::Calendar,
      ArrangeAlgorithm::Table => Holder::TableRows,
      _ => Holder::Ordered,
    }
  }

  pub fn of(item: &Item, parent: Option<&Item>) -> Holder {
    let Some(parent) = parent else { return Holder::Root };
    match (&item.relationship_to_parent, parent.item_type) {
      (RelationshipToParent::Attachment, _) => Holder::Attachment,
      (_, ItemType::Composite) => Holder::Composite,
      (_, ItemType::Table) => Holder::TableRows,
      (_, ItemType::Page) => parent.arrange_algorithm.map_or(Holder::Ordered, Holder::of_layout),
      _ => Holder::Root,
    }
  }
}

/// Size belongs to the item even when its layout fits it to the available space. A link stores its own size
/// independently of its target. A divider uses only the dimension along its direction.
pub fn size_fields(item_type: ItemType) -> &'static [&'static str] {
  match item_type {
    ItemType::Note | ItemType::Table | ItemType::Link | ItemType::Divider => &["w", "h"],
    _ if is_x_sizeable_item_type(item_type) => &["w"],
    _ => &[],
  }
}

/// Where problems go. Each is at a path in the call, as `additions[0].items[1].text`.
pub trait Report {
  fn report(&mut self, problem: Problem);
}

impl dyn Report + '_ {
  pub fn problem(&mut self, path: &str, message: impl Into<String>) {
    self.report(Problem { code: ProblemCode::InvalidInput, path: path.to_owned(), message: message.into() });
  }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProblemCode {
  InvalidInput,
  Limit,
  NotFound,
  OutsideScope,
  OccupiedCell,
  AmbiguousAnchor,
  /// A special page, or a change the UI wouldn't let the user make there.
  Protected,
  /// A change that names nothing to change.
  Unchanged,
}

impl ProblemCode {
  pub fn as_str(self) -> &'static str {
    match self {
      ProblemCode::InvalidInput => "invalid_input",
      ProblemCode::Limit => "limit",
      ProblemCode::NotFound => "not_found",
      ProblemCode::OutsideScope => "outside_scope",
      ProblemCode::OccupiedCell => "occupied_cell",
      ProblemCode::AmbiguousAnchor => "ambiguous_anchor",
      ProblemCode::Protected => "protected",
      ProblemCode::Unchanged => "unchanged",
    }
  }
}

#[derive(Debug, PartialEq)]
pub struct Problem {
  pub code: ProblemCode,
  /// Where in the call, as `additions[0].items[1].text`.
  pub path: String,
  pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoteStyle {
  Paragraph,
  Heading1,
  Heading2,
  Heading3,
  Heading4,
  Bullet,
  Numbered,
  Code,
}

impl NoteStyle {
  pub fn flags(self) -> NoteFlags {
    match self {
      NoteStyle::Paragraph => NoteFlags::None,
      NoteStyle::Heading1 => NoteFlags::Heading1,
      NoteStyle::Heading2 => NoteFlags::Heading2,
      NoteStyle::Heading3 => NoteFlags::Heading3,
      NoteStyle::Heading4 => NoteFlags::Heading4,
      NoteStyle::Bullet => NoteFlags::Bullet1,
      NoteStyle::Numbered => NoteFlags::Numbered,
      NoteStyle::Code => NoteFlags::Code,
    }
  }

  pub fn is_list(self) -> bool {
    matches!(self, NoteStyle::Bullet | NoteStyle::Numbered)
  }

  /// The style a note's flags give it, as the client draws it: code over headings over lists.
  pub fn of(flags: NoteFlags) -> NoteStyle {
    [
      (NoteFlags::Code, NoteStyle::Code),
      (NoteFlags::Heading1, NoteStyle::Heading1),
      (NoteFlags::Heading2, NoteStyle::Heading2),
      (NoteFlags::Heading3, NoteStyle::Heading3),
      (NoteFlags::Heading4, NoteStyle::Heading4),
      (NoteFlags::Bullet1, NoteStyle::Bullet),
      (NoteFlags::Numbered, NoteStyle::Numbered),
    ]
    .into_iter()
    .find(|(flag, _)| flags.bits() & flag.bits() != 0)
    .map_or(NoteStyle::Paragraph, |(_, style)| style)
  }

  pub fn name(self) -> &'static str {
    STYLES.iter().find(|(_, style)| *style == self).map_or("paragraph", |(name, _)| *name)
  }
}

/// Every flag a note style sets, which a new style replaces.
pub const NOTE_STYLE_FLAGS: NoteFlags = NoteFlags::Heading1
  .union(NoteFlags::Heading2)
  .union(NoteFlags::Heading3)
  .union(NoteFlags::Heading4)
  .union(NoteFlags::Bullet1)
  .union(NoteFlags::Numbered)
  .union(NoteFlags::Code);
/// A note's indent level is stored in these two flags, as a number from 0 to 3.
pub const NOTE_INDENT_FLAGS: NoteFlags = NoteFlags::Indent1.union(NoteFlags::Indent2);
pub const NOTE_INDENT_SHIFT: i64 = 13;
/// A note's indent level, as the client's NOTE_INDENT_MAX_LEVEL.
pub const MAX_INDENT: i64 = 3;

#[derive(Debug)]
pub struct ColumnSpec {
  pub name: String,
  /// None is left, as stored.
  pub align: Option<TableColumnAlign>,
  pub w: Option<f64>,
}

/// The sort control's choices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
  Manual,
  Title {
    descending: bool,
  },
  Type,
  /// A column, counted from 0 as stored.
  Column {
    index: usize,
    descending: bool,
  },
}

impl Sort {
  /// The sort a stored `orderChildrenBy` is, if it is one the sort control offers.
  pub fn of(order_children_by: &str) -> Option<Sort> {
    let (key, descending) = match order_children_by {
      "" => return Some(Sort::Manual),
      order => match (order.strip_suffix("[ASC]"), order.strip_suffix("[DESC]")) {
        (Some(key), _) => (key, false),
        (_, Some(key)) => (key, true),
        _ => return None,
      },
    };
    match key {
      "value" => Some(Sort::Title { descending }),
      "type" if !descending => Some(Sort::Type),
      key => key.strip_prefix("value@")?.parse().ok().map(|index| Sort::Column { index, descending }),
    }
  }

  /// As a call gives it: a column by its number from 0.
  pub fn to_json(self) -> Value {
    match self {
      Sort::Manual => Value::from("manual"),
      Sort::Title { descending: false } => Value::from("title"),
      Sort::Title { descending: true } => Value::from("title_desc"),
      Sort::Type => Value::from("type"),
      Sort::Column { index, descending } => {
        let mut sort = serde_json::json!({ "column": index });
        if descending {
          sort["descending"] = Value::Bool(true);
        }
        sort
      }
    }
  }

  /// The stored `orderChildrenBy`, which SortOrder::parse reads.
  pub fn order_children_by(self) -> String {
    let direction = |descending| if descending { "[DESC]" } else { "[ASC]" };
    match self {
      Sort::Manual => String::new(),
      Sort::Title { descending } => format!("value{}", direction(descending)),
      Sort::Type => "type[ASC]".to_owned(),
      Sort::Column { index: 0, descending } => format!("value{}", direction(descending)),
      Sort::Column { index, descending } => format!("value@{index}{}", direction(descending)),
    }
  }
}

pub const LAYOUTS: &[(&str, ArrangeAlgorithm)] = &[
  ("spatial", ArrangeAlgorithm::SpatialStretch),
  ("document", ArrangeAlgorithm::Document),
  ("list", ArrangeAlgorithm::List),
  ("grid", ArrangeAlgorithm::Grid),
  ("catalog", ArrangeAlgorithm::Catalog),
  ("justified", ArrangeAlgorithm::Justified),
  ("calendar", ArrangeAlgorithm::Calendar),
  ("table", ArrangeAlgorithm::Table),
];

pub const STYLES: &[(&str, NoteStyle)] = &[
  ("paragraph", NoteStyle::Paragraph),
  ("heading1", NoteStyle::Heading1),
  ("heading2", NoteStyle::Heading2),
  ("heading3", NoteStyle::Heading3),
  ("heading4", NoteStyle::Heading4),
  ("bullet", NoteStyle::Bullet),
  ("numbered", NoteStyle::Numbered),
  ("code", NoteStyle::Code),
];

pub const RATING_DISPLAYS: &[(&str, RatingType)] = &[
  ("stars", RatingType::Star),
  ("number", RatingType::Number),
  ("horizontal_bar", RatingType::HorizontalBar),
  ("vertical_bar", RatingType::VerticalBar),
];

pub const ALIGNS: &[(&str, Option<TableColumnAlign>)] =
  &[("left", None), ("center", Some(TableColumnAlign::Center)), ("right", Some(TableColumnAlign::Right))];

pub fn title(fields: &mut Fields, reader: &mut dyn Report) -> Option<String> {
  let title = fields.string("title", true, reader)?;
  if title.trim().is_empty() {
    reader.problem(&fields.path("title"), "\"title\" is empty.");
    return None;
  }
  if title.contains('\n') {
    reader.problem(&fields.path("title"), "A title is one line.");
    return None;
  }
  Some(title.trim().to_owned())
}

/// Add and move share the same destination vocabulary. Only a move can
/// clear a name explicitly or restore order relative to another attachment.
pub(super) fn destination_schema(moving: bool) -> Value {
  let field = if moving {
    "Select a missing field. An empty string clears the name. Omit to retain it when attaching."
  } else {
    "Give one item and a nonempty name such as Summary. Omit for unnamed attachments."
  };
  serde_json::json!({
    "type": "object",
    "description": "Choose into, attachTo with optional field, or stackBelow to group items in one composite.",
    "properties": {
      "into": {"type":"string"}, "attachTo": {"type":"string"}, "stackBelow": {"type":"string"},
      "field": {"type":"string", "description":field},
      "position": {"type":"string","enum":["start","end"]}, "after": {"type":"string"}, "before": {"type":"string"}
    },
    "additionalProperties": false
  })
}

pub fn columns(fields: &mut Fields, required: bool, reader: &mut dyn Report) -> Option<Vec<ColumnSpec>> {
  let path = fields.path("columns");
  let values = fields.array("columns", required, reader)?;
  column_list(values, &path, true, reader)
}

/// Only the visible list starts with a row heading. Hidden entries are all field columns.
pub fn column_list(values: &[Value], path: &str, visible: bool, reader: &mut dyn Report) -> Option<Vec<ColumnSpec>> {
  if visible && values.is_empty() {
    reader.problem(path, "\"columns\" needs at least one column.");
    return None;
  }
  let mut columns = Vec::new();
  let mut names = std::collections::HashSet::new();
  let mut complete = true;
  for (index, value) in values.iter().enumerate() {
    let entry = format!("{path}[{index}]");
    let (name, align, w, name_path) = if let Some(name) = value.as_str() {
      (Some(name.to_owned()), None, None, entry.clone())
    } else {
      let Some(mut column) = Fields::of(value, &entry, "A column name or settings object", reader) else {
        complete = false;
        continue;
      };
      let name = column.string("name", true, reader);
      let align = column.choice("align", ALIGNS, false, reader).flatten();
      let w = column.number("w", reader);
      column.finish(reader);
      (name, align, w, column.path("name"))
    };
    if (!visible || index > 0)
      && let Some(name) = name.as_deref().map(str::trim)
    {
      if name.is_empty() {
        reader.problem(&name_path, "Give a nonempty field name.");
      } else if !names.insert(name.to_ascii_lowercase()) {
        reader.problem(&name_path, format!("Another column already shows field {name:?}."));
      }
    }
    if let Some(w) = w
      && !(1.0..=MAX_SIZE_BL).contains(&w)
    {
      reader.problem(&format!("{entry}.w"), format!("A column's \"w\" is in blocks, from 1 to {MAX_SIZE_BL}."));
    }
    if name.as_ref().is_some_and(|name| name.contains(['\n', '\r'])) {
      reader.problem(&name_path, "A column's name is one line.");
    }
    match name {
      Some(name) => columns.push(ColumnSpec { name: name.trim().to_owned(), align, w }),
      None => complete = false,
    }
  }
  complete.then_some(columns)
}

/// The sort control's choices. A column is named or numbered from 0, just as in a read.
pub fn sort(fields: &mut Fields, columns: &[ColumnSpec], reader: &mut dyn Report) -> Option<Sort> {
  let path = fields.path("sort");
  let value = fields.value("sort")?;
  let choices = "\"manual\", \"title\", \"title_desc\" or \"type\"";
  match value {
    Value::String(text) => match text.as_str() {
      "manual" => Some(Sort::Manual),
      "title" => Some(Sort::Title { descending: false }),
      "title_desc" => Some(Sort::Title { descending: true }),
      "type" => Some(Sort::Type),
      other => {
        let column = if columns.is_empty() { "" } else { ", or {\"column\": …, \"descending\": …}" };
        reader.problem(&path, format!("\"sort\" can't be \"{other}\". It is {choices}{column}."));
        None
      }
    },
    Value::Object(_) => {
      let mut sort = Fields::of(value, &path, "A column sort", reader)?;
      let column = sort.value("column");
      let descending = sort.boolean("descending", reader).unwrap_or(false);
      sort.finish(reader);
      if columns.is_empty() {
        reader.problem(&path, "Only a table, or a page with the table layout, sorts by a column.");
        return None;
      }
      let result = column
        .ok_or_else(|| "Give the column to sort by.".to_owned())
        .and_then(Column::parse)
        .and_then(|column| column.resolve(columns.iter().map(|c| c.name.as_str())));
      match result {
        Ok(index) => Some(Sort::Column { index, descending }),
        Err(message) => {
          reader.problem(&format!("{path}.column"), message);
          None
        }
      }
    }
    other => {
      reader.problem(&path, format!("\"sort\" is {choices}, not {}.", describe(other)));
      None
    }
  }
}

/// Why a layout takes no sort, or None when it offers the sort control.
pub fn layout_without_sort(layout: ArrangeAlgorithm) -> Option<&'static str> {
  match layout {
    ArrangeAlgorithm::SpatialStretch => Some("A spatial page has no sort: its items are placed by position."),
    ArrangeAlgorithm::Document => Some("A document page has no sort: it always shows its items in the order given."),
    ArrangeAlgorithm::Calendar => Some("A calendar page has no sort: it places its items by date."),
    _ => None,
  }
}

/// Why a note's text can't be stored as given: a note is one block, and Markdown blocks in it would show as literal
/// characters. Inline bold, italic and links are fine. It errs toward rejecting: of the failures expected, this one
/// costs the user most, since a page full of `#` and `-` has to be fixed by hand.
pub fn block_markdown(text: &str, style: NoteStyle) -> Option<String> {
  let lines = text.lines().collect::<Vec<_>>();
  let fence = |line: &&str| {
    let line = line.trim_start();
    line.starts_with("```") || line.starts_with("~~~")
  };
  if style == NoteStyle::Code {
    return lines
      .iter()
      .any(fence)
      .then(|| "Leave out the ``` fences: a code note's text is the code itself.".to_owned());
  }
  let one_line = text.trim().lines().count() == 1;
  let split = "A note is one block: put each heading, paragraph and list item in a note of its own, in order.";
  let table_row = |line: &&str| line.trim_start().starts_with('|') && line.matches('|').count() >= 2;
  let delimiter_row = |line: &&str| {
    let line = line.trim();
    line.contains("---") && line.chars().all(|ch| matches!(ch, '|' | '-' | ':' | ' '))
  };
  if lines.iter().any(table_row) && lines.iter().any(delimiter_row) {
    return Some("A Markdown table can't be a note. Use a table item: columns, and a row item per row.".to_owned());
  }
  if lines.iter().any(fence) {
    return Some(format!(
      "Code is a note of its own with \"style\": \"code\", without the ``` fences.{}",
      if one_line { "" } else { " Put any text around it in separate notes." }
    ));
  }
  if let Some(level) = lines.iter().find_map(|line| heading_level(line)) {
    let level = level.min(4);
    return Some(if one_line {
      format!("A heading is a note with \"style\": \"heading{level}\" and its text without the #s.")
    } else {
      format!("{split} A heading is a note with \"style\": \"heading{level}\", without the #s.")
    });
  }
  // Seen from models asked for a quote: Infumap has no quote style, so the > would show as it is.
  if lines.iter().any(|line| quote_marker(line)) {
    return Some("A note has no quote style: give the quoted text without the >.".to_owned());
  }
  for (style, marker) in [("bullet", list_marker as fn(&str) -> bool), ("numbered", numbered_marker)] {
    if lines.iter().any(|line| marker(line)) {
      return Some(if one_line {
        format!("A list item is a note with \"style\": \"{style}\" and its text without the marker.")
      } else {
        format!("{split} A list item is a note with \"style\": \"{style}\", without the marker; \"indent\" nests it.")
      });
    }
  }
  if text.trim().lines().any(|line| line.trim().is_empty()) {
    return Some("A note is one paragraph. Make each paragraph its own note.".to_owned());
  }
  None
}

/// An ATX heading's level: up to three spaces, one to six #s, then a space or the line's end.
fn heading_level(line: &str) -> Option<usize> {
  let indent = line.len() - line.trim_start_matches(' ').len();
  let rest = &line[indent..];
  let level = rest.len() - rest.trim_start_matches('#').len();
  let after = &rest[level..];
  (indent <= 3 && (1..=6).contains(&level) && (after.is_empty() || after.starts_with([' ', '\t']))).then_some(level)
}

/// A blockquote line: up to three spaces, then > and the quote.
fn quote_marker(line: &str) -> bool {
  let indent = line.len() - line.trim_start_matches(' ').len();
  indent <= 3 && line[indent..].starts_with('>') && !line[indent + 1..].trim().is_empty()
}

fn list_marker(line: &str) -> bool {
  let rest = line.trim_start();
  rest.len() > 2
    && rest.starts_with(['-', '*', '+'])
    && rest[1..].starts_with([' ', '\t'])
    && !rest[2..].trim().is_empty()
}

fn numbered_marker(line: &str) -> bool {
  let rest = line.trim_start();
  let digits = rest.len() - rest.trim_start_matches(|ch: char| ch.is_ascii_digit()).len();
  let after = &rest[digits..];
  (1..=9).contains(&digits)
    && after.starts_with(['.', ')'])
    && after[1..].starts_with([' ', '\t'])
    && !after[1..].trim().is_empty()
}

pub fn describe(value: &Value) -> &'static str {
  match value {
    Value::Null => "null",
    Value::Bool(_) => "true or false",
    Value::Number(_) => "a number",
    Value::String(_) => "a string",
    Value::Array(_) => "a list",
    Value::Object(_) => "an object",
  }
}

pub fn capitalized(text: &str) -> String {
  let mut chars = text.chars();
  chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// An object's fields, read one by one. Each field read is recorded, so `finish` can name the ones left over.
pub struct Fields<'v> {
  map: &'v Map<String, Value>,
  pub path: String,
  /// What the object is, for messages: "a note", "A destination".
  pub kind: &'static str,
  known: Vec<&'static str>,
}

impl<'v> Fields<'v> {
  pub fn write_arguments(value: &'v Value, shape: &str, reader: &mut dyn Report) -> Option<Fields<'v>> {
    if let Some((path, example)) = crate::ai::write_contract::obsolete(value) {
      reader.problem(&path, format!("This request is incompatible with the current write tools. {example}"));
      return None;
    }
    Self::arguments(value, shape, reader)
  }

  pub fn arguments(value: &'v Value, shape: &str, reader: &mut dyn Report) -> Option<Fields<'v>> {
    match value {
      Value::Object(map) => Some(Fields { map, path: String::new(), kind: "The call", known: Vec::new() }),
      other => {
        reader.problem("", format!("The arguments are an object, {shape}, not {}.", describe(other)));
        None
      }
    }
  }

  pub fn of(value: &'v Value, path: &str, kind: &'static str, reader: &mut dyn Report) -> Option<Fields<'v>> {
    match value {
      Value::Object(map) => Some(Fields { map, path: path.to_owned(), kind, known: Vec::new() }),
      other => {
        reader.problem(path, format!("{kind} is an object; {path} is {}.", describe(other)));
        None
      }
    }
  }

  pub fn path(&self, name: &str) -> String {
    if self.path.is_empty() { name.to_owned() } else { format!("{}.{name}", self.path) }
  }

  /// A field's value. A null is taken as left out, as models often send one for an optional field.
  pub fn value(&mut self, name: &'static str) -> Option<&'v Value> {
    if !self.known.contains(&name) {
      self.known.push(name);
    }
    self.map.get(name).filter(|value| !value.is_null())
  }

  pub fn has(&self, name: &str) -> bool {
    self.map.get(name).is_some_and(|value| !value.is_null())
  }

  /// The names of the fields given, nulls included.
  pub fn names(&self) -> Vec<String> {
    self.map.keys().cloned().collect()
  }

  fn missing(&self, name: &str, reader: &mut dyn Report) {
    reader.problem(&self.path(name), format!("{} needs \"{name}\".", capitalized(self.kind)));
  }

  /// An omitted attachment name leaves it unnamed. An empty name is an error.
  pub fn field_name(&mut self, reader: &mut dyn Report) -> Option<String> {
    let name = self.string("field", false, reader)?;
    let name = name.trim();
    if name.is_empty() {
      reader.problem(&self.path("field"), "Give a nonempty field name or omit field.");
      return None;
    }
    Some(name.to_owned())
  }

  pub fn string(&mut self, name: &'static str, required: bool, reader: &mut dyn Report) -> Option<String> {
    match self.value(name) {
      Some(Value::String(text)) => Some(text.clone()),
      Some(other) => {
        reader.problem(&self.path(name), format!("\"{name}\" is a string, not {}.", describe(other)));
        None
      }
      None => {
        if required {
          self.missing(name, reader);
        }
        None
      }
    }
  }

  /// A JSON number, or a number in a string, as models sometimes send.
  pub fn number(&mut self, name: &'static str, reader: &mut dyn Report) -> Option<f64> {
    let number = match self.value(name)? {
      Value::Number(number) => number.as_f64(),
      Value::String(text) => text.trim().parse::<f64>().ok(),
      _ => None,
    };
    match number.filter(|number| number.is_finite()) {
      Some(number) => Some(number),
      None => {
        reader.problem(&self.path(name), format!("\"{name}\" is a number."));
        None
      }
    }
  }

  pub fn size(&mut self, item_type: ItemType, reader: &mut dyn Report) -> (Option<f64>, Option<f64>) {
    let names = size_fields(item_type);
    let mut dimension = |name| {
      if !names.contains(&name) {
        return None;
      }
      let value = self.number(name, reader)?;
      if !(1.0..=MAX_SIZE_BL).contains(&value) {
        reader.problem(&self.path(name), format!("\"{name}\" is in blocks, from 1 to {MAX_SIZE_BL}."));
        return None;
      }
      Some(value)
    };
    (dimension("w"), dimension("h"))
  }

  pub fn integer(&mut self, name: &'static str, required: bool, reader: &mut dyn Report) -> Option<i64> {
    if !self.has(name) {
      if required {
        self.missing(name, reader);
      }
      self.value(name);
      return None;
    }
    let number = self.number(name, reader)?;
    if number.fract() != 0.0 || number.abs() > 1e12 {
      reader.problem(&self.path(name), format!("\"{name}\" is a whole number."));
      return None;
    }
    Some(number as i64)
  }

  pub fn boolean(&mut self, name: &'static str, reader: &mut dyn Report) -> Option<bool> {
    match self.value(name)? {
      Value::Bool(value) => Some(*value),
      Value::String(text) if text == "true" => Some(true),
      Value::String(text) if text == "false" => Some(false),
      other => {
        reader.problem(&self.path(name), format!("\"{name}\" is true or false, not {}.", describe(other)));
        None
      }
    }
  }

  pub fn choice<T: Clone>(
    &mut self,
    name: &'static str,
    choices: &[(&str, T)],
    required: bool,
    reader: &mut dyn Report,
  ) -> Option<T> {
    let listed = || choices.iter().map(|(choice, _)| format!("\"{choice}\"")).collect::<Vec<_>>().join(", ");
    match self.value(name) {
      Some(Value::String(text)) => match choices.iter().find(|(choice, _)| choice == text) {
        Some((_, value)) => Some(value.clone()),
        None => {
          reader.problem(&self.path(name), format!("\"{name}\" can't be \"{text}\". It is one of {}.", listed()));
          None
        }
      },
      Some(other) => {
        reader.problem(&self.path(name), format!("\"{name}\" is one of {}, not {}.", listed(), describe(other)));
        None
      }
      None => {
        if required {
          reader
            .problem(&self.path(name), format!("{} needs \"{name}\": one of {}.", capitalized(self.kind), listed()));
        }
        None
      }
    }
  }

  /// An item's infumap:// link, as reads and results give it.
  pub fn link(&mut self, name: &'static str, required: bool, reader: &mut dyn Report) -> Option<Uid> {
    let text = self.string(name, required, reader)?;
    match item_id_argument(&text) {
      Some(item_id) => Some(item_id),
      None => {
        reader.problem(
          &self.path(name),
          format!("\"{name}\" is an item's infumap:// link, from a read or an earlier result."),
        );
        None
      }
    }
  }

  pub fn array(&mut self, name: &'static str, required: bool, reader: &mut dyn Report) -> Option<&'v Vec<Value>> {
    match self.value(name) {
      Some(Value::Array(values)) => Some(values),
      Some(other) => {
        reader.problem(&self.path(name), format!("\"{name}\" is a list, not {}.", describe(other)));
        None
      }
      None => {
        if required {
          self.missing(name, reader);
        }
        None
      }
    }
  }

  /// A calendar day, as "YYYY-MM-DD". No time of day: chat requests don't carry the user's timezone.
  pub fn date(&mut self, name: &'static str, reader: &mut dyn Report) -> Option<Date> {
    let text = match self.value(name)? {
      Value::String(text) => text.trim().to_owned(),
      other => {
        reader
          .problem(&self.path(name), format!("\"{name}\" is a date string \"YYYY-MM-DD\", not {}.", describe(other)));
        return None;
      }
    };
    let parsed = (text.len() == 10 && text.as_bytes()[4] == b'-' && text.as_bytes()[7] == b'-')
      .then(|| {
        let year = text[0..4].parse::<i32>().ok()?;
        let month = Month::try_from(text[5..7].parse::<u8>().ok()?).ok()?;
        let day = text[8..10].parse::<u8>().ok()?;
        Date::from_calendar_date(year, month, day).ok()
      })
      .flatten();
    if parsed.is_none() {
      let time = if text.len() > 10 { ", with no time of day" } else { "" };
      reader.problem(&self.path(name), format!("\"{name}\" is a day, as \"YYYY-MM-DD\"{time}."));
    }
    parsed
  }

  /// Reports the fields nothing read. A near miss, such as "end_date" for "endDate", is named.
  pub fn finish(&self, reader: &mut dyn Report) {
    let normalize = |name: &str| name.chars().filter(|ch| *ch != '_' && *ch != '-').collect::<String>().to_lowercase();
    for name in self.map.keys().filter(|name| !self.known.contains(&name.as_str())) {
      let near = self.known.iter().find(|known| normalize(known) == normalize(name));
      let message = match near {
        Some(known) => format!("Unknown property \"{name}\". Did you mean \"{known}\"?"),
        None => {
          let known = self.known.iter().map(|known| format!("\"{known}\"")).collect::<Vec<_>>().join(", ");
          format!("{} has no property \"{name}\". Its properties are {known}.", capitalized(self.kind))
        }
      };
      reader.problem(&self.path(name), message);
    }
  }
}

/// An item toolbar option's value.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingValue {
  Bool(bool),
  Choice(&'static str),
  Number(f64),
  Icon(Icon),
}

impl SettingValue {
  /// As a call gives it.
  pub fn to_json(&self) -> Value {
    match self {
      SettingValue::Bool(value) => Value::Bool(*value),
      SettingValue::Choice(choice) => Value::from(*choice),
      SettingValue::Number(number) if number.fract() == 0.0 && number.abs() < 1e15 => Value::from(*number as i64),
      SettingValue::Number(number) => Value::from(*number),
      SettingValue::Icon(Icon::Auto) => Value::from("auto"),
      SettingValue::Icon(Icon::None) => Value::from("none"),
      SettingValue::Icon(Icon::Emoji(emoji)) => Value::from(emoji.as_str()),
    }
  }
}

/// The Item icon popup's choices. Its favicon mode isn't one: the popup never sets it.
#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
  Auto,
  None,
  Emoji(String),
}

pub enum SettingKind {
  Bool,
  Choice(&'static [&'static str]),
  /// From `min` to `max`, both included; `whole` for counts and sizes in blocks.
  Number {
    min: f64,
    max: f64,
    whole: bool,
  },
  Icon,
}

/// An option an item toolbar or one of its popups sets: its name in the write tools, the item types that have it, how
/// its value is stored, and how the stored value is read back.
pub struct Setting {
  pub name: &'static str,
  pub types: &'static [ItemType],
  /// For a page, the layouts that use it, as the toolbar offers it only for them; empty for every layout. It is stored
  /// whatever the layout, so switching layout loses nothing, but setting it on a page that doesn't show it would do
  /// nothing the model could see.
  pub layouts: &'static [ArrangeAlgorithm],
  pub kind: SettingKind,
  pub apply: fn(&mut Item, &SettingValue),
  /// None where the item stores nothing, and the client shows its default.
  pub current: fn(&Item) -> Option<SettingValue>,
}

impl std::fmt::Debug for Setting {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(f, "{}", self.name)
  }
}

const PAGE_EMBEDDED_INTERACTIVE_FLAG: i64 = 0x001;
const PAGE_HIDE_EMBEDDED_INTERACTIVE_TITLE_FLAG: i64 = 0x040;
const IMAGE_HIDE_BORDER_FLAG: i64 = 0x001;
pub const ALIGN_FLAGS: [(&str, i64); 4] = [
  ("left", NoteFlags::AlignLeft.bits()),
  ("center", NoteFlags::AlignCenter.bits()),
  ("right", NoteFlags::AlignRight.bits()),
  ("justify", NoteFlags::AlignJustify.bits()),
];

fn flag(item: &Item, bit: i64) -> bool {
  item.flags.unwrap_or(0) & bit != 0
}

fn set_flag(item: &mut Item, bit: i64, on: bool) {
  let flags = item.flags.unwrap_or(0);
  item.flags = Some(if on { flags | bit } else { flags & !bit });
}

fn bool_value(value: &SettingValue) -> bool {
  matches!(value, SettingValue::Bool(true))
}

fn number_value(value: &SettingValue) -> f64 {
  match value {
    SettingValue::Number(number) => *number,
    _ => 0.0,
  }
}

fn blocks_gr(value: &SettingValue) -> i64 {
  (number_value(value) * GRID_SIZE as f64).round() as i64
}

fn gr_blocks(gr: i64) -> SettingValue {
  SettingValue::Number(gr as f64 / GRID_SIZE as f64)
}

macro_rules! flag_setting {
  ($name:expr, $types:expr, $layouts:expr, $bit:expr, $shown_when_set:expr) => {
    Setting {
      name: $name,
      types: $types,
      layouts: $layouts,
      kind: SettingKind::Bool,
      apply: |item, value| set_flag(item, $bit, bool_value(value) == $shown_when_set),
      current: |item| Some(SettingValue::Bool(flag(item, $bit) == $shown_when_set)),
    }
  };
}

macro_rules! number_setting {
  ($name:expr, $types:expr, $layouts:expr, $min:expr, $max:expr, $whole:expr, $field:ident, $to:expr, $from:expr) => {
    Setting {
      name: $name,
      types: $types,
      layouts: $layouts,
      kind: SettingKind::Number { min: $min, max: $max, whole: $whole },
      apply: |item, value| item.$field = Some($to(value)),
      current: |item| item.$field.map($from),
    }
  };
}

const NOTE: &[ItemType] = &[ItemType::Note];
const PAGE: &[ItemType] = &[ItemType::Page];
const TABLE: &[ItemType] = &[ItemType::Table];
const COMPOSITE: &[ItemType] = &[ItemType::Composite];
const IMAGE: &[ItemType] = &[ItemType::Image];
const ANY_LAYOUT: &[ArrangeAlgorithm] = &[];

/// The item toolbars' options, as checked against the client's toolbars and popups. Sizes, positions and pins are not
/// here: they depend on where an item is, so the tools check them with its place. Nor is the "Visible columns" stepper
/// of tables and table pages: it adds columns as well as hiding them, which `columns` does, and a column hidden by it
/// would be one the model can't see.
pub const SETTINGS: &[Setting] = &[
  Setting {
    name: "align",
    types: NOTE,
    layouts: ANY_LAYOUT,
    kind: SettingKind::Choice(&["left", "center", "right", "justify"]),
    // The client stores only an alignment that differs from the inherited one, which is left, or for a note in a
    // table cell, its column's. Left is stored on attachments, which may be cells, so it holds there too; a note in a
    // table column with its own alignment then no longer follows the column, as when the user picks left there.
    apply: |item, value| {
      let mut flags = item.flags.unwrap_or(0);
      for (_, bit) in ALIGN_FLAGS {
        flags &= !bit;
      }
      if let SettingValue::Choice(choice) = value
        && let Some((_, bit)) = ALIGN_FLAGS.iter().find(|(name, _)| name == choice)
        && (*choice != "left" || item.relationship_to_parent == RelationshipToParent::Attachment)
      {
        flags |= bit;
      }
      item.flags = Some(flags);
    },
    current: |item| {
      let stored = ALIGN_FLAGS.iter().find(|(_, bit)| flag(item, *bit)).map(|(name, _)| *name);
      Some(SettingValue::Choice(stored.unwrap_or("left")))
    },
  },
  flag_setting!("border", NOTE, ANY_LAYOUT, NoteFlags::HideBorder.bits(), false),
  flag_setting!("copyButton", NOTE, ANY_LAYOUT, NoteFlags::ShowCopyIcon.bits(), true),
  Setting {
    name: "icon",
    types: &[ItemType::Note, ItemType::File, ItemType::Text],
    layouts: ANY_LAYOUT,
    kind: SettingKind::Icon,
    apply: |item, value| {
      let (emoji, mode) = match value {
        SettingValue::Icon(Icon::Emoji(emoji)) => (Some(emoji.clone()), ItemIconMode::Symbol),
        SettingValue::Icon(Icon::None) => (None, ItemIconMode::None),
        _ => (None, ItemIconMode::Auto),
      };
      item.emoji = emoji;
      item.icon_mode = Some(mode);
    },
    current: |item| {
      let icon = match (item.icon_mode, &item.emoji) {
        (Some(ItemIconMode::Symbol), Some(emoji)) => Icon::Emoji(emoji.clone()),
        (Some(ItemIconMode::None), _) => Icon::None,
        _ => Icon::Auto,
      };
      Some(SettingValue::Icon(icon))
    },
  },
  flag_setting!("border", IMAGE, ANY_LAYOUT, IMAGE_HIDE_BORDER_FLAG, false),
  flag_setting!("crop", IMAGE, ANY_LAYOUT, IMAGE_NO_CROP_FLAG, false),
  number_setting!("color", PAGE, ANY_LAYOUT, 0.0, 7.0, true, background_color_index, |v| number_value(v) as i64, |c| {
    SettingValue::Number(c as f64)
  }),
  number_setting!("aspect", PAGE, ANY_LAYOUT, 0.1, 10.0, false, natural_aspect, number_value, SettingValue::Number),
  number_setting!(
    "canvasWidth",
    PAGE,
    &[ArrangeAlgorithm::SpatialStretch],
    2.0,
    2000.0,
    true,
    inner_spatial_width_gr,
    blocks_gr,
    gr_blocks
  ),
  flag_setting!("embedded", PAGE, ANY_LAYOUT, PAGE_EMBEDDED_INTERACTIVE_FLAG, true),
  flag_setting!("showEmbeddedTitle", PAGE, ANY_LAYOUT, PAGE_HIDE_EMBEDDED_INTERACTIVE_TITLE_FLAG, false),
  flag_setting!("showTitle", PAGE, &[ArrangeAlgorithm::Document], PAGE_HIDE_DOCUMENT_TITLE_FLAG, false),
  number_setting!(
    "docWidth",
    PAGE,
    &[ArrangeAlgorithm::Document],
    10.0,
    200.0,
    true,
    doc_width_bl,
    |v| { number_value(v) as i64 },
    |w| SettingValue::Number(w as f64)
  ),
  number_setting!(
    "gridColumns",
    PAGE,
    &[ArrangeAlgorithm::Grid],
    1.0,
    20.0,
    true,
    grid_number_of_columns,
    |v| { number_value(v) as i64 },
    |c| SettingValue::Number(c as f64)
  ),
  number_setting!(
    "cellAspect",
    PAGE,
    &[ArrangeAlgorithm::Grid, ArrangeAlgorithm::Catalog],
    0.25,
    10.0,
    false,
    grid_cell_aspect,
    number_value,
    SettingValue::Number
  ),
  number_setting!(
    "rowAspect",
    PAGE,
    &[ArrangeAlgorithm::Justified],
    1.5,
    30.0,
    false,
    justified_row_aspect,
    number_value,
    SettingValue::Number
  ),
  flag_setting!("showHeader", PAGE, &[ArrangeAlgorithm::Table], PAGE_SHOW_TABLE_COL_HEADER_FLAG, true),
  flag_setting!("wrapRows", PAGE, &[ArrangeAlgorithm::Table], PAGE_TABLE_WRAP_ROWS_FLAG, true),
  number_setting!("listWidth", PAGE, &[ArrangeAlgorithm::List], 1.0, 200.0, true, list_width_gr, blocks_gr, gr_blocks),
  flag_setting!("showHeader", TABLE, ANY_LAYOUT, TableFlags::ShowColHeader.bits(), true),
  flag_setting!("showTitle", TABLE, ANY_LAYOUT, TableFlags::HideTitle.bits(), false),
  flag_setting!("wrapRows", TABLE, ANY_LAYOUT, TableFlags::WrapRows.bits(), true),
  flag_setting!("border", COMPOSITE, ANY_LAYOUT, CompositeFlags::HideBorder.bits(), false),
  flag_setting!("showTitle", COMPOSITE, ANY_LAYOUT, CompositeFlags::ShowTitle.bits(), true),
  Setting {
    name: "direction",
    types: &[ItemType::Divider],
    layouts: ANY_LAYOUT,
    kind: SettingKind::Choice(&["horizontal", "vertical"]),
    // A divider's width is its length when horizontal and its height when vertical, so turning it swaps the two, as
    // its toolbar does.
    apply: |item, value| {
      let direction = if *value == SettingValue::Choice("vertical") {
        DividerDirection::Vertical
      } else {
        DividerDirection::Horizontal
      };
      if item.divider_direction.unwrap_or(DividerDirection::Horizontal) != direction {
        std::mem::swap(&mut item.spatial_width_gr, &mut item.spatial_height_gr);
      }
      item.divider_direction = Some(direction);
    },
    current: |item| Some(SettingValue::Choice(item.divider_direction.unwrap_or(DividerDirection::Horizontal).as_str())),
  },
];

/// Calendar dates are stored at midday UTC. The read tools format dates in UTC and the client in local time, and
/// midday falls on the same date in both for every offset from UTC−11 to UTC+11.
const CALENDAR_SECONDS_INTO_DAY: i64 = 12 * 60 * 60;

/// A date as an item on a calendar page stores it.
pub fn midday(date: Date) -> i64 {
  date.midnight().assume_utc().unix_timestamp() + CALENDAR_SECONDS_INTO_DAY
}

/// A list page keeps pinned bands at its top and bottom; the dock, a list page too, doesn't.
pub fn has_pinned_bands(container: &Item, dock_page_id: &Uid) -> bool {
  container.item_type == ItemType::Page
    && container.arrange_algorithm == Some(ArrangeAlgorithm::List)
    && container.id != *dock_page_id
}

/// What an item type is called in a setting's message: "notes, files and text items".
fn type_names(types: &[ItemType]) -> String {
  let names = types
    .iter()
    .map(|item_type| match item_type {
      ItemType::Text => "text items".to_owned(),
      other => format!("{}s", other.as_str()),
    })
    .collect::<Vec<_>>();
  match names.split_last() {
    Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
    _ => names.join(""),
  }
}

fn layout_names(layouts: &[ArrangeAlgorithm]) -> String {
  layouts
    .iter()
    .filter_map(|layout| LAYOUTS.iter().find(|(_, known)| known == layout).map(|(name, _)| format!("the {name}")))
    .collect::<Vec<_>>()
    .join(" or ")
}

/// Reads the settings `fields` holds for an item of `item_type`, and for a page, of `layout` when it is known. A setting
/// another type has, or that this page's layout doesn't show, is a problem saying where it belongs.
pub fn settings(
  fields: &mut Fields,
  item_type: ItemType,
  layout: Option<ArrangeAlgorithm>,
  reader: &mut dyn Report,
) -> Vec<(&'static Setting, SettingValue)> {
  let mut read = Vec::new();
  let mut names = Vec::new();
  for setting in SETTINGS {
    if !names.contains(&setting.name) {
      names.push(setting.name);
    }
  }
  for name in names {
    match SETTINGS.iter().find(|setting| setting.name == name && setting.types.contains(&item_type)) {
      Some(setting) => {
        let Some(value) = setting_value(fields, setting, reader) else { continue };
        if let Some(layout) = layout.filter(|layout| !setting.layouts.is_empty() && !setting.layouts.contains(layout)) {
          let shown_on = layout_names(setting.layouts);
          let this = LAYOUTS.iter().find(|(_, known)| *known == layout).map_or("", |(name, _)| *name);
          reader.problem(
            &fields.path(name),
            format!("\"{name}\" is for a page with {shown_on} layout; this page has the {this} layout."),
          );
          continue;
        }
        read.push((setting, value));
      }
      None if fields.has(name) => {
        fields.value(name);
        let owners = SETTINGS.iter().filter(|setting| setting.name == name).flat_map(|setting| setting.types.iter());
        let mut types = Vec::new();
        for owner in owners {
          if !types.contains(owner) {
            types.push(*owner);
          }
        }
        reader.problem(&fields.path(name), format!("\"{name}\" is for {}, not {}.", type_names(&types), fields.kind));
      }
      None => {}
    }
  }
  read
}

fn setting_value(fields: &mut Fields, setting: &'static Setting, reader: &mut dyn Report) -> Option<SettingValue> {
  let name = setting.name;
  match &setting.kind {
    SettingKind::Bool => fields.boolean(name, reader).map(SettingValue::Bool),
    SettingKind::Choice(choices) => {
      let choices = choices.iter().map(|choice| (*choice, *choice)).collect::<Vec<_>>();
      fields.choice(name, &choices, false, reader).map(SettingValue::Choice)
    }
    SettingKind::Number { min, max, whole } => {
      let number = if *whole {
        fields.integer(name, false, reader).map(|number| number as f64)
      } else {
        fields.number(name, reader)
      }?;
      if !(*min..=*max).contains(&number) {
        reader.problem(&fields.path(name), format!("\"{name}\" is from {min} to {max}."));
        return None;
      }
      Some(SettingValue::Number(number))
    }
    SettingKind::Icon => {
      let text = fields.string(name, false, reader)?;
      let text = text.trim();
      match text {
        "auto" => Some(SettingValue::Icon(Icon::Auto)),
        "none" => Some(SettingValue::Icon(Icon::None)),
        // One emoji, which can be several characters joined: a flag, a skin tone, a family.
        _ if !text.is_empty()
          && text.chars().count() <= 10
          && !text.chars().any(|ch| ch.is_ascii() || ch.is_whitespace()) =>
        {
          Some(SettingValue::Icon(Icon::Emoji(text.to_owned())))
        }
        _ => {
          reader.problem(&fields.path(name), format!("\"{name}\" is \"auto\", \"none\" or one emoji."));
          None
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use infusdk::util::geometry::Vector;
  use serde_json::json;

  #[derive(Default)]
  struct Found(Vec<Problem>);

  impl Report for Found {
    fn report(&mut self, problem: Problem) {
      self.0.push(problem);
    }
  }

  fn item(item_type: ItemType, relationship: RelationshipToParent) -> Item {
    let parent = "0123456789abcdef0123456789abcdef".to_owned();
    let mut item =
      Item::new_note(&parent, vec![128], Vector { x: 0, y: 0 }, GRID_SIZE, relationship, "", NoteFlags::None, None);
    item.item_type = item_type;
    item.spatial_height_gr = Some(GRID_SIZE);
    item
  }

  fn samples(kind: &SettingKind) -> Vec<SettingValue> {
    match kind {
      SettingKind::Bool => vec![SettingValue::Bool(false), SettingValue::Bool(true)],
      SettingKind::Choice(choices) => choices.iter().map(|choice| SettingValue::Choice(choice)).collect(),
      SettingKind::Number { min, max, .. } => vec![SettingValue::Number(*min), SettingValue::Number(*max)],
      SettingKind::Icon => vec![
        SettingValue::Icon(Icon::Emoji("🍊".to_owned())),
        SettingValue::Icon(Icon::None),
        SettingValue::Icon(Icon::Auto),
      ],
    }
  }

  #[test]
  fn every_setting_reads_back_what_it_stores() {
    for setting in SETTINGS {
      for item_type in setting.types {
        for relationship in [RelationshipToParent::Child, RelationshipToParent::Attachment] {
          let mut item = item(*item_type, relationship);
          for value in samples(&setting.kind) {
            (setting.apply)(&mut item, &value);
            assert_eq!((setting.current)(&item), Some(value.clone()), "{} on a {}", setting.name, item_type.as_str());
          }
        }
      }
    }
  }

  #[test]
  fn settings_store_what_the_toolbars_store() {
    let apply = |item: &mut Item, item_type: ItemType, name: &str, value: SettingValue| {
      let setting = SETTINGS.iter().find(|setting| setting.name == name && setting.types.contains(&item_type)).unwrap();
      (setting.apply)(item, &value);
    };
    let mut note = item(ItemType::Note, RelationshipToParent::Child);
    apply(&mut note, ItemType::Note, "align", SettingValue::Choice("center"));
    apply(&mut note, ItemType::Note, "border", SettingValue::Bool(false));
    assert_eq!(note.flags, Some((NoteFlags::AlignCenter | NoteFlags::HideBorder).bits()));
    // Left is the inherited alignment of a note that isn't in a table cell, so nothing is stored.
    apply(&mut note, ItemType::Note, "align", SettingValue::Choice("left"));
    assert_eq!(note.flags, Some(NoteFlags::HideBorder.bits()));
    let mut cell = item(ItemType::Note, RelationshipToParent::Attachment);
    apply(&mut cell, ItemType::Note, "align", SettingValue::Choice("left"));
    assert_eq!(cell.flags, Some(NoteFlags::AlignLeft.bits()));
    apply(&mut note, ItemType::Note, "icon", SettingValue::Icon(Icon::Emoji("🍊".to_owned())));
    assert_eq!((note.emoji.as_deref(), note.icon_mode), (Some("🍊"), Some(ItemIconMode::Symbol)));

    let mut page = item(ItemType::Page, RelationshipToParent::Child);
    apply(&mut page, ItemType::Page, "canvasWidth", SettingValue::Number(80.0));
    apply(&mut page, ItemType::Page, "listWidth", SettingValue::Number(12.0));
    assert_eq!((page.inner_spatial_width_gr, page.list_width_gr), (Some(80 * GRID_SIZE), Some(12 * GRID_SIZE)));

    let mut divider = item(ItemType::Divider, RelationshipToParent::Child);
    divider.spatial_width_gr = Some(6 * GRID_SIZE);
    apply(&mut divider, ItemType::Divider, "direction", SettingValue::Choice("vertical"));
    assert_eq!((divider.spatial_width_gr, divider.spatial_height_gr), (Some(GRID_SIZE), Some(6 * GRID_SIZE)));
    apply(&mut divider, ItemType::Divider, "direction", SettingValue::Choice("vertical"));
    assert_eq!(divider.spatial_height_gr, Some(6 * GRID_SIZE), "already vertical, so not swapped back");
  }

  #[test]
  fn settings_say_where_they_belong() {
    let parse = |value: serde_json::Value, item_type: ItemType, layout: Option<ArrangeAlgorithm>| {
      let mut found = Found::default();
      let mut fields = Fields::of(&value, "items[0]", "a note", &mut found).unwrap();
      fields.kind = match item_type {
        ItemType::Note => "a note",
        _ => "a page",
      };
      let read = settings(&mut fields, item_type, layout, &mut found);
      fields.finish(&mut found);
      (read.into_iter().map(|(setting, value)| (setting.name, value)).collect::<Vec<_>>(), found.0)
    };
    let (read, found) = parse(json!({"align": "justify", "icon": "none", "copyButton": "true"}), ItemType::Note, None);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(
      read,
      [
        ("align", SettingValue::Choice("justify")),
        ("copyButton", SettingValue::Bool(true)),
        ("icon", SettingValue::Icon(Icon::None))
      ]
    );

    let message = |value, item_type, layout| {
      let (_, found) = parse(value, item_type, layout);
      assert_eq!(found.len(), 1, "{found:?}");
      (found[0].path.clone(), found[0].message.clone())
    };
    assert_eq!(
      message(json!({"gridColumns": 3}), ItemType::Note, None),
      ("items[0].gridColumns".to_owned(), "\"gridColumns\" is for pages, not a note.".to_owned())
    );
    assert_eq!(
      message(json!({"border": true}), ItemType::Page, None).1,
      "\"border\" is for notes, images and composites, not a page."
    );
    assert_eq!(
      message(json!({"gridColumns": 3}), ItemType::Page, Some(ArrangeAlgorithm::List)).1,
      "\"gridColumns\" is for a page with the grid layout; this page has the list layout."
    );
    assert_eq!(
      message(json!({"cellAspect": 2}), ItemType::Page, Some(ArrangeAlgorithm::Document)).1,
      "\"cellAspect\" is for a page with the grid or the catalog layout; this page has the document layout."
    );
    assert_eq!(message(json!({"color": 8}), ItemType::Page, None).1, "\"color\" is from 0 to 7.");
    assert_eq!(message(json!({"gridColumns": 2.5}), ItemType::Page, None).1, "\"gridColumns\" is a whole number.");
    assert_eq!(
      message(json!({"icon": "star"}), ItemType::Note, None).1,
      "\"icon\" is \"auto\", \"none\" or one emoji."
    );
    // A layout not yet known, as for a page whose layout is wrong, leaves the layout unchecked.
    assert!(parse(json!({"gridColumns": 3}), ItemType::Page, None).1.is_empty());
  }
}

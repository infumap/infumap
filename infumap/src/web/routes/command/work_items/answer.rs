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

//! A work item's answer: the `answer` tool a run offers the model, made for the answer's item type, and the model's
//! call read into the item it describes.
//!
//! The model sees a schema made for the type, not the chat add spec: the schema is all a work model is told about the
//! answer, and a small model gets less wrong when less is left open. What the call holds is checked with the add
//! spec's rules (`note_spec`, `block_markdown`) and built by the add code (`Build`), so an answer is the same item a
//! chat would make. Not every provider holds a model to the schema, and some ignore keywords they don't know, so the
//! check here is the only guarantee: the schema only says what is wanted, in a subset of JSON Schema meant to be
//! accepted everywhere (type, properties, required, items, enum, minimum, maximum, description).

use infusdk::item::work::{WorkAnswer, WorkAnswerType};
use infusdk::item::{Item, RatingType, RelationshipToParent};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::uid::{Uid, new_uid};
use serde_json::{Map, Value, json};

use super::super::workspace_tools::{
  Build, BuildAt, ColumnSpec, Fields, Holder, MAX_SIZE_BL, MAX_TEXT_BYTES, NoteSpec, NoteStyle, Problem, ProblemCode,
  Report, STYLES, Sort, Spec, SpecKind, TableSpec, TextSpec, block_markdown, note_spec,
};
use crate::util::ordering::new_ordering;

pub const ANSWER_TOOL: &str = "answer";

/// Bound the number of stored items, counting populated cells and their rows.
pub const MAX_ANSWER_ITEMS: usize = 1000;
/// How deeply an answer may nest: a table, its rows, their cells. Page answers will need it raised.
pub const MAX_ANSWER_DEPTH: usize = 3;

/// One answer type: what the model is told, the schema of the fields it gives, and how they are read into a spec.
/// Each type's fields are named for what they hold ("text", "notes", "rows", "rating") rather than all "answer". The
/// request's JSON is serialized with sorted keys, and providers that hold a model to the schema generate fields in that
/// order, so these names put "irrelevant" before the answer, and a table's "columns" before its "rows".
struct AnswerTypeDef {
  answer_type: WorkAnswerType,
  /// The answer's fields and their schemas, all required.
  fields: fn(&WorkAnswer) -> Vec<(&'static str, Value)>,
  /// What the system message says about giving the answer.
  form: fn(&WorkAnswer) -> String,
  /// What to give in each field when the answer is "not relevant", which a schema-bound model must still fill in.
  empty: fn(&WorkAnswer) -> String,
  /// Reads the call's answer fields into a spec. Problems are reported, each at its path.
  read: fn(&WorkAnswer, &mut Fields, &mut AnswerReader) -> Option<Spec>,
}

const ANSWER_TYPES: &[AnswerTypeDef] = &[
  AnswerTypeDef {
    answer_type: WorkAnswerType::Note,
    fields: note_fields,
    form: note_form,
    empty: |_| "\"text\": \"\"".to_owned(),
    read: read_note,
  },
  AnswerTypeDef {
    answer_type: WorkAnswerType::Markdown,
    fields: |_| vec![("text", json!({ "type": "string", "description": "The complete Markdown document." }))],
    form: |_| "Write Markdown in `text`. Start with a descriptive # heading. Omit any outer code fence.".to_owned(),
    empty: |_| "\"text\": \"\"".to_owned(),
    read: read_markdown,
  },
  AnswerTypeDef {
    answer_type: WorkAnswerType::Composite,
    fields: composite_fields,
    form: composite_form,
    empty: |_| "\"notes\": []".to_owned(),
    read: read_composite,
  },
  AnswerTypeDef {
    answer_type: WorkAnswerType::Table,
    fields: table_fields,
    form: table_form,
    empty: |answer| match answer.columns {
      Some(_) => "\"rows\": []".to_owned(),
      None => "\"columns\": [], \"rows\": []".to_owned(),
    },
    read: read_table,
  },
  AnswerTypeDef {
    answer_type: WorkAnswerType::Rating,
    fields: rating_fields,
    form: rating_form,
    empty: |_| "\"rating\": 0".to_owned(),
    read: read_rating,
  },
];

fn def(answer_type: WorkAnswerType) -> &'static AnswerTypeDef {
  ANSWER_TYPES.iter().find(|def| def.answer_type == answer_type).expect("every answer type has an entry")
}

const INLINE: &str = "**bold**, *italic* and [links](https://…) are kept as formatting";

const ONE_PARAGRAPH: &str = "one paragraph of plain text with no line breaks";

const NOTE_ANSWER_PROBLEM: &str = "The answer is one paragraph of plain text: no line breaks, headings, lists, tables or \
  code. Only **bold**, *italic* and [links](https://…) are kept as formatting.";

const CELL_PROBLEM: &str = "A cell is one paragraph of plain text: no line breaks, headings, lists, tables or code. \
  Only **bold**, *italic* and [links](https://…) are kept as formatting.";

fn note_fields(_: &WorkAnswer) -> Vec<(&'static str, Value)> {
  vec![("text", json!({ "type": "string", "description": format!("The answer: {ONE_PARAGRAPH}. {INLINE}.") }))]
}

fn note_form(_: &WorkAnswer) -> String {
  format!("The answer is a single note: put it in `text`, as {ONE_PARAGRAPH}. {INLINE}.")
}

fn composite_fields(_: &WorkAnswer) -> Vec<(&'static str, Value)> {
  let styles = STYLES.iter().map(|(name, _)| *name).collect::<Vec<_>>();
  vec![(
    "notes",
    json!({
      "type": "array",
      "description": "The answer as notes, in order: each one paragraph, heading, list item or block of code.",
      "items": {
        "type": "object",
        "properties": {
          "text": {
            "type": "string",
            "description": format!(
              "The note's text: {ONE_PARAGRAPH} (code may have them), and no Markdown heading or list markers: \
               \"style\" says what it is. {INLINE}."
            ),
          },
          "style": {
            "type": "string",
            "enum": styles,
            "description": "paragraph (the default); heading1 to heading4; bullet or numbered for a list item; code.",
          },
          "indent": {
            "type": "integer",
            "minimum": 0,
            "maximum": 3,
            "description": "Nests a bullet or numbered item under the one before: 0 (the default) to 3.",
          },
        },
        "required": ["text"],
      },
    }),
  )]
}

fn composite_form(_: &WorkAnswer) -> String {
  "The answer is a sequence of notes: put them in `notes`, in order. Each note is one paragraph, heading, list item \
   or block of code, and its \"style\" says which. A list of things is bullet or numbered notes, one per thing."
    .to_owned()
}

fn table_fields(answer: &WorkAnswer) -> Vec<(&'static str, Value)> {
  let cell = format!("{ONE_PARAGRAPH}, or \"\" when there is nothing for it. {INLINE}");
  match &answer.columns {
    Some(columns) => {
      let properties =
        columns.iter().map(|name| (name.clone(), json!({ "type": "string" }))).collect::<Map<String, Value>>();
      vec![(
        "rows",
        json!({
          "type": "array",
          "description": format!("The table's rows, in order. Each row has a cell for every column: {cell}."),
          "items": { "type": "object", "properties": properties, "required": columns },
        }),
      )]
    }
    None => vec![
      (
        "columns",
        json!({
          "type": "array",
          "description": "The first heading names the row. Give each later field a unique, nonempty name. Example headings are Company, Country, Summary and Rating.",
          "items": { "type": "string" },
        }),
      ),
      (
        "rows",
        json!({
          "type": "array",
          "description": format!(
            "The table's rows, in order. Each row is a list of cells, one per column in the order of \"columns\": \
             {cell}."
          ),
          "items": { "type": "array", "items": { "type": "string" } },
        }),
      ),
    ],
  }
}

fn table_form(answer: &WorkAnswer) -> String {
  match &answer.columns {
    Some(columns) => format!(
      "The answer is a table with the columns {}: put its rows in `rows`, in order, each with a cell for every \
       column. A cell is one paragraph; give \"\" for a cell with nothing in it.",
      quoted_list(columns)
    ),
    None => "The answer is a table: name its columns in `columns`, first column first, and put its rows in `rows`, \
             in order, each a list with a cell per column. The first column names what each row is. A cell is one \
             paragraph; give \"\" for a cell with nothing in it."
      .to_owned(),
  }
}

fn rating_fields(_: &WorkAnswer) -> Vec<(&'static str, Value)> {
  vec![(
    "rating",
    json!({ "type": "integer", "minimum": 0, "maximum": 5, "description": "The rating: a whole number from 0 to 5." }),
  )]
}

fn rating_form(_: &WorkAnswer) -> String {
  "The answer is a rating: put it in `rating`, as a whole number from 0 to 5.".to_owned()
}

fn quoted_list(names: &[String]) -> String {
  names.iter().map(|name| Value::String(name.clone()).to_string()).collect::<Vec<_>>().join(", ")
}

/// The `answer` tool for an answer type: what the system message says about it, and the tool's parameters.
pub struct AnswerTool {
  pub instructions: String,
  pub parameters: Value,
}

pub fn answer_tool(answer: &WorkAnswer) -> AnswerTool {
  let def = def(answer.answer_type);
  let mut properties = Map::new();
  let mut required = Vec::new();
  let mut instructions = format!("Give your answer by calling the `{ANSWER_TOOL}` tool once. {}", (def.form)(answer));
  if answer.allow_irrelevant {
    properties.insert(
      "irrelevant".to_owned(),
      json!({
        "type": "boolean",
        "description": format!(
          "True if the inputs have nothing the instruction asks for. Then give an empty answer: {}.",
          (def.empty)(answer)
        ),
      }),
    );
    required.push("irrelevant".to_owned());
    instructions.push_str(&format!(
      " If the inputs have nothing the instruction asks for, set `irrelevant` to true and give an empty answer \
       ({}). Otherwise set `irrelevant` to false.",
      (def.empty)(answer)
    ));
  }
  // Every field is required, even when "irrelevant" makes the answer moot: providers that hold a model to the
  // schema then always get a complete call, and an empty answer costs nothing.
  for (name, schema) in (def.fields)(answer) {
    properties.insert(name.to_owned(), schema);
    required.push(name.to_owned());
  }
  AnswerTool { instructions, parameters: json!({ "type": "object", "properties": properties, "required": required }) }
}

/// What a call to the `answer` tool says.
#[derive(Debug)]
pub enum ReadAnswer {
  Irrelevant,
  Answer(Spec),
}

/// Reads a call to the `answer` tool. Every problem is reported, each at its path, in the add spec's wording.
pub fn read_answer(answer: &WorkAnswer, arguments: &Value) -> Result<ReadAnswer, Vec<Problem>> {
  let mut reader = AnswerReader::default();
  let read = reader.call(answer, arguments);
  match read {
    Some(read) if reader.problems.is_empty() => Ok(read),
    _ => Err(reader.problems),
  }
}

/// Problems as lines for the model, or for a run's error: "- path: message".
pub fn problems_text(problems: &[Problem]) -> String {
  problems
    .iter()
    .map(|problem| match problem.path.is_empty() {
      true => format!("- {}", problem.message),
      false => format!("- {}: {}", problem.path, problem.message),
    })
    .collect::<Vec<_>>()
    .join("\n")
}

#[derive(Default)]
struct AnswerReader {
  problems: Vec<Problem>,
}

impl Report for AnswerReader {
  fn report(&mut self, problem: Problem) {
    self.problems.push(problem);
  }
}

impl AnswerReader {
  fn problem(&mut self, path: &str, message: impl Into<String>) {
    self.problems.push(Problem { code: ProblemCode::InvalidInput, path: path.to_owned(), message: message.into() });
  }

  fn call(&mut self, answer: &WorkAnswer, arguments: &Value) -> Option<ReadAnswer> {
    let def = def(answer.answer_type);
    let names = (def.fields)(answer).into_iter().map(|(name, _)| format!("\"{name}\"")).collect::<Vec<_>>();
    let mut fields = Fields::arguments(arguments, &format!("{{{}: …}}", names.join(": …, ")), self)?;
    match fields.boolean("irrelevant", self) {
      Some(true) if answer.allow_irrelevant => return Some(ReadAnswer::Irrelevant),
      Some(true) => {
        self.problem("irrelevant", "This work item can't answer \"not relevant\": give an answer.");
        return None;
      }
      _ => {}
    }
    let spec = (def.read)(answer, &mut fields, self);
    fields.finish(self);
    let spec = spec?;
    let (count, depth) = size(&spec);
    if count > MAX_ANSWER_ITEMS {
      self.problems.push(Problem {
        code: ProblemCode::Limit,
        path: String::new(),
        message: format!("An answer can be at most {MAX_ANSWER_ITEMS} items, cells included; this one is {count}."),
      });
    }
    if depth > MAX_ANSWER_DEPTH {
      self.problems.push(Problem {
        code: ProblemCode::Limit,
        path: String::new(),
        message: format!("An answer can nest at most {MAX_ANSWER_DEPTH} deep."),
      });
    }
    Some(ReadAnswer::Answer(spec))
  }

  /// A cell's or a note answer's text: one paragraph, with only inline formatting. Numbers and true/false are taken
  /// as their text, as models often give them for a numeric column; null is an empty cell.
  fn paragraph(&mut self, value: &Value, path: &str, problem: &str) -> Option<String> {
    let text = match value {
      Value::String(text) => text.trim().to_owned(),
      Value::Number(number) => number.to_string(),
      Value::Bool(value) => value.to_string(),
      Value::Null => String::new(),
      other => {
        self.problem(path, format!("This is text, not {}.", describe(other)));
        return None;
      }
    };
    if text.contains(['\n', '\r']) || block_markdown(&text, NoteStyle::Paragraph).is_some() {
      self.problem(path, problem);
      return None;
    }
    Some(text)
  }
}

fn describe(value: &Value) -> &'static str {
  super::super::workspace_tools::describe(value)
}

fn spec(path: String, kind: SpecKind) -> Spec {
  Spec {
    path,
    field: None,
    kind,
    x: None,
    y: None,
    w: None,
    h: None,
    date: None,
    end_date: None,
    attachments: Vec::new(),
    settings: Vec::new(),
    pinned: None,
  }
}

fn paragraph_note(path: String, text: String) -> Spec {
  spec(path, SpecKind::Note(NoteSpec { text, style: NoteStyle::Paragraph, indent: 0, url: None }))
}

/// Count only the items that will be created and measure their nesting depth.
fn size(spec: &Spec) -> (usize, usize) {
  let children = match &spec.kind {
    SpecKind::Composite { items, .. } => items.iter().collect::<Vec<_>>(),
    SpecKind::Table(table) => table.items.iter().collect(),
    SpecKind::Page(page) => page.items.iter().collect(),
    _ => Vec::new(),
  };
  let mut count = 1;
  let mut depth = 0;
  for child in children.into_iter().chain(&spec.attachments) {
    let (child_count, child_depth) = size(child);
    count += child_count;
    depth = depth.max(child_depth);
  }
  (count, depth + 1)
}

fn read_markdown(_: &WorkAnswer, fields: &mut Fields, reader: &mut AnswerReader) -> Option<Spec> {
  let path = fields.path("text");
  let text = fields.string("text", true, reader)?;
  if text.trim().is_empty() {
    reader.problem(&path, "Give a nonempty Markdown document.");
    return None;
  }
  if text.len() > MAX_TEXT_BYTES {
    reader.problem(&path, format!("A Markdown document can be at most {} KiB.", MAX_TEXT_BYTES / 1024));
    return None;
  }
  // Only derive the filename. Preserve indentation, trailing spaces and newlines in the document itself.
  let heading = text.trim_start().lines().next()?.strip_prefix("# ").unwrap_or("").trim();
  let title = super::super::item_markdown::markdown_file_name(heading, "Answer");
  Some(spec(
    path,
    SpecKind::Text(TextSpec {
      id: new_uid(),
      title,
      text,
      mime_type: "text/markdown",
      from_url: None,
      final_url: None,
      failed: None,
    }),
  ))
}

fn read_note(_: &WorkAnswer, fields: &mut Fields, reader: &mut AnswerReader) -> Option<Spec> {
  let path = fields.path("text");
  let value = fields.value("text");
  let Some(value) = value else {
    reader.problem(&path, "The call needs \"text\", the answer.");
    return None;
  };
  if !value.is_string() {
    reader.problem(&path, format!("\"text\" is a string, not {}.", describe(value)));
    return None;
  }
  let text = reader.paragraph(value, &path, NOTE_ANSWER_PROBLEM)?;
  if text.is_empty() {
    reader.problem(&path, "The answer is empty.");
    return None;
  }
  Some(paragraph_note(path, text))
}

fn read_composite(_: &WorkAnswer, fields: &mut Fields, reader: &mut AnswerReader) -> Option<Spec> {
  let path = fields.path("notes");
  let values = fields.array("notes", true, reader)?;
  if values.is_empty() {
    reader.problem(&path, "The answer needs at least one note.");
    return None;
  }
  let mut notes = Vec::new();
  let mut complete = true;
  for (index, value) in values.iter().enumerate() {
    let note_path = format!("{path}[{index}]");
    let Some(mut note_fields) = Fields::of(value, &note_path, "A note", reader) else {
      complete = false;
      continue;
    };
    let before = reader.problems.len();
    let note = note_spec(&mut note_fields, false, reader);
    note_fields.finish(reader);
    let Some(mut note) = note else {
      complete = false;
      continue;
    };
    // The add spec allows a line break inside a paragraph; an answer doesn't, as a line break in a note is almost
    // always a list or paragraphs that should be notes of their own. Code keeps its lines.
    if note.style != NoteStyle::Code {
      note.text = note.text.trim().to_owned();
      if reader.problems.len() == before && note.text.contains(['\n', '\r']) {
        reader.problem(
          &note_fields.path("text"),
          "A note is one paragraph with no line breaks: make each line a note of its own.",
        );
      }
    }
    if note.text.trim().is_empty() {
      reader.problem(&note_fields.path("text"), "A note's \"text\" is empty.");
    }
    if reader.problems.len() != before {
      complete = false;
    }
    notes.push(spec(note_path, SpecKind::Note(note)));
  }
  complete.then(|| spec(String::new(), SpecKind::Composite { items: notes, title: None }))
}

fn read_table(answer: &WorkAnswer, fields: &mut Fields, reader: &mut AnswerReader) -> Option<Spec> {
  let columns = match &answer.columns {
    Some(columns) => Some(columns.clone()),
    None => read_columns(fields, reader),
  };
  let path = fields.path("rows");
  let rows = fields.array("rows", true, reader);
  let (columns, rows) = (columns?, rows?);
  if let Err(error) = infusdk::item::table_row::validate_column_names(columns.iter().map(String::as_str)) {
    reader.problem(&fields.path("columns"), error.to_string());
    return None;
  }
  let mut row_specs = Vec::new();
  let mut complete = true;
  for (index, row) in rows.iter().enumerate() {
    let row_path = format!("{path}[{index}]");
    let cells = match answer.columns {
      Some(_) => row_cells_by_name(row, &row_path, &columns, reader),
      None => row_cells_in_order(row, &row_path, columns.len(), reader),
    };
    let Some(cells) = cells else {
      complete = false;
      continue;
    };
    let mut cells = cells.into_iter();
    let Some((first_path, first)) = cells.next() else {
      continue;
    };
    let mut row_spec = paragraph_note(first_path, first);
    for ((cell_path, text), name) in cells.zip(columns.iter().skip(1)) {
      if !text.is_empty() {
        let mut cell = paragraph_note(cell_path, text);
        cell.field = Some(name.clone());
        row_spec.attachments.push(cell);
      }
    }
    row_specs.push(row_spec);
  }
  let columns = columns.into_iter().map(|name| ColumnSpec { name, align: None, w: None }).collect();
  complete.then(|| {
    // The answer tool asks for rows in presentation order, which may convey a ranking.
    let table = TableSpec { title: String::new(), columns, items: row_specs, sort: Some(Sort::Manual) };
    spec(String::new(), SpecKind::Table(table))
  })
}

/// The column names an answer gives, when the work item doesn't fix them.
fn read_columns(fields: &mut Fields, reader: &mut AnswerReader) -> Option<Vec<String>> {
  let path = fields.path("columns");
  let values = fields.array("columns", true, reader)?;
  if values.is_empty() {
    reader.problem(&path, "\"columns\" needs at least one column.");
    return None;
  }
  let mut names = Vec::new();
  let mut complete = true;
  for (index, value) in values.iter().enumerate() {
    let name_path = format!("{path}[{index}]");
    match value {
      Value::String(name) if name.contains(['\n', '\r']) => {
        reader.problem(&name_path, "A column's name is one line.");
        complete = false;
      }
      Value::String(name) => names.push(name.trim().to_owned()),
      other => {
        reader.problem(&name_path, format!("A column's name is a string, not {}.", describe(other)));
        complete = false;
      }
    }
  }
  complete.then(|| infusdk::item::table_row::generated_column_names(names))
}

/// A row as an object with a field per column, as the work item names them, read into its cells in column order.
fn row_cells_by_name(
  row: &Value,
  path: &str,
  columns: &[String],
  reader: &mut AnswerReader,
) -> Option<Vec<(String, String)>> {
  let Value::Object(map) = row else {
    reader.problem(path, format!("A row is an object with a field per column, not {}.", describe(row)));
    return None;
  };
  let mut cells = Vec::new();
  let mut complete = true;
  for name in columns {
    let cell_path = format!("{path}.{name}");
    match map.get(name) {
      None => {
        reader.problem(
          &cell_path,
          format!("A row needs {}; give \"\" when there is nothing for it.", Value::String(name.clone())),
        );
        complete = false;
      }
      Some(value) => match reader.paragraph(value, &cell_path, CELL_PROBLEM) {
        Some(text) => cells.push((cell_path, text)),
        None => complete = false,
      },
    }
  }
  for name in map.keys().filter(|name| !columns.contains(name)) {
    reader.problem(
      &format!("{path}.{name}"),
      format!(
        "A row has no field {}. Its fields are the columns: {}.",
        Value::String(name.clone()),
        quoted_list(columns)
      ),
    );
    complete = false;
  }
  complete.then_some(cells)
}

/// A row as a list of cells, one per column.
fn row_cells_in_order(
  row: &Value,
  path: &str,
  columns: usize,
  reader: &mut AnswerReader,
) -> Option<Vec<(String, String)>> {
  let Value::Array(values) = row else {
    reader.problem(path, format!("A row is a list of cells, one per column, not {}.", describe(row)));
    return None;
  };
  if values.len() != columns {
    reader.problem(
      path,
      format!(
        "A row has a cell per column, so {columns}, not {}. Give \"\" for a cell with nothing in it.",
        values.len()
      ),
    );
    return None;
  }
  let mut cells = Vec::new();
  let mut complete = true;
  for (index, value) in values.iter().enumerate() {
    let cell_path = format!("{path}[{index}]");
    match reader.paragraph(value, &cell_path, CELL_PROBLEM) {
      Some(text) => cells.push((cell_path, text)),
      None => complete = false,
    }
  }
  complete.then_some(cells)
}

fn read_rating(_: &WorkAnswer, fields: &mut Fields, reader: &mut AnswerReader) -> Option<Spec> {
  let path = fields.path("rating");
  let value = fields.integer("rating", true, reader)?;
  if !(0..=5).contains(&value) {
    reader.problem(&path, "\"rating\" is a whole number from 0 to 5.");
    return None;
  }
  Some(spec(path, SpecKind::Rating { value, display: RatingType::Star }))
}

/// The items of an answer, its own item first, built for `work_item` to hold.
///
/// A rerun keeps the root ID of a mutable answer of the same type so links and selections survive.
/// The caller replaces its children. Markdown answers and answers of a different type get a new root.
pub fn build_answer(
  mut spec: Spec,
  owner_id: &Uid,
  work_item: &Item,
  existing: Option<&Item>,
) -> Result<Vec<Item>, Vec<Problem>> {
  // The answer takes the work item's width, so it shows at the size the work item had, and keeps it once detached.
  spec.w = work_item.spatial_width_gr.map(|width| (width as f64 / GRID_SIZE as f64).clamp(1.0, MAX_SIZE_BL));
  if let SpecKind::Table(table) = &spec.kind {
    // A row, the header and the title line a block each: rows that wrap are taller, but this is where the table
    // starts. A table's height includes its title line even when the title is empty, as an answer's is.
    spec.h = Some(((table.items.len() + 2) as f64).clamp(2.0, MAX_SIZE_BL));
  }
  let mut builder = AnswerBuilder { owner_id: owner_id.clone(), items: Vec::new(), problems: Vec::new() };
  builder.build(
    &spec,
    BuildAt {
      parent_id: work_item.id.clone(),
      relationship: RelationshipToParent::Child,
      ordering: new_ordering(),
      holder: Holder::Ordered,
      composite_width_gr: None,
      pinned_to: None,
      pins: false,
    },
  );
  if !builder.problems.is_empty() {
    return Err(builder.problems);
  }
  let mut items = builder.items;
  // Text originals are immutable and keyed by item ID. A rerun publishes the newly stored object.
  if !matches!(spec.kind, SpecKind::Text(_))
    && let Some(existing) = existing.filter(|existing| existing.item_type == items[0].item_type)
  {
    let built_id = std::mem::replace(&mut items[0].id, existing.id.clone());
    items[0].ordering = existing.ordering.clone();
    items[0].creation_date = existing.creation_date;
    for item in items.iter_mut().skip(1) {
      if item.parent_id.as_ref() == Some(&built_id) {
        item.parent_id = Some(existing.id.clone());
      }
    }
  }
  Ok(items)
}

struct AnswerBuilder {
  owner_id: Uid,
  items: Vec<Item>,
  problems: Vec<Problem>,
}

impl Build for AnswerBuilder {
  fn owner_id(&self) -> Uid {
    self.owner_id.clone()
  }

  /// Answers aren't pages yet. When they are, this is the user's default, as for pages a chat adds.
  fn natural_aspect(&self) -> f64 {
    2.0
  }

  fn push_item(&mut self, item: Item) {
    self.items.push(item);
  }

  fn report_invalid(&mut self, path: &str, message: &str) {
    self.problems.push(Problem { code: ProblemCode::InvalidInput, path: path.to_owned(), message: message.to_owned() });
  }

  /// The answer reader leaves no cells beyond the columns, which is what the add code warns of.

  fn chat_item(&mut self, spec: &Spec, _at: &BuildAt, _position: Vector<i64>) -> Option<Item> {
    self.report_invalid(&spec.path, "An answer can't hold links, files or work items.");
    None
  }
}

#[cfg(test)]
#[path = "answer_tests.rs"]
mod answer_tests;

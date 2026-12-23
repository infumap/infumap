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

//! Parse `infumap_add` and `infumap_import` and check required fields, ranges,
//! fields that don't apply where an item is placed (when that is known from the call itself), block Markdown in
//! notes, composites in composites, attachments only on items that hold them, nesting depth and the item limit.
//!
//! The fields themselves are read as `fields` reads them, which `infumap_update` shares.

use infusdk::item::work::{WorkAnswer, WorkAnswerType, WorkModel};
use infusdk::item::{ArrangeAlgorithm, ItemType, NoteFlags, PinnedTo, RatingType, is_attachments_item_type};
use infusdk::util::uid::{Uid, new_uid};
use serde_json::Value;
use time::Date;

pub use super::super::fields::{ColumnSpec, NoteStyle, Problem, ProblemCode, Sort};
use super::super::fields::{
  Fields, Holder, LAYOUTS, MAX_INDENT, MAX_SIZE_BL, NOTE_INDENT_SHIFT, RATING_DISPLAYS, Report, STYLES, Setting,
  SettingValue, block_markdown, capitalized, columns, describe, layout_without_sort, settings, sort, title,
};
use crate::util::mime::mime_type_from_title_extension;

/// The most items one call may create, attachments and items nested in created pages included.
pub const MAX_CREATED_ITEMS: usize = 500;
/// How deeply specs may nest: an item in a page in a table row is three deep.
pub const MAX_DEPTH: usize = 8;
const MAX_POSITION_BL: f64 = 1000.0;
/// The most text one text item may hold, and one call, in bytes of UTF-8.
pub const MAX_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_CALL_TEXT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug)]
pub struct AddCall {
  pub additions: Vec<Addition>,
}

impl AddCall {
  fn specs(&self) -> Vec<&Spec> {
    self.collect_specs(true)
  }

  /// A failed download leaves out its whole subtree, including data objects that would otherwise be stored.
  pub fn specs_to_write(&self) -> Vec<&Spec> {
    self.collect_specs(false)
  }

  fn collect_specs(&self, include_failed: bool) -> Vec<&Spec> {
    fn collect<'a>(items: impl IntoIterator<Item = &'a Spec>, specs: &mut Vec<&'a Spec>, include_failed: bool) {
      for spec in items {
        if !include_failed && spec.failed_download().is_some() {
          continue;
        }
        specs.push(spec);
        match &spec.kind {
          SpecKind::Page(PageSpec { items, .. })
          | SpecKind::Table(TableSpec { items, .. })
          | SpecKind::Composite { items, .. } => collect(items, specs, include_failed),
          _ => {}
        }
        collect(spec.attachments.iter(), specs, include_failed);
      }
    }
    let mut specs = Vec::new();
    collect(self.additions.iter().flat_map(|addition| &addition.items), &mut specs, include_failed);
    specs
  }

  /// The call's text items, at any depth, in the call's order.
  pub fn texts(&self) -> Vec<&TextSpec> {
    self
      .specs()
      .into_iter()
      .filter_map(|spec| match &spec.kind {
        SpecKind::Text(text) => Some(text),
        _ => None,
      })
      .collect()
  }

  /// Download targets, in call order within each kind.
  pub fn downloads_mut(&mut self) -> (Vec<&mut TextSpec>, Vec<&mut FileSpec>) {
    let mut texts = Vec::new();
    let mut files = Vec::new();
    for spec in self.additions.iter_mut().flat_map(|addition| &mut addition.items) {
      match &mut spec.kind {
        SpecKind::Text(text) if text.from_url.is_some() => texts.push(text),
        SpecKind::File(file) => files.push(file),
        _ => {}
      }
    }
    (texts, files)
  }

  /// Gives `model`, the chat's, to each standalone task and recipe in the call. Left to the user's default,
  /// it would run on whatever that is when it runs, often not the model the user was working with, which the server
  /// may then load for it. Instances use the model set by their recipe.
  pub fn give_work_model(&mut self, model: &WorkModel) {
    fn give<'a>(specs: impl IntoIterator<Item = &'a mut Spec>, model: &WorkModel) {
      for spec in specs {
        match &mut spec.kind {
          SpecKind::Work(work) if work.recipe_id.is_none() => work.model = Some(model.clone()),
          SpecKind::Page(PageSpec { items, .. })
          | SpecKind::Table(TableSpec { items, .. })
          | SpecKind::Composite { items, .. } => give(items.iter_mut(), model),
          _ => {}
        }
        give(spec.attachments.iter_mut(), model);
      }
    }
    give(self.additions.iter_mut().flat_map(|addition| addition.items.iter_mut()), model);
  }

  /// Only top-level import items can request a download.
  pub fn downloads(&self) -> Vec<&Spec> {
    self
      .additions
      .iter()
      .flat_map(|addition| &addition.items)
      .filter(|spec| matches!(&spec.kind, SpecKind::Text(TextSpec { from_url: Some(_), .. }) | SpecKind::File(_)))
      .collect()
  }
}

#[derive(Debug)]
pub struct Addition {
  pub at_path: String,
  pub at: Destination,
  pub items: Vec<Spec>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Destination {
  Into {
    container: Uid,
    place: Place,
  },
  AttachTo {
    item: Uid,
    field: Option<String>,
    before: Option<Uid>,
  },
  /// Directly below an item, in one composite: the item's, or a new one in the item's place, as dropping onto an
  /// item's lower edge composes in the UI.
  StackBelow {
    item: Uid,
  },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
  End,
  Start,
  After(Uid),
  Before(Uid),
}

#[derive(Debug)]
pub struct Spec {
  /// Only inside an attachments list. For a top-level addition the destination owns the name.
  pub field: Option<String>,
  pub path: String,
  pub kind: SpecKind,
  /// In blocks, on a spatial page.
  pub x: Option<f64>,
  pub y: Option<f64>,
  /// Width in blocks.
  pub w: Option<f64>,
  /// A table's height, a note's fixed height, or a vertical divider's length, in blocks.
  pub h: Option<f64>,
  /// On a calendar page. `end_date` is inclusive and not before `date`.
  pub date: Option<Date>,
  pub end_date: Option<Date>,
  /// In attachment order. Missing fields contribute no item.
  pub attachments: Vec<Spec>,
  /// The item toolbar's options, as `fields::SETTINGS` has them.
  pub settings: Vec<(&'static Setting, SettingValue)>,
  /// The pinned band of a list page the item goes in, when given: Some(None) is "none".
  pub pinned: Option<Option<PinnedTo>>,
}

impl Spec {
  pub fn setting(&self, name: &str) -> Option<&SettingValue> {
    self.settings.iter().find(|(setting, _)| setting.name == name).map(|(_, value)| value)
  }

  pub fn vertical(&self) -> bool {
    self.setting("direction") == Some(&SettingValue::Choice("vertical"))
  }
}

#[derive(Debug)]
pub enum SpecKind {
  Note(NoteSpec),
  Page(PageSpec),
  /// A composite's title shows only with its "showTitle" option.
  Composite {
    items: Vec<Spec>,
    title: Option<String>,
  },
  Table(TableSpec),
  Rating {
    value: i64,
    display: RatingType,
  },
  Link {
    target: Uid,
  },
  Divider,
  Text(TextSpec),
  File(FileSpec),
  Work(WorkSpec),
}

/// A recipe link supplies the entire definition of an instance.
#[derive(Debug)]
pub struct WorkSpec {
  pub title: Option<String>,
  pub recipe_id: Option<Uid>,
  pub instruction: Option<String>,
  pub answer: Option<WorkAnswer>,
  pub inputs: Option<Vec<InputSpec>>,
  /// A shared definition never runs.
  pub is_recipe: bool,
  /// Never in a call: the chat's own model, given by `AddCall::give_work_model`.
  pub model: Option<WorkModel>,
  pub tools: Vec<String>,
}

/// A text item's content is an object in the object store, written before the item is, so its id is chosen here,
/// once, and every plan of the call gives the item that id.
#[derive(Debug)]
pub struct TextSpec {
  pub id: Uid,
  pub title: String,
  /// Given in the call, or, for one with `from_url`, downloaded once the call has been checked.
  pub text: String,
  pub mime_type: &'static str,
  /// The source address for an imported text item.
  pub from_url: Option<String>,
  /// Where the downloaded text came from, after redirects, as the download service reports it.
  pub final_url: Option<String>,
  /// Why the download failed. The item isn't added, nor anything in it or attached to it; the rest of the call is.
  pub failed: Option<String>,
}

/// A PDF from the web. The ID is fixed when parsed so the download can be stored under the ID the plan uses.
#[derive(Debug)]
pub struct FileSpec {
  pub id: Uid,
  pub title: String,
  pub from_url: String,
  pub downloaded: Option<DownloadedFile>,
  pub failed: Option<String>,
}

#[derive(Debug)]
pub struct DownloadedFile {
  pub bytes: std::sync::Arc<Vec<u8>>,
  pub final_url: Option<String>,
}

impl Spec {
  /// Planning leaves out items whose downloads failed and reports them as not added.
  pub fn failed_download(&self) -> Option<&str> {
    match &self.kind {
      SpecKind::Text(text) => text.failed.as_deref(),
      SpecKind::File(file) => file.failed.as_deref(),
      _ => None,
    }
  }
}

#[derive(Debug)]
pub struct NoteSpec {
  pub text: String,
  pub style: NoteStyle,
  pub indent: i64,
  pub url: Option<String>,
}

impl NoteSpec {
  pub fn flags(&self) -> NoteFlags {
    let indent = NoteFlags::from_bits_truncate(self.indent << NOTE_INDENT_SHIFT);
    self.style.flags() | indent
  }
}

#[derive(Debug)]
pub struct PageSpec {
  pub title: String,
  pub layout: ArrangeAlgorithm,
  pub items: Vec<Spec>,
  pub sort: Option<Sort>,
  /// Only for a table-layout page.
  pub columns: Option<Vec<ColumnSpec>>,
}

#[derive(Debug)]
pub struct TableSpec {
  pub title: String,
  pub columns: Vec<ColumnSpec>,
  pub items: Vec<Spec>,
  pub sort: Option<Sort>,
}

/// Reads a call's arguments. Every problem is reported, each at its path; with any, nothing is to be added.
pub fn parse_call(arguments: &Value) -> Result<AddCall, Vec<Problem>> {
  let mut reader = Reader::default();
  let call = reader.call(arguments);
  reader.finish(call)
}

pub fn parse_import(arguments: &Value) -> Result<AddCall, Vec<Problem>> {
  let mut reader = Reader { importing: true, ..Reader::default() };
  let call = Fields::write_arguments(arguments, r#"{"at": …, "items": […]}"#, &mut reader)
    .and_then(|fields| reader.addition(fields))
    .map(|addition| AddCall { additions: vec![addition] });
  reader.finish(call)
}

impl Reader {
  fn finish(self, call: Option<AddCall>) -> Result<AddCall, Vec<Problem>> {
    match call {
      Some(call) if self.problems.is_empty() => Ok(call),
      _ => Err(self.problems),
    }
  }
}

/// Resolve links under the same lock as the rest of the plan.
#[derive(Clone, Debug, PartialEq)]
pub enum InputSpec {
  Attached,
  Parent,
  Field(String),
  ChildrenField { container_id: Uid, field: String },
  Item(Uid),
  Children(Uid),
}

pub(in crate::web::routes::command::workspace_tools) fn parse_work_inputs(
  value: &Value,
) -> Result<Vec<InputSpec>, String> {
  let values = value.as_array().ok_or("\"inputs\" must be a list of work inputs.")?;
  let mut reader = Reader::default();
  let inputs = values
    .iter()
    .enumerate()
    .filter_map(|(index, value)| reader.work_input(value, &format!("inputs[{index}]")))
    .collect();
  match reader.problems.first() {
    Some(problem) => Err(format!("{}: {}", problem.path, problem.message)),
    None => Ok(inputs),
  }
}

/// A destination: where an addition's items go, or where `infumap_update` moves an item.
pub fn destination(value: &Value, path: &str, reader: &mut dyn Report) -> Option<Destination> {
  let mut fields = Fields::of(value, path, "A destination", reader)?;
  let into = fields.link("into", false, reader);
  let attach_to = fields.link("attachTo", false, reader);
  let stack_below = fields.link("stackBelow", false, reader);
  let position = fields.choice("position", &[("start", Place::Start), ("end", Place::End)], false, reader);
  let after = fields.link("after", false, reader);
  let before = fields.link("before", false, reader);
  let field = fields.string("field", false, reader);
  if fields.has("field") && !fields.has("attachTo") {
    reader.problem(&fields.path("field"), "Use field with attachTo.");
  }
  fields.finish(reader);
  let given = |name: &str| fields.has(name);
  match (given("into"), given("attachTo"), given("stackBelow")) {
    (false, false, true) => {
      for name in ["position", "after", "before"].into_iter().filter(|name| given(name)) {
        reader.problem(
          &fields.path(name),
          format!("\"{name}\" doesn't go with \"stackBelow\", which groups items in one composite."),
        );
      }
      Some(Destination::StackBelow { item: stack_below? })
    }
    (into, attach, stack_below) if [into, attach, stack_below].iter().filter(|given| **given).count() > 1 => {
      reader.problem(path, "Choose only one of \"into\", \"attachTo\" or \"stackBelow\".");
      None
    }
    (false, false, false) => {
      reader.problem(
        path,
        "A destination needs \"into\" (a page, table or composite), \"attachTo\" (an item to attach to) or \
         \"stackBelow\" (an item to group with in a composite).",
      );
      None
    }
    (true, ..) => {
      let places = ["position", "after", "before"].into_iter().filter(|name| given(name)).count();
      if places > 1 {
        reader.problem(path, "Give at most one of \"position\", \"after\" and \"before\".");
      }
      let place = match (position, after, before) {
        (_, Some(after), _) => Some(Place::After(after)),
        (_, _, Some(before)) => Some(Place::Before(before)),
        (Some(position), ..) => Some(position),
        _ if places == 0 => Some(Place::End),
        _ => None,
      };
      Some(Destination::Into { container: into?, place: place? })
    }
    _ => {
      for name in ["position", "after"].into_iter().filter(|name| given(name)) {
        reader.problem(&fields.path(name), format!("Use \"{name}\" with \"into\"."));
      }
      Some(Destination::AttachTo { item: attach_to?, field: field.map(|name| name.trim().to_owned()), before })
    }
  }
}

fn no_position(holder: Holder, name: &str) -> &'static str {
  match holder {
    Holder::Attachment => "Attachments belong to their holder. Omit position and size coordinates.",
    Holder::Composite if name == "w" => "Items in a composite take its width. Omit \"w\".",
    Holder::Composite => "An item in a composite has no position: the composite stacks its items in order.",
    Holder::TableRows => "A table row has no position: rows show in the table's order.",
    Holder::Calendar => "A calendar page places items by \"date\", not by position.",
    _ => "This page shows its items in order. Omit this field.",
  }
}

/// The type a text item's title gives it, by its extension. The title decides, not what a download was served as: it
/// is the item's file name.
fn text_mime_type(fields: &Fields, title: Option<&str>, reader: &mut Reader) -> Option<&'static str> {
  match title.map(mime_type_from_title_extension) {
    None => None,
    Some(Some(mime_type)) if mime_type == "text/markdown" => Some("text/markdown"),
    Some(Some(mime_type)) if mime_type == "text/plain" => Some("text/plain"),
    Some(_) => {
      reader.problem(
        &fields.path("title"),
        "A text item's title is its file name: end it in .md for Markdown, or .txt for plain text.",
      );
      None
    }
  }
}

const TYPES: &[(&str, &str)] = &[
  ("note", "a note"),
  ("page", "a page"),
  ("composite", "a composite"),
  ("table", "a table"),
  ("rating", "a rating"),
  ("link", "a link"),
  ("divider", "a divider"),
  ("text", "a text item"),
  ("work", "a work item"),
  ("recipe", "a recipe"),
];

const ANSWERS: &[(&str, WorkAnswerType)] = &[
  ("note", WorkAnswerType::Note),
  ("markdown", WorkAnswerType::Markdown),
  ("composite", WorkAnswerType::Composite),
  ("table", WorkAnswerType::Table),
  ("rating", WorkAnswerType::Rating),
];

const PINS: &[(&str, Option<PinnedTo>)] =
  &[("top", Some(PinnedTo::Top)), ("bottom", Some(PinnedTo::Bottom)), ("none", None)];

fn item_type(type_name: &str) -> ItemType {
  match type_name {
    "a note" => ItemType::Note,
    "a page" => ItemType::Page,
    "a composite" => ItemType::Composite,
    "a table" => ItemType::Table,
    "a rating" => ItemType::Rating,
    "a link" => ItemType::Link,
    "a text item" => ItemType::Text,
    "a file" => ItemType::File,
    "a work item" | "a recipe" => ItemType::Work,
    _ => ItemType::Divider,
  }
}

/// A note's fields, checked as for every note a model adds: "text" is one block, "indent" goes with a list style.
/// Without `with_url` there is no "url" field, and one given is left for `Fields::finish` to report.
pub fn note_spec(fields: &mut Fields, with_url: bool, reader: &mut dyn Report) -> Option<NoteSpec> {
  let text = fields.string("text", true, reader);
  let style = fields.choice("style", STYLES, false, reader).unwrap_or(NoteStyle::Paragraph);
  let indent = fields.integer("indent", false, reader).unwrap_or(0);
  let url = if with_url { fields.string("url", false, reader) } else { None };
  if !(0..=MAX_INDENT).contains(&indent) {
    reader.problem(&fields.path("indent"), format!("\"indent\" is a level from 0 to {MAX_INDENT}."));
  } else if indent > 0 && !style.is_list() {
    reader.problem(&fields.path("indent"), "\"indent\" nests list items: it is only for bullet and numbered notes.");
  }
  if let Some(url) = &url
    && !(url.starts_with("https://") || url.starts_with("http://"))
  {
    reader.problem(&fields.path("url"), "\"url\" is a web address starting https:// or http://.");
  }
  let text = text?;
  if let Some(message) = block_markdown(&text, style) {
    reader.problem(&fields.path("text"), message);
  }
  Some(NoteSpec { text, style, indent: indent.clamp(0, MAX_INDENT), url })
}

#[derive(Default)]
struct Reader {
  importing: bool,
  problems: Vec<Problem>,
  created: usize,
  /// The text of the call's text items so far, in bytes.
  text_bytes: usize,
}

impl Report for Reader {
  fn report(&mut self, problem: Problem) {
    self.problems.push(problem);
  }
}

impl Reader {
  fn problem(&mut self, path: &str, message: impl Into<String>) {
    self.problems.push(Problem { code: ProblemCode::InvalidInput, path: path.to_owned(), message: message.into() });
  }

  fn limit(&mut self, path: &str, message: impl Into<String>) {
    self.problems.push(Problem { code: ProblemCode::Limit, path: path.to_owned(), message: message.into() });
  }

  fn call(&mut self, arguments: &Value) -> Option<AddCall> {
    let mut fields = Fields::write_arguments(arguments, "{\"additions\": […]}", self)?;
    let additions = fields.array("additions", true, self);
    fields.finish(self);
    let additions = additions?;
    if additions.is_empty() {
      self.problem("additions", "\"additions\" is empty; give at least one addition: {\"at\": …, \"items\": […]}.");
    }
    let additions = additions
      .iter()
      .enumerate()
      .filter_map(|(index, addition)| {
        let fields = Fields::of(addition, &format!("additions[{index}]"), "An addition", self)?;
        self.addition(fields)
      })
      .collect::<Vec<_>>();
    Some(AddCall { additions })
  }

  fn addition(&mut self, mut fields: Fields) -> Option<Addition> {
    let at_path = fields.path("at");
    let at = fields.value("at");
    let items = fields.array("items", true, self);
    fields.finish(self);
    let at = match at {
      Some(at) => destination(at, &at_path, self),
      None => {
        self.problem(
          &fields.path("at"),
          "An addition needs \"at\", its destination: {\"into\": …}, {\"attachTo\": …} or {\"stackBelow\": …}.",
        );
        None
      }
    };
    // For an existing container the database tells us the holder at planning time.
    let parent = match at {
      Some(Destination::AttachTo { ref field, ref before, .. }) => {
        if before.is_some() {
          self.problem(&fields.path("at.before"), "Only a move can restore attachment order. New attachments append.");
        }
        if let Some(field) = field
          && (field.is_empty() || items.is_some_and(|values| values.len() != 1))
        {
          self.problem(&fields.path("at.field"), "Give one item and a nonempty field name.");
        }
        Some(Holder::Attachment)
      }
      // Stacked items share a composite, whether it already exists or needs to be created.
      Some(Destination::StackBelow { .. }) => Some(Holder::Composite),
      _ => None,
    };
    let items = items?;
    if items.is_empty() {
      self.problem(&fields.path("items"), "\"items\" is empty; give the items to add.");
    }
    let mut items = self.specs(items, &fields.path("items"), parent, 1);
    // Build existing-holder and nested values through the same path, including
    // downloaded items and work that needs to validate its own output field.
    let at = at?;
    if let Destination::AttachTo { field: Some(name), .. } = &at
      && let [value] = items.as_mut_slice()
    {
      value.field = Some(name.clone());
    }
    Some(Addition { at_path, at, items })
  }

  fn specs(&mut self, values: &[Value], path: &str, parent: Option<Holder>, depth: usize) -> Vec<Spec> {
    let mut specs = Vec::new();
    for (index, value) in values.iter().enumerate() {
      let path = format!("{path}[{index}]");
      if value.is_null() {
        self.problem(&path, "Omit missing items instead of giving null.");
        continue;
      }
      specs.extend(self.spec(value, &path, parent, depth));
    }
    specs
  }

  fn spec(&mut self, value: &Value, path: &str, parent: Option<Holder>, depth: usize) -> Option<Spec> {
    if depth > MAX_DEPTH {
      self.limit(path, format!("Items can nest at most {MAX_DEPTH} deep. Add deeper items in a later call."));
      return None;
    }
    let mut fields = Fields::of(value, path, "An item", self)?;
    // Imported documents can carry ordinary attachments. Only the documents
    // themselves use the import syntax and request network access.
    let importing = self.importing && depth == 1;
    let type_name = if importing {
      fields.choice("format", &[("markdown", "a text item"), ("pdf", "a file")], true, self)?
    } else {
      fields.choice("type", TYPES, true, self)?
    };
    let item_type = item_type(type_name);
    self.created += 1;
    if self.created == MAX_CREATED_ITEMS + 1 {
      self.limit(
        path,
        format!("A call can create at most {MAX_CREATED_ITEMS} items, attachments included. Split the work over several calls."),
      );
    }
    fields.kind = type_name;

    let x = fields.number("x", self);
    let y = fields.number("y", self);
    let w = fields.number("w", self);
    let h = if matches!(type_name, "a table" | "a note" | "a divider") { fields.number("h", self) } else { None };
    let date = fields.date("date", self);
    let end_date = fields.date("endDate", self);
    self.check_placement(&fields, parent, item_type, x, y, w, h, date, end_date);

    let kind = match type_name {
      "a note" => self.note(&mut fields),
      "a page" => self.page(&mut fields, depth),
      "a composite" => {
        if parent == Some(Holder::Composite) {
          self.problem(
            &fields.path("type"),
            "A composite can't hold a composite. Put these items in the outer composite, or use a page.",
          );
        }
        let items = fields.array("items", true, self);
        if items.is_some_and(|items| items.is_empty()) {
          self.problem(&fields.path("items"), "A composite needs at least one item.");
        }
        let items = items.map(|items| self.specs(items, &fields.path("items"), Some(Holder::Composite), depth + 1));
        let title =
          if fields.has("title") { title(&mut fields, self) } else { fields.value("title").map(|_| String::new()) };
        items.map(|items| SpecKind::Composite { items, title })
      }
      "a table" => self.table(&mut fields, depth),
      "a rating" => {
        let value = fields.integer("value", true, self);
        let display = fields.choice("display", RATING_DISPLAYS, false, self).unwrap_or(RatingType::Star);
        match value {
          Some(value) if (0..=5).contains(&value) => Some(SpecKind::Rating { value, display }),
          Some(_) => {
            self.problem(&fields.path("value"), "A rating's \"value\" is a whole number from 0 to 5.");
            None
          }
          None => None,
        }
      }
      "a link" => fields.link("target", true, self).map(|target| SpecKind::Link { target }),
      "a text item" | "a file" if importing => self.import(&mut fields, item_type),
      "a text item" => self.text(&mut fields),
      "a work item" | "a recipe" => self.work(&mut fields, type_name == "a recipe"),
      _ => Some(SpecKind::Divider),
    };

    let field = fields.field_name(self);
    if field.is_some() && (depth == 1 || parent != Some(Holder::Attachment)) {
      self.problem(
        &fields.path("field"),
        "Put field on an item inside attachments, or beside attachTo in at for an existing holder. A row itself has no field.",
      );
    }
    let attachments = match fields.value("attachments") {
      None => Vec::new(),
      Some(_) if !is_attachments_item_type(item_type) => {
        self.problem(
          &fields.path("attachments"),
          format!(
            "{} can't have attachments. Of the items you can create, notes, pages, tables and text items can.",
            capitalized(type_name)
          ),
        );
        Vec::new()
      }
      Some(Value::Array(values)) => self.attachments(values, &fields.path("attachments"), depth),
      Some(value) => {
        self.problem(&fields.path("attachments"), format!("\"attachments\" must be a list, not {}.", describe(value)));
        Vec::new()
      }
    };
    let layout = match &kind {
      Some(SpecKind::Page(page)) => Some(page.layout),
      _ => None,
    };
    let settings = settings(&mut fields, item_type, layout, self);
    let pinned = fields.choice("pinned", PINS, false, self);
    if pinned.is_some() && !matches!(parent, Some(Holder::Ordered) | None) {
      self.problem(&fields.path("pinned"), "\"pinned\" is for items in a list page: its top or bottom band.");
    }
    fields.finish(self);
    let spec =
      Spec { path: path.to_owned(), field, kind: kind?, x, y, w, h, date, end_date, attachments, settings, pinned };
    if matches!(spec.kind, SpecKind::Divider) {
      self.check_divider(&spec, parent);
    }
    Some(spec)
  }

  /// A divider's length is its width when it is horizontal and its height when vertical, and only a divider on a
  /// spatial page can be vertical: elsewhere dividers are lines between items.
  fn check_divider(&mut self, spec: &Spec, parent: Option<Holder>) {
    let vertical = spec.vertical();
    if vertical && spec.w.is_some() {
      self.problem(&format!("{}.w", spec.path), "A vertical divider's length is \"h\"; give \"h\" instead of \"w\".");
    }
    if !vertical && spec.h.is_some() {
      self.problem(&format!("{}.h", spec.path), "A horizontal divider's length is \"w\"; \"h\" is for a vertical one.");
    }
    if vertical && !matches!(parent, Some(Holder::Spatial) | None) {
      self.problem(
        &format!("{}.direction", spec.path),
        "Only a divider on a spatial page can be vertical; elsewhere a divider is a line between items.",
      );
    }
  }

  fn attachments(&mut self, values: &[Value], path: &str, depth: usize) -> Vec<Spec> {
    let mut attachments = Vec::new();
    let mut names = std::collections::HashSet::new();
    for (index, value) in values.iter().enumerate() {
      let path = format!("{path}[{index}]");
      if value.is_null() {
        self.problem(&path, "Omit missing attachments. Give a table value its column name in \"field\".");
      } else if let Some(spec) = self.spec(value, &path, Some(Holder::Attachment), depth + 1) {
        if let Some(name) = &spec.field
          && !names.insert(name.to_ascii_lowercase())
        {
          self.problem(
            &format!("{path}.field"),
            format!("This item already has a {name:?} attachment. Choose another field name."),
          );
        }
        attachments.push(spec);
      }
    }
    attachments
  }

  #[allow(clippy::too_many_arguments)]
  fn check_placement(
    &mut self,
    fields: &Fields,
    parent: Option<Holder>,
    item_type: ItemType,
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    date: Option<Date>,
    end_date: Option<Date>,
  ) {
    for (name, value, range) in [
      ("x", x, 0.0..=MAX_POSITION_BL),
      ("y", y, 0.0..=MAX_POSITION_BL),
      ("w", w, 1.0..=MAX_SIZE_BL),
      ("h", h, 1.0..=MAX_SIZE_BL),
    ] {
      let Some(value) = value else { continue };
      if let Some(holder) = parent
        && !holder.allows_geometry(name, item_type == ItemType::Table)
      {
        self.problem(&fields.path(name), no_position(holder, name));
      } else if !range.contains(&value) {
        self
          .problem(&fields.path(name), format!("\"{name}\" is in blocks, from {} to {}.", range.start(), range.end()));
      }
    }
    // Whether a field was given, valid or not: a wrong value is reported on its own.
    let (has_x, has_y) = (fields.has("x"), fields.has("y"));
    match parent {
      Some(Holder::Spatial) if !has_x || !has_y => self.problem(
        &fields.path,
        "An item on a spatial page needs \"x\" and \"y\": where its top left goes, in blocks from the page's top left.",
      ),
      None if has_x != has_y => {
        self.problem(&fields.path, "\"x\" and \"y\" go together.");
      }
      None if item_type != ItemType::Table && (fields.has("w") || h.is_some()) && !has_x && !has_y => {
        self.problem(&fields.path, "\"w\" and \"h\" go with \"x\" and \"y\", on a spatial page.");
      }
      _ => {}
    }

    let dated = matches!(parent, Some(Holder::Calendar) | None);
    if !dated {
      for name in ["date", "endDate"].into_iter().filter(|name| fields.has(name)) {
        self.problem(&fields.path(name), format!("\"{name}\" is only for items on a calendar page."));
      }
    }
    if parent == Some(Holder::Calendar) && date.is_none() && !fields.has("date") {
      self.problem(&fields.path, "An item on a calendar page needs \"date\": \"YYYY-MM-DD\".");
    }
    if dated && end_date.is_some() && !fields.has("date") {
      self.problem(&fields.path("endDate"), "\"endDate\" goes with \"date\": give the first day too.");
    }
    if let (Some(date), Some(end_date)) = (date, end_date)
      && end_date < date
    {
      self.problem(&fields.path("endDate"), "\"endDate\" is the last day, so it can't be before \"date\".");
    }
  }

  fn note(&mut self, fields: &mut Fields) -> Option<SpecKind> {
    note_spec(fields, true, self).map(SpecKind::Note)
  }

  fn import(&mut self, fields: &mut Fields, item_type: ItemType) -> Option<SpecKind> {
    let title = title(fields, self);
    let url = fields.string("url", true, self)?;
    if !reqwest::Url::parse(&url)
      .is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some())
    {
      self.problem(&fields.path("url"), "Give an HTTP or HTTPS address.");
    }
    let title = title?;
    let mime = mime_type_from_title_extension(&title);
    if item_type == ItemType::File {
      if mime.as_deref() != Some("application/pdf") {
        self.problem(&fields.path("title"), "End the original PDF's file name in .pdf.");
      }
      Some(SpecKind::File(FileSpec { id: new_uid(), title, from_url: url, downloaded: None, failed: None }))
    } else {
      if mime.as_deref() != Some("text/markdown") {
        self.problem(&fields.path("title"), "End the Markdown file name in .md.");
      }
      Some(SpecKind::Text(TextSpec {
        id: new_uid(),
        title,
        text: String::new(),
        mime_type: "text/markdown",
        from_url: Some(url),
        final_url: None,
        failed: None,
      }))
    }
  }

  fn text(&mut self, fields: &mut Fields) -> Option<SpecKind> {
    let title = title(fields, self);
    let text = fields.string("text", true, self);
    let mime_type = text_mime_type(fields, title.as_deref(), self);
    let text = text?;
    if text.len() > MAX_TEXT_BYTES {
      self.limit(
        &fields.path("text"),
        format!(
          "A text item can hold at most {} KiB; this is {} KiB. Split it over several text items.",
          MAX_TEXT_BYTES / 1024,
          text.len().div_ceil(1024)
        ),
      );
    }
    self.text_bytes += text.len();
    if self.text_bytes > MAX_CALL_TEXT_BYTES && self.text_bytes - text.len() <= MAX_CALL_TEXT_BYTES {
      self.limit(
        &fields.path("text"),
        format!(
          "A call can add at most {} MiB of text. Add the rest in a later call.",
          MAX_CALL_TEXT_BYTES / (1024 * 1024)
        ),
      );
    }
    Some(SpecKind::Text(TextSpec {
      id: new_uid(),
      title: title?,
      text,
      mime_type: mime_type?,
      from_url: None,
      final_url: None,
      failed: None,
    }))
  }

  /// Relative inputs are checked at the eventual placement, including when applying a recipe.
  fn work(&mut self, fields: &mut Fields, is_recipe: bool) -> Option<SpecKind> {
    let title = if fields.has("title") { title(fields, self) } else { None };
    let recipe_id = fields.link("recipe", false, self);
    if fields.has("recipe") {
      if is_recipe {
        self.problem(&fields.path("recipe"), "A recipe cannot use another recipe.");
      }
      for key in ["instruction", "inputs", "tools", "answer", "columns", "allowNotRelevant"] {
        if fields.has(key) {
          self.problem(
            &fields.path(key),
            "A recipe instance uses the entire recipe. Omit this setting or create standalone work.",
          );
        }
      }
    }
    let instruction = fields.string("instruction", !fields.has("recipe"), self);
    if instruction.as_ref().is_some_and(|instruction| instruction.trim().is_empty()) {
      self.problem(&fields.path("instruction"), "\"instruction\" is empty.");
    }
    let answer_type = fields.choice("answer", ANSWERS, false, self);
    let columns = match fields.array("columns", false, self) {
      None => None,
      Some(values) => {
        let path = fields.path("columns");
        let names = values
          .iter()
          .enumerate()
          .map(|(index, value)| match value {
            Value::String(name) => Some(name.clone()),
            other => {
              self.problem(&format!("{path}[{index}]"), format!("A column's name is text, not {}.", describe(other)));
              None
            }
          })
          .collect::<Vec<_>>();
        names.into_iter().collect::<Option<Vec<_>>>()
      }
    };
    let allow_irrelevant = fields.boolean("allowNotRelevant", self);
    for name in ["columns", "allowNotRelevant"] {
      if fields.has(name) && !fields.has("answer") {
        self.problem(&fields.path(name), format!("\"{name}\" goes with \"answer\": give that too."));
      }
    }
    let answer = answer_type.map(|answer_type| WorkAnswer {
      answer_type,
      columns,
      allow_irrelevant: allow_irrelevant.unwrap_or(false),
    });
    if let Some(Err(message)) = answer.as_ref().map(WorkAnswer::validate) {
      self.problem(&fields.path("columns"), message);
    } else if let Some(names) = answer.as_ref().and_then(|a| a.columns.as_ref())
      && let Err(error) = infusdk::item::table_row::validate_column_names(names.iter().map(String::as_str))
    {
      self.problem(&fields.path("columns"), error.to_string());
    }
    let inputs = match fields.array("inputs", false, self) {
      None => None,
      Some(values) => {
        let path = fields.path("inputs");
        let inputs = values
          .iter()
          .enumerate()
          .map(|(index, value)| self.work_input(value, &format!("{path}[{index}]")))
          .collect::<Vec<_>>();
        inputs.into_iter().collect::<Option<Vec<_>>>()
      }
    };
    let tools = fields
      .array("tools", false, self)
      .map(|values| {
        infusdk::item::work::parse_work_tools(&Value::Array(values.clone())).unwrap_or_else(|message| {
          self.problem(&fields.path("tools"), message);
          Vec::new()
        })
      })
      .unwrap_or_default();
    Some(SpecKind::Work(WorkSpec {
      tools,
      title,
      recipe_id,
      instruction: instruction.map(|text| text.trim().to_owned()),
      answer,
      inputs,
      is_recipe,
      model: None,
    }))
  }

  fn work_input(&mut self, value: &Value, path: &str) -> Option<InputSpec> {
    let mut fields = Fields::of(value, path, "An input", self)?;
    if fields.has("field") {
      let field = fields.field_name(self)?;
      let input = if fields.has("children") {
        InputSpec::ChildrenField { container_id: fields.link("children", true, self)?, field }
      } else {
        InputSpec::Field(field)
      };
      fields.finish(self);
      return Some(input);
    }
    let kinds = ["attached", "parent", "item", "children"];
    let given = kinds.iter().filter(|kind| fields.has(kind)).copied().collect::<Vec<_>>();
    if given.len() != 1 {
      self.problem(
        path,
        r#"Use {"field":"Summary"}, {"children":link,"field":"Summary"}, {"attached":true}, {"parent":true}, {"item":link} or {"children":link}."#,
      );
      for kind in kinds {
        fields.value(kind);
      }
      return None;
    }
    let input = match given[0] {
      kind @ ("attached" | "parent") => {
        let name = if kind == "attached" { "attached" } else { "parent" };
        match fields.boolean(name, self) {
          Some(true) if kind == "attached" => Some(InputSpec::Attached),
          Some(true) => Some(InputSpec::Parent),
          Some(false) => {
            self.problem(&fields.path(name), format!("\"{name}\" is true, or left out."));
            None
          }
          None => None,
        }
      }
      "item" => fields.link("item", true, self).map(InputSpec::Item),
      "children" => fields.link("children", true, self).map(InputSpec::Children),
      _ => unreachable!(),
    };
    fields.finish(self);
    input
  }

  fn page(&mut self, fields: &mut Fields, depth: usize) -> Option<SpecKind> {
    let title = title(fields, self);
    let layout = fields.choice("layout", LAYOUTS, true, self);
    let columns = match fields.value("columns") {
      None => None,
      Some(_) if layout.is_some_and(|layout| layout != ArrangeAlgorithm::Table) => {
        self.problem(&fields.path("columns"), "\"columns\" is only for a table, or a page with the table layout.");
        None
      }
      Some(_) => columns(fields, false, self),
    };
    let sort = match (fields.value("sort"), layout) {
      (Some(_), Some(layout)) => match layout_without_sort(layout) {
        Some(reason) => {
          self.problem(&fields.path("sort"), reason);
          None
        }
        None => sort(fields, columns.as_deref().unwrap_or(&[]), self),
      },
      _ => None,
    };
    let items = match (fields.array("items", false, self), layout) {
      (Some(items), Some(layout)) => {
        self.specs(items, &fields.path("items"), Some(Holder::of_layout(layout)), depth + 1)
      }
      _ => Vec::new(),
    };
    Some(SpecKind::Page(PageSpec { title: title?, layout: layout?, items, sort, columns }))
  }

  fn table(&mut self, fields: &mut Fields, depth: usize) -> Option<SpecKind> {
    let title = title(fields, self);
    let columns = match fields.value("columns") {
      Some(_) => columns(fields, true, self),
      None => {
        self.problem(
          &fields.path("columns"),
          "A table needs headings, for example \"columns\":[\"Company\",\"Country\",\"Summary\",\"Rating\"].",
        );
        None
      }
    };
    // A sort by a column is checked against the columns, so not when they are wrong.
    let sort = match (fields.value("sort"), &columns) {
      (Some(_), Some(columns)) => sort(fields, columns, self),
      _ => None,
    };
    let items = match fields.array("items", false, self) {
      Some(items) => self.specs(items, &fields.path("items"), Some(Holder::TableRows), depth + 1),
      None => Vec::new(),
    };
    Some(SpecKind::Table(TableSpec { title: title?, columns: columns?, items, sort }))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::web::routes::command::workspace_tools::fields::SettingValue;
  use infusdk::item::TableColumnAlign;
  use serde_json::json;
  use time::Month;

  const PAGE: &str = "infumap://0123456789abcdef0123456789abcdef";
  const NOTE: &str = "infumap://fedcba9876543210fedcba9876543210";

  fn problems(arguments: Value) -> Vec<(String, String)> {
    parse_call(&arguments)
      .err()
      .unwrap_or_default()
      .into_iter()
      .map(|problem| (problem.path, problem.message))
      .collect()
  }

  fn into_page(items: Value) -> Value {
    json!({ "additions": [{ "at": { "into": PAGE }, "items": items }] })
  }

  fn one_problem(arguments: Value) -> (String, String) {
    let mut found = problems(arguments);
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
  }

  fn page_id() -> Uid {
    PAGE.trim_start_matches("infumap://").to_owned()
  }

  #[test]
  fn markdown_is_available_for_work_and_recipes() {
    for kind in ["work", "recipe"] {
      let input = into_page(json!([{"type": kind, "title": "Report", "instruction": "Review", "answer": "markdown"}]));
      let call = parse_call(&input).unwrap();
      let SpecKind::Work(work) = &call.additions[0].items[0].kind else { panic!() };
      assert_eq!(work.answer.as_ref().unwrap().answer_type, WorkAnswerType::Markdown);
    }
  }

  #[test]
  fn a_call_reads_into_specs() {
    let call = parse_call(&json!({ "additions": [
      { "at": { "into": PAGE, "after": NOTE }, "items": [
        { "type": "composite", "x": 24, "y": 2, "w": 12, "items": [
          { "type": "note", "text": "Kyoto options", "style": "heading2" },
          { "type": "note", "text": "Near the **station**.", "style": "bullet", "indent": 1 }] },
        { "type": "table", "title": "Inns", "x": "24", "y": 7, "w": 14, "h": 4, "sort": { "column": "Rating", "descending": true },
          "columns": [{ "name": "Inn" }, { "name": "Rating", "align": "center" }, { "name": "Website", "w": 6 }],
          "items": [
            { "type": "note", "text": "Kyoto Inn", "attachments": [{ "type": "rating", "field": "Rating", "value": 4, "display": "number" }] }] },
        { "type": "page", "title": "Days", "layout": "calendar", "items": [
          { "type": "note", "text": "Arrive", "date": "2027-03-01", "endDate": "2027-03-02" }] },
        { "type": "link", "target": NOTE },
        { "type": "divider" }] },
      { "at": { "attachTo": NOTE, "field": "Summary" }, "items": [{ "type": "note", "text": "Summary", "url": "https://e.com" }] }] }))
    .unwrap();
    assert_eq!(call.additions.len(), 2);
    let first = &call.additions[0];
    assert_eq!(
      first.at,
      Destination::Into { container: page_id(), place: Place::After(NOTE.trim_start_matches("infumap://").to_owned()) }
    );
    assert_eq!(first.items.len(), 5);
    let SpecKind::Composite { items, .. } = &first.items[0].kind else { panic!() };
    assert_eq!((first.items[0].x, first.items[0].y, first.items[0].w), (Some(24.0), Some(2.0), Some(12.0)));
    let SpecKind::Note(note) = &items[1].kind else { panic!() };
    assert_eq!(items[1].path, "additions[0].items[0].items[1]");
    assert_eq!(note.flags().bits(), (NoteFlags::Bullet1 | NoteFlags::Indent1).bits());
    let SpecKind::Table(table) = &first.items[1].kind else { panic!() };
    assert_eq!(first.items[1].x, Some(24.0), "a number in a string is taken");
    assert_eq!(first.items[1].h, Some(4.0));
    assert_eq!(table.sort, Some(Sort::Column { index: 1, descending: true }));
    assert_eq!(table.columns[1].align, Some(TableColumnAlign::Center));
    let row = &table.items[0];
    assert_eq!(row.attachments.len(), 1);
    assert_eq!(row.attachments[0].field.as_deref(), Some("Rating"));
    let SpecKind::Page(page) = &first.items[2].kind else { panic!() };
    assert_eq!(page.layout, ArrangeAlgorithm::Calendar);
    assert_eq!(page.items[0].date, Some(Date::from_calendar_date(2027, Month::March, 1).unwrap()));
    assert_eq!(page.items[0].end_date, Some(Date::from_calendar_date(2027, Month::March, 2).unwrap()));
    assert!(matches!(first.items[3].kind, SpecKind::Link { .. }));
    assert!(matches!(first.items[4].kind, SpecKind::Divider));
    assert_eq!(
      call.additions[1].at,
      Destination::AttachTo { item: NOTE[10..].to_owned(), field: Some("Summary".to_owned()), before: None }
    );
  }

  #[test]
  fn every_problem_is_reported_at_its_path() {
    let found = problems(json!({ "additions": [
      { "at": { "into": PAGE }, "items": [
        { "type": "note" },
        { "type": "rating", "value": 7 },
        { "type": "page", "title": "Plans", "layout": "board" },
        { "type": "note", "text": "ok", "colour": "red" }] },
      { "at": {}, "items": [] }] }));
    let paths = found.iter().map(|(path, _)| path.as_str()).collect::<Vec<_>>();
    assert_eq!(
      paths,
      [
        "additions[0].items[0].text",
        "additions[0].items[1].value",
        "additions[0].items[2].layout",
        "additions[0].items[3].colour",
        "additions[1].at",
        "additions[1].items",
      ],
      "{found:?}"
    );
    assert_eq!(found[0].1, "A note needs \"text\".");
    assert!(found[2].1.contains("\"spatial\", \"document\", \"list\""), "{}", found[2].1);
    assert_eq!(
      found[3].1,
      "A note has no property \"colour\". Its properties are \"type\", \"x\", \"y\", \"w\", \"h\", \"date\", \"endDate\", \"text\", \
       \"style\", \"indent\", \"url\", \"field\", \"attachments\", \"align\", \"border\", \"copyButton\", \"icon\", \"pinned\"."
    );
  }

  #[test]
  fn the_call_and_its_additions_must_be_shaped_right() {
    let additions = json!([{"at": {"into": PAGE}, "items": [{"type": "note", "text": "New note"}]}]);
    assert!(parse_call(&json!({"additions": additions})).is_ok());
    assert_eq!(one_problem(json!({"version": 2, "additions": additions})).0, "version");
    assert_eq!(one_problem(json!({})), ("additions".to_owned(), "The call needs \"additions\".".to_owned()));
    assert_eq!(one_problem(json!({ "additions": [] })).0, "additions");
    assert_eq!(
      one_problem(json!({ "additions": [{ "items": [{ "type": "divider" }] }] })),
      (
        "additions[0].at".to_owned(),
        "An addition needs \"at\", its destination: {\"into\": …}, {\"attachTo\": …} or {\"stackBelow\": …}."
          .to_owned()
      )
    );
    assert_eq!(one_problem(into_page(json!([null]))).0, "additions[0].items[0]");
    assert_eq!(one_problem(into_page(json!(["a note"]))).1, "An item is an object; additions[0].items[0] is a string.");
    assert_eq!(
      one_problem(into_page(json!([{ "type": "heading" }]))).1,
      "\"type\" can't be \"heading\". It is one of \"note\", \"page\", \"composite\", \"table\", \"rating\", \"link\", \"divider\", \"text\", \"work\", \"recipe\"."
    );
  }

  #[test]
  fn destinations_accept_only_their_own_placement_options() {
    let at = |at: Value| problems(json!({ "additions": [{ "at": at, "items": [{ "type": "divider" }] }] }));
    assert!(at(json!({ "into": PAGE, "position": "start" })).is_empty());
    assert!(at(json!({ "into": format!("[Trip]({PAGE})") })).is_empty(), "a Markdown link is read as reads give it");
    assert_eq!(at(json!({ "into": PAGE, "attachTo": NOTE }))[0].0, "additions[0].at");
    assert!(at(json!({}))[0].1.starts_with("A destination needs \"into\""));
    assert_eq!(
      at(json!({ "into": PAGE, "after": NOTE, "before": NOTE }))[0].1,
      "Give at most one of \"position\", \"after\" and \"before\"."
    );
    assert_eq!(at(json!({ "into": PAGE, "index": 1 }))[0].0, "additions[0].at.index");
    assert_eq!(at(json!({ "into": PAGE, "position": "middle" }))[0].0, "additions[0].at.position");
    assert_eq!(
      at(json!({ "into": "the trip page" }))[0].1,
      "\"into\" is an item's infumap:// link, from a read or an earlier result."
    );
    assert_eq!(at(json!({ "attachTo": NOTE, "after": NOTE }))[0].0, "additions[0].at.after");
    assert_eq!(at(json!({"attachTo": NOTE, "index": 0}))[0].0, "additions[0].at.index");
    assert!(at(json!({"attachTo": NOTE, "field": "Rating"})).is_empty());
    assert!(at(json!({"stackBelow": NOTE})).is_empty());
    assert_eq!(at(json!({"stackBelow": NOTE, "into": PAGE}))[0].0, "additions[0].at");
    assert_eq!(at(json!({"below": NOTE}))[0].0, "additions[0].at.below");
    assert_eq!(
      at(json!({ "into": PAGE, "attach_to": NOTE }))[0].1,
      "Unknown property \"attach_to\". Did you mean \"attachTo\"?"
    );
  }

  #[test]
  fn table_dimensions_still_require_valid_sizes_and_a_layout_that_uses_them() {
    let table = json!({"type":"table","title":"T","columns":["Name"],"w":12,"h":8});
    let composite = json!({"type":"composite","items":[table]});
    assert_eq!(one_problem(into_page(json!([composite]))).0, "additions[0].items[0].items[0].w");
    let mut row = table.clone();
    row["items"] = json!([table]);
    assert_eq!(problems(into_page(json!([row]))).len(), 2);
    let mut invalid = table;
    invalid["h"] = json!(0);
    assert_eq!(one_problem(into_page(json!([invalid]))).1, "\"h\" is in blocks, from 1 to 200.");
  }

  #[test]
  fn positions_and_dates_apply_where_the_parent_places_items_by_them() {
    // Items added into an existing container are checked once it is known; only pairing and ranges here.
    assert!(problems(into_page(json!([{ "type": "divider", "x": 1, "y": 2, "date": "2027-01-01" }]))).is_empty());
    assert_eq!(one_problem(into_page(json!([{ "type": "divider", "x": 1 }]))).1, "\"x\" and \"y\" go together.");
    assert_eq!(one_problem(into_page(json!([{ "type": "divider", "w": 3 }]))).0, "additions[0].items[0]");
    assert_eq!(
      one_problem(into_page(json!([{ "type": "divider", "x": -1, "y": 0 }]))).1,
      "\"x\" is in blocks, from 0 to 1000."
    );
    assert_eq!(
      one_problem(into_page(json!([{ "type": "divider", "x": 0, "y": 0, "w": 0.5 }]))).0,
      "additions[0].items[0].w"
    );
    assert_eq!(one_problem(into_page(json!([{ "type": "divider", "x": "left", "y": 0 }]))).1, "\"x\" is a number.");
    assert_eq!(
      one_problem(into_page(json!([{ "type": "note", "text": "", "h": 3 }]))).1,
      "\"w\" and \"h\" go with \"x\" and \"y\", on a spatial page."
    );
    assert_eq!(
      one_problem(into_page(json!([{ "type": "rating", "value": 3, "h": 3 }]))).1,
      "A rating has no property \"h\". Its properties are \"type\", \"x\", \"y\", \"w\", \"date\", \"endDate\", \"value\", \"display\", \"field\", \"attachments\", \"pinned\"."
    );

    let in_page = |layout: &str, item: Value| {
      problems(into_page(json!([{ "type": "page", "title": "P", "layout": layout, "items": [item] }])))
    };
    assert!(in_page("spatial", json!({ "type": "divider", "x": 0, "y": 3 })).is_empty());
    assert!(
      in_page("spatial", json!({ "type": "divider" }))[0]
        .1
        .starts_with("An item on a spatial page needs \"x\" and \"y\"")
    );
    assert_eq!(
      in_page("list", json!({ "type": "divider", "x": 0, "y": 3 }))
        .iter()
        .map(|(path, _)| path.as_str())
        .collect::<Vec<_>>(),
      ["additions[0].items[0].items[0].x", "additions[0].items[0].items[0].y"]
    );
    assert!(in_page("calendar", json!({ "type": "divider", "date": "2027-01-31" })).is_empty());
    assert_eq!(
      in_page("calendar", json!({ "type": "divider" }))[0].1,
      "An item on a calendar page needs \"date\": \"YYYY-MM-DD\"."
    );
    assert_eq!(
      in_page("calendar", json!({ "type": "divider", "x": 1, "y": 1, "date": "2027-01-01" }))[0].1,
      "A calendar page places items by \"date\", not by position."
    );
    assert_eq!(
      in_page("document", json!({ "type": "divider", "date": "2027-01-01" }))[0].1,
      "\"date\" is only for items on a calendar page."
    );
    assert_eq!(
      in_page("calendar", json!({ "type": "divider", "date": "2027-02-30" }))[0].1,
      "\"date\" is a day, as \"YYYY-MM-DD\"."
    );
    assert_eq!(
      in_page("calendar", json!({ "type": "divider", "date": "2027-02-03T10:00" }))[0].1,
      "\"date\" is a day, as \"YYYY-MM-DD\", with no time of day."
    );
    assert_eq!(
      in_page("calendar", json!({ "type": "divider", "date": "2027-02-03", "endDate": "2027-02-01" }))[0].1,
      "\"endDate\" is the last day, so it can't be before \"date\"."
    );
    assert!(
      in_page("calendar", json!({ "type": "divider", "date": "2027-02-03", "endDate": "2027-02-03" })).is_empty()
    );
    assert_eq!(
      one_problem(into_page(json!([{ "type": "divider", "endDate": "2027-02-03" }]))).0,
      "additions[0].items[0].endDate"
    );

    let attached = problems(
      json!({ "additions": [{ "at": { "attachTo": NOTE }, "items": [{ "type": "divider", "x": 0, "y": 0 }] }] }),
    );
    assert_eq!(attached[0].1, "Attachments belong to their holder. Omit position and size coordinates.");
    let in_composite =
      problems(into_page(json!([{ "type": "composite", "items": [{ "type": "divider", "x": 0, "y": 0 }] }])));
    assert_eq!(in_composite[0].1, "An item in a composite has no position: the composite stacks its items in order.");
    let row = problems(into_page(
      json!([{ "type": "table", "title": "T", "columns": [{ "name": "A" }], "items": [{ "type": "divider", "date": "2027-01-01" }] }]),
    ));
    assert_eq!(row[0].1, "\"date\" is only for items on a calendar page.");
  }

  #[test]
  fn notes_are_one_block() {
    let note = |text: &str, style: &str| {
      let found = problems(into_page(json!([{ "type": "note", "text": text, "style": style }])));
      assert!(found.len() <= 1, "{found:?}");
      found.into_iter().next().map(|(path, message)| {
        assert_eq!(path, "additions[0].items[0].text");
        message
      })
    };
    for fine in [
      "A **bold** and *italic* [link](https://e.com).",
      "#1 priority",
      "C# tips",
      "-5 degrees",
      "*not a list*",
      "line one\nline two",
      "a | b",
      "2026 was a year",
      "a > b",
      "->",
      "",
    ] {
      assert_eq!(note(fine, "paragraph"), None, "{fine}");
    }
    assert_eq!(
      note("## Kyoto", "paragraph").unwrap(),
      "A heading is a note with \"style\": \"heading2\" and its text without the #s."
    );
    assert_eq!(
      note("##### Small", "heading4").unwrap(),
      "A heading is a note with \"style\": \"heading4\" and its text without the #s."
    );
    assert!(note("# Trip\nWe leave Monday.", "paragraph").unwrap().starts_with("A note is one block:"));
    assert_eq!(
      note("- milk", "bullet").unwrap(),
      "A list item is a note with \"style\": \"bullet\" and its text without the marker."
    );
    assert!(note("Buy:\n* milk\n* eggs", "paragraph").unwrap().contains("\"style\": \"bullet\""));
    assert_eq!(
      note("> To be, or not to be", "paragraph").unwrap(),
      "A note has no quote style: give the quoted text without the >."
    );
    assert!(note("1. first", "paragraph").unwrap().contains("\"numbered\""));
    assert!(note("Steps\n2) second", "paragraph").unwrap().contains("\"numbered\""));
    assert!(note("```\nlet x = 1;\n```", "paragraph").unwrap().starts_with("Code is a note of its own"));
    assert!(
      note("| a | b |\n|---|---|\n| 1 | 2 |", "paragraph").unwrap().starts_with("A Markdown table can't be a note.")
    );
    assert_eq!(
      note("One.\n\nTwo.", "paragraph").unwrap(),
      "A note is one paragraph. Make each paragraph its own note."
    );
    assert_eq!(note("let x = 1;\n\n# a comment\n- 1", "code"), None, "code is taken as it is");
    assert_eq!(
      note("```rust\nlet x = 1;\n```", "code").unwrap(),
      "Leave out the ``` fences: a code note's text is the code itself."
    );
  }

  #[test]
  fn note_fields_have_their_ranges() {
    let note = |extra: Value| {
      let mut item = json!({ "type": "note", "text": "x" });
      item.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
      problems(into_page(json!([item]))).into_iter().map(|(_, message)| message).collect::<Vec<_>>()
    };
    assert!(note(json!({ "style": "numbered", "indent": 3 })).is_empty());
    assert_eq!(note(json!({ "style": "numbered", "indent": 4 })), ["\"indent\" is a level from 0 to 3."]);
    assert_eq!(
      note(json!({ "indent": 1 })),
      ["\"indent\" nests list items: it is only for bullet and numbered notes."]
    );
    assert_eq!(note(json!({ "url": "www.e.com" })), ["\"url\" is a web address starting https:// or http://."]);
    assert_eq!(
      note(json!({ "style": "quote" }))[0],
      "\"style\" can't be \"quote\". It is one of \"paragraph\", \"heading1\", \"heading2\", \"heading3\", \"heading4\", \"bullet\", \"numbered\", \"code\"."
    );
    assert_eq!(note(json!({ "text": 5 })), ["\"text\" is a string, not a number."]);
    assert!(note(json!({ "style": null, "url": null })).is_empty(), "null is left out");
  }

  #[test]
  fn composites_pages_tables_and_ratings_are_checked() {
    let one = |item: Value| one_problem(into_page(json!([item])));
    assert_eq!(
      one(json!({ "type": "composite", "items": [{ "type": "composite", "items": [{ "type": "divider" }] }] })),
      (
        "additions[0].items[0].items[0].type".to_owned(),
        "A composite can't hold a composite. Put these items in the outer composite, or use a page.".to_owned()
      )
    );
    assert_eq!(one(json!({ "type": "composite", "items": [] })).1, "A composite needs at least one item.");
    assert_eq!(one(json!({ "type": "page", "title": " ", "layout": "list" })).1, "\"title\" is empty.");
    assert_eq!(one(json!({ "type": "page", "title": "a\nb", "layout": "list" })).1, "A title is one line.");
    assert_eq!(
      one(json!({ "type": "page", "title": "P", "layout": "spatial", "sort": "title" })).1,
      "A spatial page has no sort: its items are placed by position."
    );
    assert_eq!(
      one(json!({ "type": "page", "title": "P", "layout": "document", "sort": "manual" })).0,
      "additions[0].items[0].sort"
    );
    assert_eq!(
      one(json!({ "type": "page", "title": "P", "layout": "list", "sort": "date" })).1,
      "\"sort\" can't be \"date\". It is \"manual\", \"title\", \"title_desc\" or \"type\"."
    );
    assert_eq!(
      one(json!({ "type": "page", "title": "P", "layout": "list", "sort": { "column": 1 } })).1,
      "Only a table, or a page with the table layout, sorts by a column."
    );
    assert_eq!(
      one(json!({ "type": "page", "title": "P", "layout": "list", "columns": [{ "name": "A" }] })).1,
      "\"columns\" is only for a table, or a page with the table layout."
    );
    let page = parse_call(&into_page(json!([{ "type": "page", "title": " P ", "layout": "table", "columns": [{ "name": "A" }, { "name": "B" }], "sort": { "column": "B" } }]))).unwrap();
    let SpecKind::Page(page) = &page.additions[0].items[0].kind else { panic!() };
    assert_eq!((page.title.as_str(), page.sort), ("P", Some(Sort::Column { index: 1, descending: false })));

    assert_eq!(one(json!({"type": "table", "title": "T"})).0, "additions[0].items[0].columns");
    assert_eq!(one(json!({"type": "table", "title": "T", "columns": []})).0, "additions[0].items[0].columns");
    let unnamed = problems(into_page(json!([{ "type": "table", "title": "T", "columns": [{ "title": "A" }] }])));
    assert!(unnamed.iter().any(|(path, _)| path.ends_with("columns[0].name")), "{unnamed:?}");
    assert!(unnamed.iter().any(|(path, _)| path.ends_with("columns[0].title")), "{unnamed:?}");
    assert_eq!(
      one(json!({ "type": "table", "title": "T", "columns": [{ "name": "A", "align": "justify" }] })).0,
      "additions[0].items[0].columns[0].align"
    );
    assert_eq!(
      one(json!({"type": "table", "title": "T", "columns": [{"name": "A"}, {"name": "B"}], "sort": {"column": "Due"}}))
        .0,
      "additions[0].items[0].sort.column"
    );
    assert_eq!(
      one(json!({ "type": "table", "title": "T", "columns": [{ "name": "A" }], "sort": { "column": 2 } })).0,
      "additions[0].items[0].sort.column"
    );
    assert_eq!(one(json!({ "type": "table", "title": "T", "columns": [{ "name": "A" }], "sort": { "column": "a", "order": "desc" } })).1, "A column sort has no property \"order\". Its properties are \"column\", \"descending\".");
    let table = parse_call(&into_page(
      json!([{ "type": "table", "title": "T", "columns": [{ "name": "Name" }], "sort": { "column": "name" } }]),
    ))
    .unwrap();
    let SpecKind::Table(table) = &table.additions[0].items[0].kind else { panic!() };
    assert_eq!(table.sort, Some(Sort::Column { index: 0, descending: false }), "a name matches regardless of case");

    assert_eq!(one(json!({ "type": "rating", "value": 2.5 })).1, "\"value\" is a whole number.");
    assert_eq!(one(json!({ "type": "rating", "value": 3, "display": "hearts" })).0, "additions[0].items[0].display");
    assert_eq!(one(json!({ "type": "link" })).1, "A link needs \"target\".");
  }

  #[test]
  fn attachments_use_named_fields_and_reject_null_cells() {
    let one = |arguments: Value| one_problem(arguments);
    assert_eq!(
      one(into_page(json!([{ "type": "rating", "value": 1, "attachments": [{ "type": "divider" }] }]))),
      (
        "additions[0].items[0].attachments".to_owned(),
        "A rating can't have attachments. Of the items you can create, notes, pages, tables and text items can."
          .to_owned()
      )
    );
    assert_eq!(
      one(into_page(json!([{ "type": "note", "text": "", "attachments": {} }]))).1,
      "\"attachments\" must be a list, not an object."
    );
    let row =
      json!({"type": "note", "text": "Inn", "attachments": [{"type": "rating", "field": "Rating", "value": 3}]});
    let table =
      json!({"type": "table", "title": "T", "columns": [{"name": "Name"}, {"name": "Rating"}], "items": [row.clone()]});
    assert!(problems(into_page(json!([table]))).is_empty());
    assert!(problems(into_page(json!([row]))).is_empty());
    let invalid = json!({"type": "note", "text": "Inn", "attachments": [null]});
    assert_eq!(one(into_page(json!([invalid]))).0, "additions[0].items[0].attachments[0]");
    let nested = parse_call(&into_page(json!([{ "type": "note", "text": "a", "attachments": [{ "type": "page", "title": "P", "layout": "grid", "attachments": [{ "type": "note", "text": "b" }] }] }]))).unwrap();
    assert_eq!(nested.additions[0].items[0].attachments.len(), 1, "an attachment can have attachments");
  }

  #[test]
  fn depth_and_count_are_limited() {
    let mut item = json!({ "type": "note", "text": "deep" });
    for _ in 0..MAX_DEPTH {
      item = json!({ "type": "page", "title": "P", "layout": "list", "items": [item] });
    }
    let found = parse_call(&into_page(json!([item]))).unwrap_err();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].code, ProblemCode::Limit);
    assert_eq!(found[0].path, format!("additions[0].items[0]{}", ".items[0]".repeat(MAX_DEPTH)));

    let notes =
      (0..MAX_CREATED_ITEMS + 2).map(|index| json!({ "type": "note", "text": format!("{index}") })).collect::<Vec<_>>();
    let found = parse_call(&into_page(Value::Array(notes))).unwrap_err();
    assert_eq!(found.len(), 1, "said once");
    assert_eq!((found[0].code, found[0].path.as_str()), (ProblemCode::Limit, "additions[0].items[500]"));
    let notes = (0..MAX_CREATED_ITEMS).map(|_| json!({ "type": "divider" })).collect::<Vec<_>>();
    assert!(parse_call(&into_page(Value::Array(notes))).is_ok());
  }

  #[test]
  fn sorts_are_stored_as_the_sort_control_stores_them() {
    use infusdk::item::sort_order::{SortKey, SortOrder};
    assert_eq!(Sort::Manual.order_children_by(), "");
    assert!(SortOrder::parse(&Sort::Manual.order_children_by()).is_none(), "manual order is no sort");
    for (sort, key, col, descending) in [
      (Sort::Title { descending: false }, SortKey::Value, 0, false),
      (Sort::Title { descending: true }, SortKey::Value, 0, true),
      (Sort::Type, SortKey::Type, 0, false),
      (Sort::Column { index: 0, descending: true }, SortKey::Value, 0, true),
      (Sort::Column { index: 2, descending: false }, SortKey::Value, 2, false),
    ] {
      let order = SortOrder::parse(&sort.order_children_by()).unwrap();
      assert_eq!((order.key, order.col, order.descending), (key, col, descending), "{sort:?}");
    }
  }

  #[test]
  fn toolbar_options_vertical_dividers_and_pins_are_read() {
    let call = parse_call(&into_page(json!([
      { "type": "note", "text": "Total", "align": "right", "border": false, "icon": "🧾", "x": 1, "y": 1, "h": 3 },
      { "type": "page", "title": "Board", "layout": "grid", "gridColumns": 4, "color": 2, "items": [
        { "type": "divider", "pinned": null }] },
      { "type": "composite", "title": "Card", "showTitle": true, "items": [{ "type": "note", "text": "x" }] },
      { "type": "divider", "direction": "vertical", "x": 1, "y": 1, "h": 6 },
      { "type": "note", "text": "On top", "pinned": "top" }
    ])))
    .unwrap();
    let items = &call.additions[0].items;
    let names = |spec: &Spec| spec.settings.iter().map(|(setting, _)| setting.name).collect::<Vec<_>>();
    assert_eq!(names(&items[0]), ["align", "border", "icon"]);
    assert_eq!(items[0].h, Some(3.0));
    assert_eq!(items[1].setting("gridColumns"), Some(&SettingValue::Number(4.0)));
    let SpecKind::Composite { title, .. } = &items[2].kind else { panic!() };
    assert_eq!(title.as_deref(), Some("Card"));
    assert!(items[3].vertical());
    assert_eq!(items[4].pinned, Some(Some(PinnedTo::Top)));

    let found = problems(into_page(json!([
      { "type": "divider", "direction": "vertical", "x": 1, "y": 1, "w": 6 },
      { "type": "divider", "x": 1, "y": 1, "h": 6 },
      { "type": "page", "title": "Doc", "layout": "document", "items": [{ "type": "divider", "direction": "vertical" }] },
      { "type": "page", "title": "Canvas", "layout": "spatial", "items": [{ "type": "note", "text": "x", "x": 1, "y": 1, "pinned": "top" }] },
      { "type": "page", "title": "List", "layout": "list", "docWidth": 40 }
    ])));
    let paths = found.iter().map(|(path, _)| path.as_str()).collect::<Vec<_>>();
    assert_eq!(
      paths,
      [
        "additions[0].items[0].w",
        "additions[0].items[1].h",
        "additions[0].items[2].items[0].direction",
        "additions[0].items[3].items[0].pinned",
        "additions[0].items[4].docWidth"
      ],
      "{found:?}"
    );
    assert!(found[0].1.contains("length is \"h\""), "{found:?}");
    assert!(found[4].1.contains("the document layout; this page has the list layout"), "{found:?}");
  }

  #[test]
  fn text_items_are_files_named_by_their_extension() {
    let text = |title: &str, text: &str| into_page(json!([{ "type": "text", "title": title, "text": text }]));
    for (title, mime_type) in
      [("Report.md", "text/markdown"), ("a.MARKDOWN", "text/markdown"), ("notes.txt", "text/plain")]
    {
      let call = parse_call(&text(title, "x")).unwrap_or_else(|problems| panic!("{problems:?}"));
      let SpecKind::Text(spec) = &call.additions[0].items[0].kind else { panic!() };
      assert_eq!((spec.title.as_str(), spec.mime_type), (title, mime_type));
    }
    for title in ["Report", "data.csv", "page.html"] {
      assert_eq!(
        one_problem(text(title, "x")),
        (
          "additions[0].items[0].title".to_owned(),
          "A text item's title is its file name: end it in .md for Markdown, or .txt for plain text.".to_owned()
        )
      );
    }
    let SpecKind::Text(_) = &parse_call(&text("e.md", "")).unwrap().additions[0].items[0].kind else { panic!() };
    assert_eq!(one_problem(into_page(json!([{ "type": "text", "title": "a.md" }]))).0, "additions[0].items[0].text");
  }

  #[test]
  fn add_rejects_downloads_at_any_depth_and_keeps_note_links_local() {
    for kind in ["text", "file"] {
      let old = json!({"type":kind, "title":"a.md", "fromUrl":"https://example.org/a"});
      for item in [old.clone(), json!({"type":"note","text":"row","attachments":[old]})] {
        let (path, message) = one_problem(into_page(json!([item])));
        assert!(path.ends_with(".fromUrl"));
        assert!(message.contains("infumap_import") && message.contains("start a new chat"));
      }
    }
    let local = into_page(json!([
      {"type":"note","text":"Link","url":"https://example.org"},
      {"type":"text","title":"a.md","text":"My text"}
    ]));
    assert!(parse_call(&local).unwrap().downloads().is_empty());
  }

  #[test]
  fn import_validates_documents_at_their_original_paths() {
    let call = |item: Value| json!({"at":{"into":"infumap://0123456789abcdef0123456789abcdef"}, "items":[item]});
    let doc = json!({"url":"https://example.org/a","format":"markdown","title":"a.md"});
    let parsed = parse_import(&call(doc.clone())).unwrap();
    assert_eq!(parsed.downloads().len(), 1);
    assert_eq!(parsed.downloads()[0].path, "items[0]");
    for (key, value) in [
      ("url", "ftp://example.org/x"),
      ("url", "https://"),
      ("url", "example.org"),
      ("format", "unknown"),
      ("title", "a.pdf"),
      ("text", "inline"),
      ("type", "note"),
    ] {
      let mut item = doc.clone();
      item[key] = json!(value);
      let problems = parse_import(&call(item)).unwrap_err();
      assert_eq!(problems[0].path, format!("items[0].{key}"), "{problems:?}");
    }
    let mut pdf = doc;
    pdf["format"] = json!("pdf");
    assert_eq!(parse_import(&call(pdf)).unwrap_err()[0].path, "items[0].title");
    assert!(parse_import(&into_page(json!([{"type":"note","text":"local"}]))).is_err());
  }

  #[test]
  fn text_is_limited_per_item_and_per_call() {
    let big = "a".repeat(MAX_TEXT_BYTES + 1);
    let found = parse_call(&into_page(json!([{ "type": "text", "title": "a.md", "text": big }]))).unwrap_err();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].code, ProblemCode::Limit);
    assert_eq!(
      found[0].message,
      "A text item can hold at most 256 KiB; this is 257 KiB. Split it over several text items."
    );

    // Nine items of 256 KiB are over 2 MiB: the item that goes over is named, once.
    let full = "a".repeat(MAX_TEXT_BYTES);
    let items = (0..9).map(|_| json!({ "type": "text", "title": "a.md", "text": full })).collect::<Vec<_>>();
    let found = parse_call(&into_page(json!(items))).unwrap_err();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].path, "additions[0].items[8].text");
    assert_eq!(found[0].message, "A call can add at most 2 MiB of text. Add the rest in a later call.");
  }

  #[test]
  fn text_items_take_attachments_and_are_found_at_any_depth() {
    let call = parse_call(&into_page(json!([
      { "type": "text", "title": "a.md", "text": "a", "icon": "📄",
        "attachments": [{ "type": "text", "title": "b.txt", "text": "b" }] },
      { "type": "page", "title": "P", "layout": "document", "items": [
        { "type": "composite", "items": [{ "type": "text", "title": "c.md", "text": "c" }] }] },
      { "type": "table", "title": "T", "columns": [{ "name": "File" }, { "name": "Note" }], "items": [
        { "type": "text", "title": "d.md", "text": "d", "attachments": [{ "type": "note", "text": "n" }] }] },
    ])))
    .unwrap_or_else(|problems| panic!("{problems:?}"));
    let texts = call.texts().iter().map(|text| text.text.as_str()).collect::<Vec<_>>();
    assert_eq!(texts, ["a", "b", "c", "d"]);
    let first = &call.additions[0].items[0];
    assert!(matches!(first.setting("icon"), Some(SettingValue::Icon(_))));
  }
}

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

//! An `infumap_add` call read into specs, with every check that needs no database: required fields, value ranges,
//! fields that don't apply where an item is placed (when that is known from the call itself), block Markdown in
//! notes, composites in composites, attachments only on items that hold them, nesting depth and the item limit.
//!
//! The JSON is read by hand rather than with serde's derive. Serde stops at the first problem and reports it without
//! the field's path; a model fixes a call best when it is told every problem at once, each at its path, in words that
//! say what to do instead.

use infusdk::item::{ArrangeAlgorithm, NoteFlags, RatingType, TableColumnAlign};
use infusdk::util::uid::Uid;
use serde_json::{Map, Value};
use time::{Date, Month};

use super::super::item_id_argument;

/// The most items one call may create, attachments and items nested in created pages included.
pub const MAX_CREATED_ITEMS: usize = 500;
/// How deeply specs may nest: an item in a page in a table row is three deep.
pub const MAX_DEPTH: usize = 8;
const MAX_POSITION_BL: f64 = 1000.0;
const MAX_SIZE_BL: f64 = 200.0;
const MAX_ATTACHMENT_INDEX: i64 = 1000;
/// A note's indent level, as the client's NOTE_INDENT_MAX_LEVEL.
const MAX_INDENT: i64 = 3;
const INDENT_SHIFT: i64 = 13;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProblemCode {
  InvalidInput,
  Limit,
  NotFound,
  OutsideScope,
  OccupiedCell,
  AmbiguousAnchor,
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

#[derive(Debug)]
pub struct AddCall {
  pub additions: Vec<Addition>,
}

#[derive(Debug)]
pub struct Addition {
  pub path: String,
  pub at: Destination,
  pub items: Vec<Spec>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Destination {
  Into { container: Uid, place: Place },
  AttachTo { item: Uid, index: Option<usize> },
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
  pub path: String,
  pub kind: SpecKind,
  /// In blocks, on a spatial page.
  pub x: Option<f64>,
  pub y: Option<f64>,
  pub w: Option<f64>,
  /// On a calendar page. `end_date` is inclusive and not before `date`.
  pub date: Option<Date>,
  pub end_date: Option<Date>,
  /// In slot order. None is an empty slot, a table row's empty cell.
  pub attachments: Vec<Option<Spec>>,
}

#[derive(Debug)]
pub enum SpecKind {
  Note(NoteSpec),
  Page(PageSpec),
  Composite { items: Vec<Spec> },
  Table(TableSpec),
  Rating { value: i64, display: RatingType },
  Link { target: Uid },
  Divider,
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
    let indent = NoteFlags::from_bits_truncate(self.indent << INDENT_SHIFT);
    self.style.flags() | indent
  }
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

  fn is_list(self) -> bool {
    matches!(self, NoteStyle::Bullet | NoteStyle::Numbered)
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
  /// In blocks, on a spatial page.
  pub h: Option<f64>,
  pub sort: Option<Sort>,
}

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

/// Reads a call's arguments. Every problem is reported, each at its path; with any, nothing is to be added.
pub fn parse_call(arguments: &Value) -> Result<AddCall, Vec<Problem>> {
  let mut reader = Reader::default();
  let call = reader.call(arguments);
  match call {
    Some(call) if reader.problems.is_empty() => Ok(call),
    _ => Err(reader.problems),
  }
}

/// What holds an item, as far as the call says. Items added `into` an existing container are placed by it, which only
/// the database knows, so their placement fields are checked later.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Parent {
  Destination,
  Spatial,
  Calendar,
  /// A document, list, grid, catalog or justified page: placed in order.
  Ordered,
  Composite,
  TableRows,
  Attachment,
}

impl Parent {
  fn of_layout(layout: ArrangeAlgorithm) -> Parent {
    match layout {
      ArrangeAlgorithm::SpatialStretch => Parent::Spatial,
      ArrangeAlgorithm::Calendar => Parent::Calendar,
      ArrangeAlgorithm::Table => Parent::TableRows,
      _ => Parent::Ordered,
    }
  }

  /// Why x, y, w and h don't apply here.
  fn no_position(self) -> &'static str {
    match self {
      Parent::Attachment => "An attachment has no position: its place is its slot among the item's attachments.",
      Parent::Composite => "An item in a composite has no position: the composite stacks its items in order.",
      Parent::TableRows => "A table row has no position: rows show in the table's order.",
      Parent::Calendar => "A calendar page places items by \"date\", not by position.",
      _ => "x, y, w and h are only for items on a spatial page; this page shows its items in order.",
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
];

const LAYOUTS: &[(&str, ArrangeAlgorithm)] = &[
  ("spatial", ArrangeAlgorithm::SpatialStretch),
  ("document", ArrangeAlgorithm::Document),
  ("list", ArrangeAlgorithm::List),
  ("grid", ArrangeAlgorithm::Grid),
  ("catalog", ArrangeAlgorithm::Catalog),
  ("justified", ArrangeAlgorithm::Justified),
  ("calendar", ArrangeAlgorithm::Calendar),
  ("table", ArrangeAlgorithm::Table),
];

const STYLES: &[(&str, NoteStyle)] = &[
  ("paragraph", NoteStyle::Paragraph),
  ("heading1", NoteStyle::Heading1),
  ("heading2", NoteStyle::Heading2),
  ("heading3", NoteStyle::Heading3),
  ("heading4", NoteStyle::Heading4),
  ("bullet", NoteStyle::Bullet),
  ("numbered", NoteStyle::Numbered),
  ("code", NoteStyle::Code),
];

const RATING_DISPLAYS: &[(&str, RatingType)] = &[
  ("stars", RatingType::Star),
  ("number", RatingType::Number),
  ("horizontal_bar", RatingType::HorizontalBar),
  ("vertical_bar", RatingType::VerticalBar),
];

const ALIGNS: &[(&str, Option<TableColumnAlign>)] =
  &[("left", None), ("center", Some(TableColumnAlign::Center)), ("right", Some(TableColumnAlign::Right))];

#[derive(Default)]
struct Reader {
  problems: Vec<Problem>,
  created: usize,
}

impl Reader {
  fn problem(&mut self, path: &str, message: impl Into<String>) {
    self.problems.push(Problem { code: ProblemCode::InvalidInput, path: path.to_owned(), message: message.into() });
  }

  fn limit(&mut self, path: &str, message: impl Into<String>) {
    self.problems.push(Problem { code: ProblemCode::Limit, path: path.to_owned(), message: message.into() });
  }

  fn call(&mut self, arguments: &Value) -> Option<AddCall> {
    let mut fields = Fields::of(arguments, "", "The call", self)?;
    let additions = fields.array("additions", true, self);
    fields.finish(self);
    let additions = additions?;
    if additions.is_empty() {
      self.problem("additions", "\"additions\" is empty; give at least one addition: {\"at\": …, \"items\": […]}.");
    }
    let additions = additions
      .iter()
      .enumerate()
      .filter_map(|(index, addition)| self.addition(addition, &format!("additions[{index}]")))
      .collect::<Vec<_>>();
    Some(AddCall { additions })
  }

  fn addition(&mut self, value: &Value, path: &str) -> Option<Addition> {
    let mut fields = Fields::of(value, path, "An addition", self)?;
    let at = fields.value("at").map(|at| (at, fields.path("at")));
    let items = fields.array("items", true, self);
    fields.finish(self);
    let at = match at {
      Some((at, at_path)) => self.destination(at, &at_path),
      None => {
        self.problem(
          &fields.path("at"),
          "An addition needs \"at\", its destination: {\"into\": …} or {\"attachTo\": …}.",
        );
        None
      }
    };
    let parent = match at {
      Some(Destination::AttachTo { .. }) => Parent::Attachment,
      _ => Parent::Destination,
    };
    let items = items?;
    if items.is_empty() {
      self.problem(&fields.path("items"), "\"items\" is empty; give the items to add.");
    }
    let items = self.specs(items, &fields.path("items"), parent, 1);
    Some(Addition { path: path.to_owned(), at: at?, items })
  }

  fn destination(&mut self, value: &Value, path: &str) -> Option<Destination> {
    let mut fields = Fields::of(value, path, "A destination", self)?;
    let into = fields.link("into", false, self);
    let attach_to = fields.link("attachTo", false, self);
    let position = fields.choice("position", &[("start", Place::Start), ("end", Place::End)], false, self);
    let after = fields.link("after", false, self);
    let before = fields.link("before", false, self);
    let index = fields.integer("index", false, self);
    fields.finish(self);
    let given = |name: &str| fields.has(name);
    match (given("into"), given("attachTo")) {
      (true, true) => {
        self.problem(
          path,
          "A destination is either \"into\" a page, table or composite, or \"attachTo\" an item; not both.",
        );
        None
      }
      (false, false) => {
        self.problem(
          path,
          "A destination needs \"into\" (a page, table or composite) or \"attachTo\" (an item to attach to).",
        );
        None
      }
      (true, false) => {
        if given("index") {
          self.problem(
            &fields.path("index"),
            "\"index\" goes with \"attachTo\". With \"into\", use \"position\", \"after\" or \"before\".",
          );
        }
        let places = ["position", "after", "before"].into_iter().filter(|name| given(name)).count();
        if places > 1 {
          self.problem(path, "Give at most one of \"position\", \"after\" and \"before\".");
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
      (false, true) => {
        for name in ["position", "after", "before"].into_iter().filter(|name| given(name)) {
          self.problem(
            &fields.path(name),
            format!("\"{name}\" goes with \"into\". With \"attachTo\", \"index\" picks the attachment slot."),
          );
        }
        let index = match index {
          Some(index) if !(0..=MAX_ATTACHMENT_INDEX).contains(&index) => {
            self.problem(&fields.path("index"), "\"index\" counts attachment slots from 0.");
            None
          }
          index => Some(index.map(|index| index as usize)),
        };
        Some(Destination::AttachTo { item: attach_to?, index: index? })
      }
    }
  }

  fn specs(&mut self, values: &[Value], path: &str, parent: Parent, depth: usize) -> Vec<Spec> {
    let mut specs = Vec::new();
    for (index, value) in values.iter().enumerate() {
      let path = format!("{path}[{index}]");
      if value.is_null() {
        self.problem(&path, "null isn't an item. Only a table row's \"attachments\" can hold null, for an empty cell.");
        continue;
      }
      specs.extend(self.spec(value, &path, parent, depth));
    }
    specs
  }

  fn spec(&mut self, value: &Value, path: &str, parent: Parent, depth: usize) -> Option<Spec> {
    if depth > MAX_DEPTH {
      self.limit(path, format!("Items can nest at most {MAX_DEPTH} deep. Add deeper items in a later call."));
      return None;
    }
    let mut fields = Fields::of(value, path, "An item", self)?;
    let type_name = fields.choice("type", TYPES, true, self)?;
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
    let h = if type_name == "a table" { fields.number("h", self) } else { None };
    let date = fields.date("date", self);
    let end_date = fields.date("endDate", self);
    self.check_placement(&fields, parent, x, y, w, h, date, end_date);

    let kind = match type_name {
      "a note" => self.note(&mut fields),
      "a page" => self.page(&mut fields, depth),
      "a composite" => {
        if parent == Parent::Composite {
          self.problem(
            &fields.path("type"),
            "A composite can't hold a composite. Put these items in the outer composite, or use a page.",
          );
        }
        let items = fields.array("items", true, self);
        if items.is_some_and(|items| items.is_empty()) {
          self.problem(&fields.path("items"), "A composite needs at least one item.");
        }
        let items = items.map(|items| self.specs(items, &fields.path("items"), Parent::Composite, depth + 1));
        items.map(|items| SpecKind::Composite { items })
      }
      "a table" => self.table(&mut fields, h, depth),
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
      _ => Some(SpecKind::Divider),
    };

    let attachments = match fields.value("attachments") {
      None => Vec::new(),
      Some(_) if !matches!(type_name, "a note" | "a page" | "a table") => {
        self.problem(
          &fields.path("attachments"),
          format!(
            "{} can't have attachments. Of the items you can create, notes, pages and tables can.",
            capitalized(type_name)
          ),
        );
        Vec::new()
      }
      Some(Value::Array(values)) => self.attachments(values, &fields.path("attachments"), parent, depth),
      Some(value) => {
        self.problem(&fields.path("attachments"), format!("\"attachments\" must be a list, not {}.", describe(value)));
        Vec::new()
      }
    };
    fields.finish(self);
    Some(Spec { path: path.to_owned(), kind: kind?, x, y, w, date, end_date, attachments })
  }

  /// A null leaves a slot empty, which only a table row has: there a slot is a column. Rows added to an existing
  /// container may be in a table too; that is checked once the container is known.
  fn attachments(&mut self, values: &[Value], path: &str, parent: Parent, depth: usize) -> Vec<Option<Spec>> {
    let mut attachments = Vec::new();
    for (index, value) in values.iter().enumerate() {
      let path = format!("{path}[{index}]");
      if value.is_null() {
        if !matches!(parent, Parent::TableRows | Parent::Destination) {
          self.problem(&path, "null leaves a table cell empty, so only a table row's attachments can hold it.");
        }
        attachments.push(None);
      } else if let Some(spec) = self.spec(value, &path, Parent::Attachment, depth + 1) {
        attachments.push(Some(spec));
      }
    }
    attachments
  }

  #[allow(clippy::too_many_arguments)]
  fn check_placement(
    &mut self,
    fields: &Fields,
    parent: Parent,
    x: Option<f64>,
    y: Option<f64>,
    w: Option<f64>,
    h: Option<f64>,
    date: Option<Date>,
    end_date: Option<Date>,
  ) {
    let positioned = matches!(parent, Parent::Spatial | Parent::Destination);
    for (name, value, range) in [
      ("x", x, 0.0..=MAX_POSITION_BL),
      ("y", y, 0.0..=MAX_POSITION_BL),
      ("w", w, 1.0..=MAX_SIZE_BL),
      ("h", h, 1.0..=MAX_SIZE_BL),
    ] {
      let Some(value) = value else { continue };
      if !positioned {
        self.problem(&fields.path(name), parent.no_position());
      } else if !range.contains(&value) {
        self
          .problem(&fields.path(name), format!("\"{name}\" is in blocks, from {} to {}.", range.start(), range.end()));
      }
    }
    // Whether a field was given, valid or not: a wrong value is reported on its own.
    let (has_x, has_y) = (fields.has("x"), fields.has("y"));
    match parent {
      Parent::Spatial if !has_x || !has_y => self.problem(
        &fields.path,
        "An item on a spatial page needs \"x\" and \"y\": where its top left goes, in blocks from the page's top left.",
      ),
      Parent::Destination if has_x != has_y => {
        self.problem(&fields.path, "\"x\" and \"y\" go together.");
      }
      Parent::Destination if (fields.has("w") || h.is_some()) && !has_x && !has_y => {
        self.problem(&fields.path, "\"w\" and \"h\" go with \"x\" and \"y\", on a spatial page.");
      }
      _ => {}
    }

    let dated = matches!(parent, Parent::Calendar | Parent::Destination);
    if !dated {
      for name in ["date", "endDate"].into_iter().filter(|name| fields.has(name)) {
        self.problem(&fields.path(name), format!("\"{name}\" is only for items on a calendar page."));
      }
    }
    if parent == Parent::Calendar && date.is_none() && !fields.has("date") {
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
    let text = fields.string("text", true, self);
    let style = fields.choice("style", STYLES, false, self).unwrap_or(NoteStyle::Paragraph);
    let indent = fields.integer("indent", false, self).unwrap_or(0);
    let url = fields.string("url", false, self);
    if !(0..=MAX_INDENT).contains(&indent) {
      self.problem(&fields.path("indent"), format!("\"indent\" is a level from 0 to {MAX_INDENT}."));
    } else if indent > 0 && !style.is_list() {
      self.problem(&fields.path("indent"), "\"indent\" nests list items: it is only for bullet and numbered notes.");
    }
    if let Some(url) = &url
      && !(url.starts_with("https://") || url.starts_with("http://"))
    {
      self.problem(&fields.path("url"), "\"url\" is a web address starting https:// or http://.");
    }
    let text = text?;
    if let Some(message) = block_markdown(&text, style) {
      self.problem(&fields.path("text"), message);
    }
    Some(SpecKind::Note(NoteSpec { text, style, indent: indent.clamp(0, MAX_INDENT), url }))
  }

  fn page(&mut self, fields: &mut Fields, depth: usize) -> Option<SpecKind> {
    let title = self.title(fields);
    let layout = fields.choice("layout", LAYOUTS, true, self);
    let columns = match fields.value("columns") {
      None => None,
      Some(_) if layout.is_some_and(|layout| layout != ArrangeAlgorithm::Table) => {
        self.problem(&fields.path("columns"), "\"columns\" is only for a table, or a page with the table layout.");
        None
      }
      Some(_) => self.columns(fields, false),
    };
    let sort = match (fields.value("sort"), layout) {
      (Some(_), Some(layout)) => match layout_without_sort(layout) {
        Some(reason) => {
          self.problem(&fields.path("sort"), reason);
          None
        }
        None => self.sort(fields, columns.as_deref().unwrap_or(&[])),
      },
      _ => None,
    };
    let items = match (fields.array("items", false, self), layout) {
      (Some(items), Some(layout)) => self.specs(items, &fields.path("items"), Parent::of_layout(layout), depth + 1),
      _ => Vec::new(),
    };
    Some(SpecKind::Page(PageSpec { title: title?, layout: layout?, items, sort, columns }))
  }

  fn table(&mut self, fields: &mut Fields, h: Option<f64>, depth: usize) -> Option<SpecKind> {
    let title = self.title(fields);
    let columns = match fields.value("columns") {
      Some(_) => self.columns(fields, true),
      None => {
        self.problem(&fields.path("columns"), "A table needs \"columns\": [{\"name\": …}, …], its first column first.");
        None
      }
    };
    // A sort by a column is checked against the columns, so not when they are wrong.
    let sort = match (fields.value("sort"), &columns) {
      (Some(_), Some(columns)) => self.sort(fields, columns),
      _ => None,
    };
    let items = match fields.array("items", false, self) {
      Some(items) => self.specs(items, &fields.path("items"), Parent::TableRows, depth + 1),
      None => Vec::new(),
    };
    Some(SpecKind::Table(TableSpec { title: title?, columns: columns?, items, h, sort }))
  }

  fn title(&mut self, fields: &mut Fields) -> Option<String> {
    let title = fields.string("title", true, self)?;
    if title.trim().is_empty() {
      self.problem(&fields.path("title"), "\"title\" is empty.");
      return None;
    }
    if title.contains('\n') {
      self.problem(&fields.path("title"), "A title is one line.");
      return None;
    }
    Some(title.trim().to_owned())
  }

  fn columns(&mut self, fields: &mut Fields, required: bool) -> Option<Vec<ColumnSpec>> {
    let path = fields.path("columns");
    let values = fields.array("columns", required, self)?;
    if values.is_empty() {
      self.problem(&path, "\"columns\" needs at least one column.");
      return None;
    }
    let mut columns = Vec::new();
    let mut complete = true;
    for (index, value) in values.iter().enumerate() {
      let Some(mut column) = Fields::of(value, &format!("{path}[{index}]"), "A column", self) else {
        complete = false;
        continue;
      };
      let name = column.string("name", true, self);
      let align = column.choice("align", ALIGNS, false, self).flatten();
      let w = column.number("w", self);
      if let Some(w) = w
        && !(1.0..=MAX_SIZE_BL).contains(&w)
      {
        self.problem(&column.path("w"), format!("A column's \"w\" is in blocks, from 1 to {MAX_SIZE_BL}."));
      }
      if name.as_ref().is_some_and(|name| name.contains('\n')) {
        self.problem(&column.path("name"), "A column's name is one line.");
      }
      column.finish(self);
      match name {
        Some(name) => columns.push(ColumnSpec { name: name.trim().to_owned(), align, w }),
        None => complete = false,
      }
    }
    complete.then_some(columns)
  }

  /// The sort control's choices. A column is named, or numbered from 1 as reads number unnamed columns.
  fn sort(&mut self, fields: &mut Fields, columns: &[ColumnSpec]) -> Option<Sort> {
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
          self.problem(&path, format!("\"sort\" can't be \"{other}\". It is {choices}{column}."));
          None
        }
      },
      Value::Object(_) => {
        let mut sort = Fields::of(value, &path, "A column sort", self)?;
        let column = sort.value("column");
        let descending = sort.boolean("descending", self).unwrap_or(false);
        sort.finish(self);
        if columns.is_empty() {
          self.problem(&path, "Only a table, or a page with the table layout, sorts by a column.");
          return None;
        }
        let index = match column {
          Some(Value::String(name)) => columns
            .iter()
            .position(|column| column.name == *name)
            .or_else(|| columns.iter().position(|column| column.name.eq_ignore_ascii_case(name))),
          Some(Value::Number(number)) => number
            .as_u64()
            .filter(|number| (1..=columns.len() as u64).contains(number))
            .map(|number| number as usize - 1),
          _ => {
            self.problem(&format!("{path}.column"), "\"column\" is a column's name, or its number counted from 1.");
            return None;
          }
        };
        match index {
          Some(index) => Some(Sort::Column { index, descending }),
          None => {
            self.problem(
              &format!("{path}.column"),
              format!(
                "There is no such column. The columns are {}.",
                columns
                  .iter()
                  .enumerate()
                  .map(|(index, column)| if column.name.is_empty() {
                    format!("{}", index + 1)
                  } else {
                    format!("\"{}\"", column.name)
                  })
                  .collect::<Vec<_>>()
                  .join(", ")
              ),
            );
            None
          }
        }
      }
      other => {
        self.problem(&path, format!("\"sort\" is {choices}, not {}.", describe(other)));
        None
      }
    }
  }
}

/// Why a layout takes no sort, or None when it offers the sort control.
fn layout_without_sort(layout: ArrangeAlgorithm) -> Option<&'static str> {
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
fn block_markdown(text: &str, style: NoteStyle) -> Option<String> {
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

fn describe(value: &Value) -> &'static str {
  match value {
    Value::Null => "null",
    Value::Bool(_) => "true or false",
    Value::Number(_) => "a number",
    Value::String(_) => "a string",
    Value::Array(_) => "a list",
    Value::Object(_) => "an object",
  }
}

fn capitalized(text: &str) -> String {
  let mut chars = text.chars();
  chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// An object's fields, read one by one. Each field read is recorded, so `finish` can name the ones left over.
struct Fields<'v> {
  map: &'v Map<String, Value>,
  path: String,
  /// What the object is, for messages: "a note", "A destination".
  kind: &'static str,
  known: Vec<&'static str>,
}

impl<'v> Fields<'v> {
  fn of(value: &'v Value, path: &str, kind: &'static str, reader: &mut Reader) -> Option<Fields<'v>> {
    match value {
      Value::Object(map) => Some(Fields { map, path: path.to_owned(), kind, known: Vec::new() }),
      other if path.is_empty() => {
        reader.problem(path, format!("The arguments are an object, {{\"additions\": […]}}, not {}.", describe(other)));
        None
      }
      other => {
        reader.problem(path, format!("{kind} is an object; {path} is {}.", describe(other)));
        None
      }
    }
  }

  fn path(&self, name: &str) -> String {
    if self.path.is_empty() { name.to_owned() } else { format!("{}.{name}", self.path) }
  }

  /// A field's value. A null is taken as left out, as models often send one for an optional field.
  fn value(&mut self, name: &'static str) -> Option<&'v Value> {
    if !self.known.contains(&name) {
      self.known.push(name);
    }
    self.map.get(name).filter(|value| !value.is_null())
  }

  fn has(&self, name: &str) -> bool {
    self.map.get(name).is_some_and(|value| !value.is_null())
  }

  fn missing(&self, name: &str, reader: &mut Reader) {
    reader.problem(&self.path(name), format!("{} needs \"{name}\".", capitalized(self.kind)));
  }

  fn string(&mut self, name: &'static str, required: bool, reader: &mut Reader) -> Option<String> {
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
  fn number(&mut self, name: &'static str, reader: &mut Reader) -> Option<f64> {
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

  fn integer(&mut self, name: &'static str, required: bool, reader: &mut Reader) -> Option<i64> {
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

  fn boolean(&mut self, name: &'static str, reader: &mut Reader) -> Option<bool> {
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

  fn choice<T: Clone>(
    &mut self,
    name: &'static str,
    choices: &[(&str, T)],
    required: bool,
    reader: &mut Reader,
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
  fn link(&mut self, name: &'static str, required: bool, reader: &mut Reader) -> Option<Uid> {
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

  fn array(&mut self, name: &'static str, required: bool, reader: &mut Reader) -> Option<&'v Vec<Value>> {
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
  fn date(&mut self, name: &'static str, reader: &mut Reader) -> Option<Date> {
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
  fn finish(&self, reader: &mut Reader) {
    let normalize = |name: &str| name.chars().filter(|ch| *ch != '_' && *ch != '-').collect::<String>().to_lowercase();
    for name in self.map.keys().filter(|name| !self.known.contains(&name.as_str())) {
      let near = self.known.iter().find(|known| normalize(known) == normalize(name));
      let message = match near {
        Some(known) => format!("Unknown field \"{name}\"; did you mean \"{known}\"?"),
        None => {
          let known = self.known.iter().map(|known| format!("\"{known}\"")).collect::<Vec<_>>().join(", ");
          format!("{} has no field \"{name}\". Its fields are {known}.", capitalized(self.kind))
        }
      };
      reader.problem(&self.path(name), message);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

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
  fn a_call_reads_into_specs() {
    let call = parse_call(&json!({ "additions": [
      { "at": { "into": PAGE, "after": NOTE }, "items": [
        { "type": "composite", "x": 24, "y": 2, "w": 12, "items": [
          { "type": "note", "text": "Kyoto options", "style": "heading2" },
          { "type": "note", "text": "Near the **station**.", "style": "bullet", "indent": 1 }] },
        { "type": "table", "title": "Inns", "x": "24", "y": 7, "w": 14, "h": 4, "sort": { "column": "Rating", "descending": true },
          "columns": [{ "name": "Inn" }, { "name": "Rating", "align": "center" }, { "name": "Website", "w": 6 }],
          "items": [
            { "type": "note", "text": "Kyoto Inn", "attachments": [{ "type": "rating", "value": 4, "display": "number" }, null] }] },
        { "type": "page", "title": "Days", "layout": "calendar", "items": [
          { "type": "note", "text": "Arrive", "date": "2027-03-01", "endDate": "2027-03-02" }] },
        { "type": "link", "target": NOTE },
        { "type": "divider" }] },
      { "at": { "attachTo": NOTE, "index": 2 }, "items": [{ "type": "note", "text": "Summary", "url": "https://e.com" }] }] }))
    .unwrap();
    assert_eq!(call.additions.len(), 2);
    let first = &call.additions[0];
    assert_eq!(
      first.at,
      Destination::Into { container: page_id(), place: Place::After(NOTE.trim_start_matches("infumap://").to_owned()) }
    );
    assert_eq!(first.items.len(), 5);
    let SpecKind::Composite { items } = &first.items[0].kind else { panic!() };
    assert_eq!((first.items[0].x, first.items[0].y, first.items[0].w), (Some(24.0), Some(2.0), Some(12.0)));
    let SpecKind::Note(note) = &items[1].kind else { panic!() };
    assert_eq!(items[1].path, "additions[0].items[0].items[1]");
    assert_eq!(note.flags().bits(), (NoteFlags::Bullet1 | NoteFlags::Indent1).bits());
    let SpecKind::Table(table) = &first.items[1].kind else { panic!() };
    assert_eq!(first.items[1].x, Some(24.0), "a number in a string is taken");
    assert_eq!(table.h, Some(4.0));
    assert_eq!(table.sort, Some(Sort::Column { index: 1, descending: true }));
    assert_eq!(table.columns[1].align, Some(TableColumnAlign::Center));
    let row = &table.items[0];
    assert!(matches!(row.attachments.as_slice(), [Some(_), None]));
    let SpecKind::Page(page) = &first.items[2].kind else { panic!() };
    assert_eq!(page.layout, ArrangeAlgorithm::Calendar);
    assert_eq!(page.items[0].date, Some(Date::from_calendar_date(2027, Month::March, 1).unwrap()));
    assert_eq!(page.items[0].end_date, Some(Date::from_calendar_date(2027, Month::March, 2).unwrap()));
    assert!(matches!(first.items[3].kind, SpecKind::Link { .. }));
    assert!(matches!(first.items[4].kind, SpecKind::Divider));
    assert_eq!(call.additions[1].at, Destination::AttachTo { item: NOTE[10..].to_owned(), index: Some(2) });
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
      "A note has no field \"colour\". Its fields are \"type\", \"x\", \"y\", \"w\", \"date\", \"endDate\", \"text\", \"style\", \"indent\", \"url\", \"attachments\"."
    );
  }

  #[test]
  fn the_call_and_its_additions_must_be_shaped_right() {
    assert_eq!(one_problem(json!([])).1, "The arguments are an object, {\"additions\": […]}, not a list.");
    assert_eq!(one_problem(json!({})), ("additions".to_owned(), "The call needs \"additions\".".to_owned()));
    assert_eq!(one_problem(json!({ "additions": [] })).0, "additions");
    assert_eq!(
      one_problem(json!({ "additions": [{ "items": [{ "type": "divider" }] }] })),
      (
        "additions[0].at".to_owned(),
        "An addition needs \"at\", its destination: {\"into\": …} or {\"attachTo\": …}.".to_owned()
      )
    );
    assert_eq!(one_problem(into_page(json!([null]))).0, "additions[0].items[0]");
    assert_eq!(one_problem(into_page(json!(["a note"]))).1, "An item is an object; additions[0].items[0] is a string.");
    assert_eq!(
      one_problem(into_page(json!([{ "type": "heading" }]))).1,
      "\"type\" can't be \"heading\". It is one of \"note\", \"page\", \"composite\", \"table\", \"rating\", \"link\", \"divider\"."
    );
  }

  #[test]
  fn destinations_are_into_with_one_place_or_attach_to_with_an_index() {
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
    assert_eq!(at(json!({ "attachTo": NOTE, "index": -1 }))[0].1, "\"index\" counts attachment slots from 0.");
    assert_eq!(at(json!({ "attachTo": NOTE, "index": 1.5 }))[0].1, "\"index\" is a whole number.");
    assert_eq!(
      at(json!({ "into": PAGE, "attach_to": NOTE }))[0].1,
      "Unknown field \"attach_to\"; did you mean \"attachTo\"?"
    );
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
      "A note has no field \"h\". Its fields are \"type\", \"x\", \"y\", \"w\", \"date\", \"endDate\", \"text\", \"style\", \"indent\", \"url\", \"attachments\"."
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
    assert_eq!(attached[0].1, "An attachment has no position: its place is its slot among the item's attachments.");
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
    let page = parse_call(&into_page(json!([{ "type": "page", "title": " P ", "layout": "table", "columns": [{ "name": "A" }, { "name": "" }], "sort": { "column": 2 } }]))).unwrap();
    let SpecKind::Page(page) = &page.additions[0].items[0].kind else { panic!() };
    assert_eq!((page.title.as_str(), page.sort), ("P", Some(Sort::Column { index: 1, descending: false })));

    assert_eq!(
      one(json!({ "type": "table", "title": "T" })).1,
      "A table needs \"columns\": [{\"name\": …}, …], its first column first."
    );
    assert_eq!(
      one(json!({ "type": "table", "title": "T", "columns": [] })).1,
      "\"columns\" needs at least one column."
    );
    let unnamed = problems(into_page(json!([{ "type": "table", "title": "T", "columns": [{ "title": "A" }] }])));
    assert_eq!(unnamed[0], ("additions[0].items[0].columns[0].name".to_owned(), "A column needs \"name\".".to_owned()));
    assert_eq!(unnamed[1].1, "A column has no field \"title\". Its fields are \"name\", \"align\", \"w\".");
    assert_eq!(
      one(json!({ "type": "table", "title": "T", "columns": [{ "name": "A", "align": "justify" }] })).0,
      "additions[0].items[0].columns[0].align"
    );
    assert_eq!(one(json!({ "type": "table", "title": "T", "columns": [{ "name": "A" }, { "name": "" }], "sort": { "column": "Due" } })).1, "There is no such column. The columns are \"A\", 2.");
    assert_eq!(
      one(json!({ "type": "table", "title": "T", "columns": [{ "name": "A" }], "sort": { "column": 2 } })).0,
      "additions[0].items[0].sort.column"
    );
    assert_eq!(one(json!({ "type": "table", "title": "T", "columns": [{ "name": "A" }], "sort": { "column": "a", "order": "desc" } })).1, "A column sort has no field \"order\". Its fields are \"column\", \"descending\".");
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
  fn attachments_go_on_notes_pages_and_tables_and_null_only_on_table_rows() {
    let one = |arguments: Value| one_problem(arguments);
    assert_eq!(
      one(into_page(json!([{ "type": "rating", "value": 1, "attachments": [{ "type": "divider" }] }]))),
      (
        "additions[0].items[0].attachments".to_owned(),
        "A rating can't have attachments. Of the items you can create, notes, pages and tables can.".to_owned()
      )
    );
    assert_eq!(
      one(into_page(json!([{ "type": "note", "text": "", "attachments": {} }]))).1,
      "\"attachments\" must be a list, not an object."
    );
    // Rows of a created table may leave cells empty; so may items added into an existing container, which may be a
    // table, checked once it is known.
    let row = json!({ "type": "note", "text": "Inn", "attachments": [null, { "type": "rating", "value": 3 }] });
    assert!(
      problems(into_page(
        json!([{ "type": "table", "title": "T", "columns": [{ "name": "A" }], "items": [row.clone()] }])
      ))
      .is_empty()
    );
    assert!(problems(into_page(json!([row.clone()]))).is_empty());
    let in_list = into_page(json!([{ "type": "page", "title": "P", "layout": "list", "items": [row.clone()] }]));
    assert_eq!(one(in_list).0, "additions[0].items[0].items[0].attachments[0]");
    let attached = json!({ "additions": [{ "at": { "attachTo": NOTE }, "items": [row] }] });
    assert_eq!(one(attached).1, "null leaves a table cell empty, so only a table row's attachments can hold it.");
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
}

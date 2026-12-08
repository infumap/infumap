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

//! An `infumap_update` call resolved against the database into a plan: each item as it is and as it will be, and the
//! result for the model, with an `undo` for every change. Nothing is written here.
//!
//! Changes apply in order to working copies, so a change sees what earlier ones did: a page switched to the spatial
//! layout in one change takes positions for its items in the next.

use std::collections::HashMap;
use std::path::Path;

use infusdk::item::{
  ArrangeAlgorithm, DividerDirection, Item, ItemType, NoteFlags, NoteUrl, PinnedTo, RatingType, RelationshipToParent,
};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::time::unix_now_secs_i64;
use infusdk::util::uid::Uid;
use serde_json::{Map, Value, json};
use time::{Date, OffsetDateTime};

use super::spec::{Change, UpdateCall};
use crate::ai::search_eligibility::is_in_trash;
use crate::storage::db::Db;
use crate::util::ordering::compare_orderings;
use crate::web::routes::command::chat::container_fragments::{
  Access, item_link, note_markdown_with_marks, spatial_prefix,
};
use crate::web::routes::command::chat::fields::{
  ColumnSpec, Fields, LAYOUTS, MAX_INDENT, MAX_SIZE_BL, NOTE_INDENT_FLAGS, NOTE_INDENT_SHIFT, NOTE_STYLE_FLAGS,
  NoteStyle, Problem, ProblemCode, RATING_DISPLAYS, Report, STYLES, Setting, SettingValue, Sort, block_markdown,
  capitalized, has_pinned_bands, layout_without_sort, midday, settings, sort, title,
};
use crate::web::routes::command::chat::geometry::{Rect, gr, is_spatial_page};
use crate::web::routes::command::chat::grant::{Grant, ancestry};
use crate::web::routes::command::chat::markdown::note_inline_text;
use crate::web::routes::command::chat::scope_name;
use crate::web::routes::command::scope::readable;

const MAX_POSITION_BL: f64 = 1000.0;

const PINS: &[(&str, Option<PinnedTo>)] =
  &[("top", Some(PinnedTo::Top)), ("bottom", Some(PinnedTo::Bottom)), ("none", None)];

/// The fields `clear` takes, by the types that have them; `endDate` is for any item on a calendar page.
const CLEARABLE: &[(&str, &[ItemType])] =
  &[("url", &[ItemType::Note]), ("h", &[ItemType::Note]), ("title", &[ItemType::Composite]), ("endDate", &[])];

#[derive(Debug)]
pub struct UpdatePlan {
  /// Each item changed, as it is and as it will be, in the call's order.
  pub items: Vec<(Item, Item)>,
  pub changed: Vec<Changed>,
  pub warnings: Vec<String>,
  /// What was changed where, in a line: "Changed 3 items in [Trip](infumap://…)."
  pub summary: String,
}

/// A change made, as the result lists it.
#[derive(Debug)]
pub struct Changed {
  pub path: String,
  /// The change that reverses this one, ready to send back.
  pub undo: Value,
  /// "@x,y w×h", as reads give it, for an item on a spatial page.
  pub geometry: Option<String>,
}

impl UpdatePlan {
  pub fn result_json(&self) -> Value {
    let changed = self
      .changed
      .iter()
      .map(|changed| {
        let mut entry = json!({ "path": changed.path, "undo": changed.undo });
        if let Some(geometry) = &changed.geometry {
          entry["geometry"] = Value::String(geometry.clone());
        }
        entry
      })
      .collect::<Vec<_>>();
    let mut result = json!({ "summary": self.summary, "changed": changed });
    if !self.warnings.is_empty() {
      result["warnings"] = json!(self.warnings);
    }
    result
  }
}

pub fn plan(db: &Db, grant: &Grant, call: &UpdateCall) -> Result<UpdatePlan, Vec<Problem>> {
  let Some(user) = db.user.get(&grant.user_id.to_owned()) else {
    return Err(vec![Problem {
      code: ProblemCode::NotFound,
      path: String::new(),
      message: "The user was not found.".to_owned(),
    }]);
  };
  let mut planner = Planner {
    db,
    grant,
    access: Access { user_id: grant.user_id, scope: grant.scope },
    queries_page_id: user.queries_page_id.clone(),
    dock_page_id: user.dock_page_id.clone(),
    problems: Vec::new(),
    working: HashMap::new(),
    items: Vec::new(),
    changed: Vec::new(),
    warnings: Vec::new(),
    moved_on_page: Vec::new(),
    pages: Vec::new(),
  };
  for change in &call.changes {
    planner.change(change);
  }
  if !planner.problems.is_empty() {
    return Err(planner.problems);
  }
  planner.spatial();
  Ok(UpdatePlan {
    summary: planner.summary(),
    items: planner.items,
    changed: planner.changed,
    warnings: planner.warnings,
  })
}

/// What holds an item, which decides the fields of its place it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Holder {
  Spatial,
  Calendar,
  /// A document, list, grid, catalog or justified page.
  Ordered,
  Composite,
  TableRows,
  Attachment,
  /// A page with no parent: the home page.
  Root,
}

/// A change's `undo`, built as its fields are applied.
#[derive(Default)]
struct Undo {
  set: Map<String, Value>,
  clear: Vec<String>,
}

impl Undo {
  fn restore(&mut self, name: &str, old: Option<Value>) {
    match old {
      Some(value) => {
        self.set.insert(name.to_owned(), value);
      }
      None => self.clear.push(name.to_owned()),
    }
  }

  fn json(self, item_id: &Uid) -> Value {
    let mut undo = json!({ "item": format!("infumap://{item_id}") });
    if !self.set.is_empty() {
      undo["set"] = Value::Object(self.set);
    }
    if !self.clear.is_empty() {
      undo["clear"] = json!(self.clear);
    }
    undo
  }
}

struct Planner<'a, 'g> {
  db: &'a Db,
  grant: &'g Grant<'g>,
  access: Access<'g>,
  queries_page_id: Uid,
  dock_page_id: Uid,
  problems: Vec<Problem>,
  /// Items as the changes so far leave them.
  working: HashMap<Uid, Item>,
  items: Vec<(Item, Item)>,
  changed: Vec<Changed>,
  warnings: Vec<String>,
  /// The changes that moved or resized an item on a spatial page, or changed what sets its height, by index into
  /// `changed`, whose overlaps are checked.
  moved_on_page: Vec<usize>,
  /// How many items were changed on each page, as (its link, count), in the call's order.
  pages: Vec<(String, usize)>,
}

impl Report for Planner<'_, '_> {
  fn report(&mut self, problem: Problem) {
    self.problems.push(problem);
  }
}

impl<'a> Planner<'a, '_> {
  fn problem(&mut self, code: ProblemCode, path: &str, message: impl Into<String>) {
    self.problems.push(Problem { code, path: path.to_owned(), message: message.into() });
  }

  fn invalid(&mut self, path: &str, message: impl Into<String>) {
    self.problem(ProblemCode::InvalidInput, path, message);
  }

  /// An item as the changes so far leave it.
  fn current(&self, id: &Uid) -> Option<&Item> {
    self.working.get(id).or_else(|| self.db.item.get(id).ok())
  }

  /// The item a change names: the item with that id, never a link's target, since a link item is changed through its
  /// own link. Checks that the chat may change it.
  fn resolve(&mut self, id: &Uid, path: &str) -> Option<Item> {
    let not_found = "No item has this link. Use a link from a read or from an earlier result.";
    let Some(item) = self.db.item.get(id).ok().filter(|item| readable(item, self.grant.user_id)) else {
      self.problem(ProblemCode::NotFound, path, not_found);
      return None;
    };
    if !self.grant.writable(self.db, item) {
      match (self.grant.visible(self.db, item), self.grant.scope.and_then(scope_name)) {
        (true, _) => {
          let page = ancestry(self.db, item).into_iter().skip(1).find(|holder| holder.item_type == ItemType::Page);
          let page = page.map_or_else(|| item_link(item), item_link);
          self.problem(
            ProblemCode::OutsideScope,
            path,
            format!(
              "{} is inside a page attached to this chat, but only what is directly on an attached page can be \
               changed: its items, tables, composites and attachments, not the pages inside it. {page} isn't \
               attached. The user can attach it to a message.",
              item_link(item)
            ),
          );
        }
        (false, Some(scope)) => self.problem(
          ProblemCode::OutsideScope,
          path,
          format!("This item is outside this chat's scope, {scope}, so it can't be changed. The user can attach it to a message."),
        ),
        (false, None) => self.problem(ProblemCode::NotFound, path, not_found),
      }
      return None;
    }
    if is_in_trash(self.db, item) {
      self.invalid(path, format!("{} is in the trash, and items in the trash can't be changed.", item_link(item)));
      return None;
    }
    if ancestry(self.db, item).iter().any(|ancestor| ancestor.id == self.queries_page_id) {
      self.problem(
        ProblemCode::Protected,
        path,
        "The Queries page and everything in it hold chats and their settings. They can't be changed.",
      );
      return None;
    }
    if item.id == self.dock_page_id {
      self.problem(ProblemCode::Protected, path, "The dock can't be changed.");
      return None;
    }
    let changeable = matches!(
      item.item_type,
      ItemType::Note
        | ItemType::Page
        | ItemType::Table
        | ItemType::Composite
        | ItemType::Rating
        | ItemType::Link
        | ItemType::Divider
        | ItemType::File
        | ItemType::Image
        | ItemType::Text
    );
    if !changeable {
      self.problem(ProblemCode::Protected, path, format!("{} can't be changed.", capitalized(article(item.item_type))));
      return None;
    }
    Some(self.current(id).cloned().unwrap_or_else(|| item.clone()))
  }

  /// What holds an item, as the changes so far leave it.
  fn holder(&self, item: &Item) -> (Holder, Option<Item>) {
    let Some(parent) = item.parent_id.as_ref().and_then(|id| self.current(id)).cloned() else {
      return (Holder::Root, None);
    };
    let holder = match (&item.relationship_to_parent, parent.item_type) {
      (RelationshipToParent::Attachment, _) => Holder::Attachment,
      (_, ItemType::Composite) => Holder::Composite,
      (_, ItemType::Table) => Holder::TableRows,
      (_, ItemType::Page) => match parent.arrange_algorithm {
        Some(ArrangeAlgorithm::SpatialStretch) => Holder::Spatial,
        Some(ArrangeAlgorithm::Calendar) => Holder::Calendar,
        Some(ArrangeAlgorithm::Table) => Holder::TableRows,
        _ => Holder::Ordered,
      },
      _ => Holder::Root,
    };
    (holder, Some(parent))
  }

  fn change(&mut self, change: &Change) {
    let Some(old) = self.resolve(&change.item, &format!("{}.item", change.path)) else { return };
    let problems_before = self.problems.len();
    let (holder, parent) = self.holder(&old);
    let set = Value::Object(change.set.clone());
    let Some(mut fields) = Fields::of(&set, &format!("{}.set", change.path), article(old.item_type), self) else {
      return;
    };
    let mut item = old.clone();
    let mut undo = Undo::default();
    let clears = change.clear.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>();

    if let Some(value) = fields.value("type") {
      if value.as_str() != Some(old.item_type.as_str()) {
        self.invalid(
          &fields.path("type"),
          format!(
            "This item is {}, and \"set\" doesn't change an item's type. The conversions the UI offers are \
             \"convertTo\": a table-layout page to a table and back, and a document page to a composite and back.",
            article(old.item_type)
          ),
        );
      }
    }
    match old.item_type {
      ItemType::Note => self.note(&mut fields, &old, &mut item, &mut undo, &clears),
      ItemType::Page => self.page(&mut fields, &old, &mut item, &mut undo),
      ItemType::Table => self.table(&mut fields, &old, &mut item, &mut undo),
      ItemType::Composite => {
        if let Some(value) = fields.string("title", false, self) {
          if value.contains('\n') {
            self.invalid(&fields.path("title"), "A title is one line.");
          }
          undo.restore("title", composite_title(&old));
          item.title = Some(value.trim().to_owned());
        }
      }
      ItemType::Rating => {
        if let Some(value) = fields.integer("value", false, self) {
          match (0..=5).contains(&value) {
            true => {
              undo.restore("value", old.rating.map(Value::from));
              item.rating = Some(value);
            }
            false => self.invalid(&fields.path("value"), "A rating's \"value\" is a whole number from 0 to 5."),
          }
        }
        if let Some(display) = fields.choice("display", RATING_DISPLAYS, false, self) {
          undo.restore("display", Some(Value::from(rating_display(old.rating_type))));
          item.rating_type = Some(display);
        }
      }
      ItemType::Link => {
        if let Some(target) = fields.link("target", false, self) {
          let path = fields.path("target");
          if self.target(&target, &old, &path) {
            undo.restore("target", old.link_to.as_ref().map(|id| Value::from(format!("infumap://{id}"))));
            item.link_to = Some(target);
          }
        }
      }
      ItemType::File | ItemType::Image | ItemType::Text => {
        if fields.has("text") && old.item_type == ItemType::Text {
          fields.value("text");
          self.invalid(
            &fields.path("text"),
            "A text item's content can't be changed. Add a new text item with the new content, and trash this one \
             if it is no longer wanted.",
          );
        }
        if let Some(value) = self.title(&mut fields) {
          let extension = |title: &str| Path::new(title).extension().map(|ext| ext.to_string_lossy().to_lowercase());
          let old_title = old.title.clone().unwrap_or_default();
          if extension(&old_title) != extension(&value) {
            let mime_type = old.mime_type.clone().unwrap_or_default();
            self.warnings.push(format!(
              "{}: the file name's extension changed, but the file stays {mime_type}: its type was set when it was \
               added, and its content can't change.",
              change.path
            ));
          }
          undo.restore("title", Some(Value::from(old_title)));
          item.title = Some(value);
        }
      }
      _ => {}
    }

    let layout = match old.item_type {
      ItemType::Page => item.arrange_algorithm,
      _ => None,
    };
    let chosen = settings(&mut fields, old.item_type, layout, self);
    let mut no_undo = Vec::new();
    for (setting, value) in &chosen {
      match (setting.current)(&old) {
        Some(current) => {
          undo.set.insert(setting.name.to_owned(), current.to_json());
        }
        None => no_undo.push(setting.name),
      }
      (setting.apply)(&mut item, value);
    }
    for name in no_undo {
      self.warnings.push(format!(
        "{}: \"{name}\" had no value of its own, only the default the UI shows, so the undo can't restore it.",
        change.path
      ));
    }
    let placed = self.place(&mut fields, &old, &mut item, &mut undo, holder, parent.as_ref(), &chosen, &clears);
    self.clear(change, &old, &mut item, &mut undo, holder);
    fields.finish(self);
    if self.problems.len() > problems_before {
      return;
    }

    let height_inputs = ["text", "style", "indent", "title", "icon", "border", "showTitle", "direction"];
    if holder == Holder::Spatial && (placed || height_inputs.iter().any(|name| change.set.contains_key(*name))) {
      self.moved_on_page.push(self.changed.len());
    }
    let page = ancestry(self.db, &old).into_iter().skip(1).find(|holder| holder.item_type == ItemType::Page);
    let page = page.map_or_else(|| item_link(&old), item_link);
    match self.pages.iter_mut().find(|(known, _)| *known == page) {
      Some((_, count)) => *count += 1,
      None => self.pages.push((page, 1)),
    }
    // As the client stamps an item it changes.
    if let Ok(now) = unix_now_secs_i64() {
      item.last_modified_date = now;
    }
    let db_item = self.db.item.get(&old.id).map(Clone::clone).unwrap_or_else(|_| old.clone());
    self.changed.push(Changed { path: change.path.clone(), undo: undo.json(&old.id), geometry: None });
    self.working.insert(item.id.clone(), item.clone());
    self.items.push((db_item, item));
  }

  /// A new title, if one is given: optional here, where add requires one.
  fn title(&mut self, fields: &mut Fields) -> Option<String> {
    match fields.has("title") {
      true => title(fields, self),
      false => {
        fields.value("title");
        None
      }
    }
  }

  fn note(&mut self, fields: &mut Fields, old: &Item, item: &mut Item, undo: &mut Undo, clears: &[&str]) {
    let text = fields.string("text", false, self);
    let style = fields.choice("style", STYLES, false, self);
    let indent = fields.integer("indent", false, self);
    let url = fields.string("url", false, self);
    let old_flags = NoteFlags::from_bits_truncate(old.flags.unwrap_or(0));
    let old_style = NoteStyle::of(NoteFlags::from_bits_truncate(old_flags.bits()));
    let old_indent = (old_flags.bits() & NOTE_INDENT_FLAGS.bits()) >> NOTE_INDENT_SHIFT;
    let new_style = style.unwrap_or(old_style);
    let mut flags = old_flags.bits();
    if let Some(style) = style {
      undo.restore("style", Some(Value::from(old_style.name())));
      flags = (flags & !NOTE_STYLE_FLAGS.bits()) | style.flags().bits();
    }
    if let Some(indent) = indent {
      if !(0..=MAX_INDENT).contains(&indent) {
        self.invalid(&fields.path("indent"), format!("\"indent\" is a level from 0 to {MAX_INDENT}."));
      } else if indent > 0 && !new_style.is_list() {
        self.invalid(&fields.path("indent"), "\"indent\" nests list items: it is only for bullet and numbered notes.");
      } else {
        undo.restore("indent", Some(Value::from(old_indent)));
        flags = (flags & !NOTE_INDENT_FLAGS.bits()) | (indent << NOTE_INDENT_SHIFT);
      }
    }
    item.flags = Some(flags);

    let (old_text, old_url, exact) = note_parts(old);
    if let Some(url) = &url
      && !(url.starts_with("https://") || url.starts_with("http://"))
    {
      self.invalid(&fields.path("url"), "\"url\" is a web address starting https:// or http://.");
    }
    let clear_url = clears.contains(&"url");
    if text.is_none() && url.is_none() && !clear_url {
      return;
    }
    if let Some(text) = &text {
      if let Some(message) = block_markdown(text, new_style) {
        self.invalid(&fields.path("text"), message);
      }
      undo.restore("text", Some(Value::from(old_text.clone())));
      if !exact {
        self.warnings.push(format!(
          "{}: the old text has characters Markdown reads as formatting, so the undo may not restore it exactly.",
          fields.path("text")
        ));
      }
    }
    if url.is_some() {
      undo.restore("url", old_url.clone().map(Value::from));
    }
    let new_text = text.unwrap_or(old_text);
    let new_url = if clear_url { None } else { url.or(old_url) };
    // A code note's text is code, so * and [ are kept as they are.
    let (plain, marks, mut urls) = match new_style == NoteStyle::Code {
      true => (new_text, Vec::new(), Vec::new()),
      false => note_inline_text(&new_text),
    };
    if let Some(new_url) = new_url {
      if !urls.is_empty() {
        let field = if fields.has("text") { "text" } else { "url" };
        self.invalid(
          &fields.path(field),
          "\"url\" links the whole note, so its text can't have links of its own. Leave out the [text](…) links, or \
           clear the \"url\".",
        );
      }
      urls = vec![NoteUrl { start: 0, end: plain.encode_utf16().count() as i64, url: new_url }];
    }
    item.title = Some(plain);
    item.inline_marks = Some(marks);
    item.urls = Some(urls);
  }

  fn page(&mut self, fields: &mut Fields, old: &Item, item: &mut Item, undo: &mut Undo) {
    if let Some(value) = self.title(fields) {
      undo.restore("title", Some(Value::from(old.title.clone().unwrap_or_default())));
      item.title = Some(value);
    }
    if let Some(layout) = fields.choice("layout", LAYOUTS, false, self) {
      undo.restore("layout", old.arrange_algorithm.map(|layout| Value::from(layout_name(layout))));
      item.arrange_algorithm = Some(layout);
    }
    self.columns_later(fields);
    if fields.has("sort") {
      let layout = item.arrange_algorithm.unwrap_or(ArrangeAlgorithm::SpatialStretch);
      match layout_without_sort(layout) {
        Some(reason) => {
          fields.value("sort");
          self.invalid(&fields.path("sort"), reason);
        }
        None => {
          let columns = if layout == ArrangeAlgorithm::Table { column_specs(item) } else { Vec::new() };
          self.sort(fields, old, item, undo, &columns);
        }
      }
    } else {
      fields.value("sort");
    }
  }

  fn table(&mut self, fields: &mut Fields, old: &Item, item: &mut Item, undo: &mut Undo) {
    if let Some(value) = self.title(fields) {
      undo.restore("title", Some(Value::from(old.title.clone().unwrap_or_default())));
      item.title = Some(value);
    }
    self.columns_later(fields);
    let columns = column_specs(item);
    self.sort(fields, old, item, undo, &columns);
  }

  /// Columns move cells with them, which comes later. Until then a change can't set them.
  fn columns_later(&mut self, fields: &mut Fields) {
    if fields.value("columns").is_some() {
      self.invalid(&fields.path("columns"), "Changing columns isn't possible yet.");
    }
  }

  fn sort(&mut self, fields: &mut Fields, old: &Item, item: &mut Item, undo: &mut Undo, columns: &[ColumnSpec]) {
    if let Some(new) = sort(fields, columns, self) {
      let old_order = old.order_children_by.clone().unwrap_or_default();
      match Sort::of(&old_order) {
        Some(old_sort) => {
          undo.set.insert("sort".to_owned(), old_sort.to_json());
        }
        None => self.warnings.push(format!(
          "{}: the sort was one the sort control doesn't offer, so the undo can't restore it.",
          fields.path("sort")
        )),
      }
      item.order_children_by = Some(new.order_children_by());
    }
  }

  /// A link's new target, which the chat need only be able to see. Links don't chain.
  fn target(&mut self, target_id: &Uid, link: &Item, path: &str) -> bool {
    let Some(target) = self.current(target_id).filter(|target| readable(target, self.grant.user_id)).cloned() else {
      self.problem(
        ProblemCode::NotFound,
        path,
        "No item has this link. Use a link from a read or from an earlier result.",
      );
      return false;
    };
    if !self.grant.visible(self.db, &target) {
      self.problem(
        ProblemCode::OutsideScope,
        path,
        "This item is outside this chat's scope, so nothing can link to it.",
      );
      return false;
    }
    if is_in_trash(self.db, &target) {
      self.invalid(path, format!("{} is in the trash.", item_link(&target)));
      return false;
    }
    if target.item_type == ItemType::Link || target.id == link.id {
      self.invalid(path, "A link can't show a link. Use the item the other link shows.");
      return false;
    }
    true
  }

  /// The fields of an item's place: x, y, w and h on a spatial page, dates on a calendar page, and the pinned band of a
  /// list page. Whether one moved or resized it.
  #[allow(clippy::too_many_arguments)]
  fn place(
    &mut self,
    fields: &mut Fields,
    old: &Item,
    item: &mut Item,
    undo: &mut Undo,
    holder: Holder,
    parent: Option<&Item>,
    chosen: &[(&'static Setting, SettingValue)],
    clears: &[&str],
  ) -> bool {
    let item_type = old.item_type;
    let x = fields.number("x", self);
    let y = fields.number("y", self);
    let w = if item_type != ItemType::Rating { fields.number("w", self) } else { None };
    let h = if matches!(item_type, ItemType::Note | ItemType::Table | ItemType::Divider) {
      fields.number("h", self)
    } else {
      None
    };
    let parent_link = parent.map_or_else(String::new, item_link);
    let mut placed = false;
    for (name, value, range) in [
      ("x", x, 0.0..=MAX_POSITION_BL),
      ("y", y, 0.0..=MAX_POSITION_BL),
      ("w", w, 1.0..=MAX_SIZE_BL),
      ("h", h, 1.0..=MAX_SIZE_BL),
    ] {
      let Some(value) = value else { continue };
      if holder != Holder::Spatial {
        let why = match holder {
          Holder::Composite => format!("This item is in {parent_link}, a composite, which stacks its items in order"),
          Holder::TableRows => format!("This item is a row of {parent_link}: rows show in the table's order"),
          Holder::Calendar => format!("This item is on {parent_link}, a calendar page, which places items by \"date\""),
          Holder::Attachment => {
            "This item is an attachment: its place is its slot among the item's attachments".to_owned()
          }
          Holder::Root => "This page isn't on a page".to_owned(),
          _ => format!("This item is on {parent_link}, which shows its items in order"),
        };
        self.invalid(&fields.path(name), format!("{why}. x, y, w and h are only for items on spatial pages."));
      } else if !range.contains(&value) {
        self
          .invalid(&fields.path(name), format!("\"{name}\" is in blocks, from {} to {}.", range.start(), range.end()));
      } else {
        placed = true;
      }
    }
    let blocks = |gr: i64| Value::from(gr as f64 / GRID_SIZE as f64);
    let position = old.spatial_position_gr.clone().unwrap_or(Vector { x: 0, y: 0 });
    if holder == Holder::Spatial {
      if let Some(x) = x {
        undo.restore("x", Some(blocks(position.x)));
        item.spatial_position_gr.get_or_insert(Vector { x: 0, y: 0 }).x = gr(x);
      }
      if let Some(y) = y {
        undo.restore("y", Some(blocks(position.y)));
        item.spatial_position_gr.get_or_insert(Vector { x: 0, y: 0 }).y = gr(y);
      }
    }
    let vertical = item.divider_direction == Some(DividerDirection::Vertical);
    let was_vertical = old.divider_direction == Some(DividerDirection::Vertical);
    let turned = chosen.iter().any(|(setting, _)| setting.name == "direction") && vertical != was_vertical;
    if item_type == ItemType::Divider {
      if vertical && holder != Holder::Spatial && turned {
        self.invalid(
          &fields.path("direction"),
          "Only a divider on a spatial page can be vertical; elsewhere a divider is a line between items.",
        );
      }
      if vertical && w.is_some() {
        self.invalid(&fields.path("w"), "A vertical divider's length is \"h\"; give \"h\" instead of \"w\".");
      }
      if !vertical && h.is_some() {
        self.invalid(&fields.path("h"), "A horizontal divider's length is \"w\"; \"h\" is for a vertical one.");
      }
      // The undo turns it back first, so it restores the length as the divider was.
      if holder == Holder::Spatial && (w.is_some() || h.is_some()) {
        match was_vertical {
          true => undo.restore("h", old.spatial_height_gr.map(blocks)),
          false => undo.restore("w", old.spatial_width_gr.map(blocks)),
        }
      }
      if holder == Holder::Spatial {
        if let Some(w) = w.filter(|_| !vertical) {
          item.spatial_width_gr = Some(gr(w));
        }
        if let Some(h) = h.filter(|_| vertical) {
          item.spatial_height_gr = Some(gr(h));
        }
      }
    } else if holder == Holder::Spatial {
      if let Some(w) = w {
        undo.restore("w", old.spatial_width_gr.map(blocks));
        item.spatial_width_gr = Some(gr(w));
      }
      if let Some(h) = h {
        match item_type {
          // The toolbar's "Fixed height".
          ItemType::Note => {
            let fixed = old.flags.unwrap_or(0) & NoteFlags::ExplicitHeight.bits() != 0;
            undo.restore("h", if fixed { old.spatial_height_gr.map(blocks) } else { None });
            item.flags = Some(item.flags.unwrap_or(0) | NoteFlags::ExplicitHeight.bits());
          }
          _ => undo.restore("h", old.spatial_height_gr.map(blocks)),
        }
        item.spatial_height_gr = Some(gr(h));
      }
    }

    let date = fields.date("date", self);
    let end_date = fields.date("endDate", self);
    if holder != Holder::Calendar {
      for name in ["date", "endDate"].into_iter().filter(|name| fields.has(name)) {
        self.invalid(
          &fields.path(name),
          format!("\"{name}\" is only for items on a calendar page, and this item isn't on one."),
        );
      }
    } else {
      let old_date = calendar_date(old.datetime);
      let old_end = old.end_datetime.map(calendar_date);
      if let Some(date) = date {
        undo.restore("date", Some(Value::from(old_date.to_string())));
        item.datetime = midday(date);
      }
      let new_date = date.unwrap_or(old_date);
      let new_end = if clears.contains(&"endDate") { None } else { end_date.or(old_end) };
      if let Some(end_date) = end_date {
        undo.restore("endDate", old_end.map(|end| Value::from(end.to_string())));
        if end_date < new_date {
          self.invalid(&fields.path("endDate"), "\"endDate\" is the last day, so it can't be before \"date\".");
        }
      }
      if date.is_some() || end_date.is_some() || clears.contains(&"endDate") {
        item.end_datetime = new_end.filter(|end| *end > new_date).map(midday);
      }
    }

    if let Some(pinned) = fields.choice("pinned", PINS, false, self) {
      match parent.filter(|parent| holder == Holder::Ordered && has_pinned_bands(parent, &self.dock_page_id)) {
        Some(_) => {
          undo.restore("pinned", Some(Value::from(pin_name(old.pinned_to.clone()))));
          item.pinned_to = pinned;
        }
        None => self.invalid(&fields.path("pinned"), "\"pinned\" is for items in a list page: its top or bottom band."),
      }
    }
    placed
  }

  fn clear(&mut self, change: &Change, old: &Item, item: &mut Item, undo: &mut Undo, holder: Holder) {
    let kind = article(old.item_type);
    for (name, path) in &change.clear {
      if change.set.contains_key(name) {
        self.invalid(path, format!("\"{name}\" is both set and cleared. Give it in one of them."));
        continue;
      }
      let clearable = CLEARABLE.iter().find(|(field, types)| {
        field == name && (types.contains(&old.item_type) || (types.is_empty() && holder == Holder::Calendar))
      });
      if clearable.is_none() {
        let fields = CLEARABLE
          .iter()
          .filter(|(_, types)| types.contains(&old.item_type) || (types.is_empty() && holder == Holder::Calendar))
          .map(|(field, _)| format!("\"{field}\""))
          .collect::<Vec<_>>();
        let which = match fields.as_slice() {
          [] => format!("{} has no field to clear.", capitalized(kind)),
          fields => format!("Only {} can be cleared on {kind}.", fields.join(" and ")),
        };
        self.invalid(path, format!("\"{name}\" can't be cleared: give it a new value in \"set\" instead. {which}"));
        continue;
      }
      match name.as_str() {
        // The note's text and its links stay as they are: `note` dropped only the link over the whole note.
        "url" => undo.restore("url", note_parts(old).1.map(Value::from)),
        "h" => {
          let fixed = old.flags.unwrap_or(0) & NoteFlags::ExplicitHeight.bits() != 0;
          undo.restore(
            "h",
            if fixed { old.spatial_height_gr.map(|gr| Value::from(gr as f64 / GRID_SIZE as f64)) } else { None },
          );
          // The height goes with the flag, so the undo of setting "h" leaves the note as it was.
          item.flags = Some(item.flags.unwrap_or(0) & !NoteFlags::ExplicitHeight.bits());
          item.spatial_height_gr = None;
        }
        "title" => {
          undo.restore("title", composite_title(old));
          item.title = Some(String::new());
        }
        _ => undo.restore("endDate", old.end_datetime.map(|end| Value::from(calendar_date(end).to_string()))),
      }
    }
  }

  /// The geometry of every changed item on a spatial page, and overlaps where a change moved or resized one.
  fn spatial(&mut self) {
    let mut geometries = Vec::new();
    let mut warnings = Vec::new();
    for (index, (_, item)) in self.items.iter().enumerate() {
      let Some(page) = item.parent_id.as_ref().and_then(|id| self.current(id)) else { continue };
      if item.relationship_to_parent != RelationshipToParent::Child || !is_spatial_page(page) {
        continue;
      }
      let content = self.content(item);
      let members = self.members(content.as_ref());
      let member_refs = members.iter().map(Option::as_ref).collect::<Vec<_>>();
      geometries.push((index, spatial_prefix(item, content.as_ref(), &member_refs).trim_end().to_owned()));
      if !self.moved_on_page.contains(&index) {
        continue;
      }
      let Some(rect) = Rect::of(item, content.as_ref(), &member_refs) else { continue };
      let mut siblings = self.db.item.get_children(&page.id).unwrap_or_default();
      siblings.sort_by(|a, b| compare_orderings(&a.ordering, &b.ordering).cmp(&0));
      for sibling in siblings.into_iter().filter(|sibling| sibling.id != item.id) {
        // Items the chat can't read are left out, so a warning never names one.
        let sibling = self.current(&sibling.id).cloned().unwrap_or_else(|| sibling.clone());
        if !self.access.can_read(self.db, &sibling) {
          continue;
        }
        let sibling_content = self.content(&sibling).filter(|content| self.access.can_read(self.db, content));
        let sibling_members = self.members(sibling_content.as_ref());
        let sibling_refs = sibling_members.iter().map(Option::as_ref).collect::<Vec<_>>();
        let Some(other) = Rect::of(&sibling, sibling_content.as_ref(), &sibling_refs) else { continue };
        if rect.overlaps(&other) {
          let estimate = if rect.estimated || other.estimated { " (text heights are estimates)" } else { "" };
          let label = item_link(sibling_content.as_ref().unwrap_or(&sibling));
          warnings.push(format!("{}: may overlap {label}{estimate}.", self.changed[index].path));
        }
      }
    }
    for (index, geometry) in geometries {
      self.changed[index].geometry = Some(geometry);
    }
    self.warnings.extend(warnings);
  }

  /// What a placement shows, as the changes leave it: itself, or a link's target.
  fn content(&self, item: &Item) -> Option<Item> {
    match item.item_type {
      ItemType::Link => item.link_to.as_ref().and_then(|id| self.current(id)).cloned(),
      _ => Some(item.clone()),
    }
  }

  /// The members of a composite, read as reads see them, as the changes leave them.
  fn members(&self, composite: Option<&Item>) -> Vec<Option<Item>> {
    let Some(composite) = composite.filter(|item| item.item_type == ItemType::Composite) else {
      return Vec::new();
    };
    let mut children = self.db.item.get_children(&composite.id).unwrap_or_default();
    children.sort_by(|a, b| compare_orderings(&a.ordering, &b.ordering).cmp(&0));
    children
      .into_iter()
      .map(|child| {
        let child = self.current(&child.id).cloned().unwrap_or_else(|| child.clone());
        self.content(&child).filter(|content| self.access.can_read(self.db, content))
      })
      .collect()
  }

  fn summary(&self) -> String {
    let items = |count: usize| format!("{count} item{}", if count == 1 { "" } else { "s" });
    match self.pages.as_slice() {
      [(page, count)] => format!("Changed {} in {page}.", items(*count)),
      pages => {
        let total = pages.iter().map(|(_, count)| count).sum::<usize>();
        let parts = pages.iter().map(|(page, count)| format!("{count} in {page}")).collect::<Vec<_>>();
        format!("Changed {}: {}.", items(total), parts.join(", "))
      }
    }
  }
}

/// A note's text as Markdown and the link over the whole note, as a change gives them, and whether the Markdown reads
/// back as the same text. A link that covers all of the text is the note's "url", as add stores one: the two can't be
/// told apart.
///
/// Reads give a note's text as Markdown without escaping it, so a literal `*` or `[` reads back as formatting. Here,
/// where the text is an undo that must restore the note, a note with no marks or links of its own has those
/// characters escaped. One with both is left as reads give it, and said not to be exact.
fn note_parts(note: &Item) -> (String, Option<String>, bool) {
  let text = note.title.clone().unwrap_or_default();
  let urls = note.urls.as_deref().unwrap_or(&[]);
  let whole = match urls {
    [url] if url.start == 0 && url.end == text.encode_utf16().count() as i64 && !text.is_empty() => {
      Some(url.url.clone())
    }
    _ => None,
  };
  let flags = NoteFlags::from_bits_truncate(note.flags.unwrap_or(0));
  if flags.contains(NoteFlags::Code) {
    return (text, whole, true);
  }
  let inline_urls = if whole.is_some() { 0 } else { urls.len() };
  let reads_back = |markdown: &str| {
    let (plain, _, read_urls) = note_inline_text(markdown);
    plain == text && read_urls.len() == inline_urls
  };
  let markdown = match whole {
    Some(_) => note_markdown_with_marks(&Item { urls: Some(Vec::new()), ..note.clone() }),
    None => note_markdown_with_marks(note),
  };
  if reads_back(&markdown) {
    return (markdown, whole, true);
  }
  if note.inline_marks.as_deref().unwrap_or(&[]).is_empty() && inline_urls == 0 {
    let escaped = text
      .chars()
      .flat_map(|ch| if "\\*_[]`~<>!".contains(ch) { vec!['\\', ch] } else { vec![ch] })
      .collect::<String>();
    if reads_back(&escaped) {
      return (escaped, whole, true);
    }
  }
  (markdown, whole, false)
}

fn composite_title(composite: &Item) -> Option<Value> {
  composite.title.clone().filter(|title| !title.is_empty()).map(Value::from)
}

/// A table's columns, or a table-layout page's, for a sort by column.
fn column_specs(item: &Item) -> Vec<ColumnSpec> {
  item
    .table_columns
    .iter()
    .flatten()
    .map(|column| ColumnSpec { name: column.name.clone(), align: column.align.clone(), w: None })
    .collect()
}

fn layout_name(layout: ArrangeAlgorithm) -> &'static str {
  LAYOUTS.iter().find(|(_, known)| *known == layout).map_or("spatial", |(name, _)| *name)
}

fn rating_display(display: Option<RatingType>) -> &'static str {
  let display = display.unwrap_or(RatingType::Star);
  RATING_DISPLAYS.iter().find(|(_, known)| *known == display).map_or("stars", |(name, _)| *name)
}

fn pin_name(pinned: Option<PinnedTo>) -> &'static str {
  PINS.iter().find(|(_, known)| *known == pinned).map_or("none", |(name, _)| *name)
}

/// The day a calendar item is on, as reads give it: in UTC.
fn calendar_date(datetime: i64) -> Date {
  OffsetDateTime::from_unix_timestamp(datetime).map_or(OffsetDateTime::UNIX_EPOCH.date(), |datetime| datetime.date())
}

/// "a note", "an image", "a text item".
fn article(item_type: ItemType) -> &'static str {
  match item_type {
    ItemType::Note => "a note",
    ItemType::Page => "a page",
    ItemType::Table => "a table",
    ItemType::Composite => "a composite",
    ItemType::Rating => "a rating",
    ItemType::Link => "a link",
    ItemType::Divider => "a divider",
    ItemType::File => "a file",
    ItemType::Image => "an image",
    ItemType::Text => "a text item",
    ItemType::Password => "a password",
    ItemType::Placeholder => "an empty cell",
    _ => "this item",
  }
}

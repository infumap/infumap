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
//! layout in one change takes positions for its items in the next. Moves can create and dissolve composites.

mod columns;
mod convert;
mod moves;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use infusdk::item::{ArrangeAlgorithm, DividerDirection, Item, ItemType, NoteFlags, NoteUrl, RelationshipToParent};
use infusdk::util::geometry::Vector;
use infusdk::util::time::unix_now_secs_i64;
use infusdk::util::uid::Uid;
use infusdk::web::WebApiJsonSerializable;
use serde_json::{Map, Value, json};

use super::current::{Holder, PINS, calendar_date, changeable, column_specs, current, note_parts, restorable};
use super::spec::{Change, UpdateCall};
use crate::ai::search_eligibility::is_in_trash;
use crate::storage::db::Db;
use crate::util::ordering::compare_orderings;
use crate::web::routes::command::scope::readable;
use crate::web::routes::command::workspace_tools::Access;
use crate::web::routes::command::workspace_tools::access::{Grant, ancestry};
use crate::web::routes::command::workspace_tools::container_fragments::{item_link, spatial_prefix};
use crate::web::routes::command::workspace_tools::fields::{
  ColumnSpec, Fields, LAYOUTS, MAX_INDENT, MAX_SIZE_BL, NOTE_INDENT_FLAGS, NOTE_INDENT_SHIFT, NOTE_STYLE_FLAGS,
  NoteStyle, Problem, ProblemCode, RATING_DISPLAYS, Report, STYLES, Setting, SettingValue, block_markdown, capitalized,
  has_pinned_bands, layout_without_sort, midday, settings, sort, title,
};
use crate::web::routes::command::workspace_tools::geometry::{Rect, gr, is_spatial_page};
use crate::web::routes::command::workspace_tools::markdown::note_inline_text;
use crate::web::routes::command::workspace_tools::scope_name;
use moves::{GroupMove, Moved, Target};

const MAX_POSITION_BL: f64 = 1000.0;

/// The fields `clear` takes, by the types that have them; `endDate` is for any item on a calendar page.
const CLEARABLE: &[(&str, &[ItemType])] =
  &[("url", &[ItemType::Note]), ("h", &[ItemType::Note]), ("title", &[ItemType::Composite]), ("endDate", &[])];

#[derive(Debug)]
pub struct UpdatePlan {
  /// Only a standalone field rename uses the atomic rename command.
  pub rename_token: Option<String>,
  /// Each existing item changed, as it is and as it will be, in the order the call first changed it.
  pub items: Vec<(Item, Item)>,
  /// Composites made by "below".
  pub created: Vec<Item>,
  /// Composites left empty or with one member.
  pub deleted: Vec<Item>,
  pub changed: Vec<Changed>,
  pub warnings: Vec<String>,
  /// What was changed where, in a line: "Changed 3 items in [Trip](infumap://…)."
  pub summary: String,
}

/// A change made, as the result lists it.
#[derive(Debug)]
pub struct Changed {
  pub path: String,
  pub item_id: Uid,
  /// The change that reverses this one, ready to send back. None for a merged composite or a field rename.
  pub undo: Option<Value>,
  /// "@x,y w×h", as reads give it, for an item on a spatial page.
  pub geometry: Option<String>,
  /// Where a moved item is now: what it is in or attached to.
  pub moved_to: Option<Uid>,
  pub field: Option<String>,
  pub trashed: bool,
}

impl UpdatePlan {
  pub fn result_json(&self) -> Value {
    let changed = self
      .changed
      .iter()
      .map(|changed| {
        let mut entry = json!({ "path": changed.path });
        if changed.trashed {
          entry["trashed"] = Value::Bool(true);
        } else if let Some(moved_to) = &changed.moved_to {
          entry["in"] = Value::String(format!("infumap://{moved_to}"));
        }
        if let Some(name) = &changed.field {
          entry["field"] = Value::String(name.clone());
        }
        if let Some(undo) = &changed.undo {
          entry["undo"] = undo.clone();
        }
        if let Some(geometry) = &changed.geometry {
          entry["geometry"] = Value::String(geometry.clone());
        }
        entry
      })
      .collect::<Vec<_>>();
    let mut result =
      json!({ "version": crate::ai::write_contract::VERSION, "summary": self.summary, "changed": changed });
    if !self.warnings.is_empty() {
      result["warnings"] = json!(self.warnings);
    }
    result
  }
}

pub fn plan(db: &Db, grant: &Grant, call: &UpdateCall) -> Result<UpdatePlan, Vec<Problem>> {
  plan_with(db, grant, |planner| {
    for change in &call.changes {
      planner.change(change);
    }
  })
}

/// Only infumap_work can authorize these items. Reuse the trash move so removing a cell
/// leaves the remaining columns in place, without opening work items to arbitrary updates.
pub(in crate::web::routes::command::workspace_tools) fn plan_work_trash(
  db: &Db,
  grant: &Grant,
  items: &[&Item],
) -> Result<UpdatePlan, String> {
  plan_with(db, grant, |planner| {
    for (i, item) in items.iter().enumerate() {
      if item.item_type != ItemType::Work
        || !grant.writable(db, item)
        || ancestry(db, item).iter().any(|a| a.id == planner.queries_page_id)
      {
        planner.invalid("items", "This work item cannot be removed.");
        return;
      }
      if planner.move_item(&format!("items[{i}]"), item, Target::Trash).is_some() {
        planner.trashed += 1;
      }
    }
  })
  .map_err(|problems| problems[0].message.clone())
}

fn plan_with(db: &Db, grant: &Grant, apply: impl FnOnce(&mut Planner)) -> Result<UpdatePlan, Vec<Problem>> {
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
    access: Access { user_id: grant.user_id, scope: grant.scope, granted: Some(grant.granted) },
    queries_page_id: user.queries_page_id.clone(),
    dock_page_id: user.dock_page_id.clone(),
    home_page_id: user.home_page_id.clone(),
    trash_page_id: user.trash_page_id.clone(),
    natural_aspect: Some(user.default_page_natural_aspect).filter(|aspect| *aspect > 0.0).unwrap_or(2.0),
    problems: Vec::new(),
    working: HashMap::new(),
    touched: Vec::new(),
    created: Vec::new(),
    deleted: HashSet::new(),
    groups: Vec::new(),
    moved_out: HashMap::new(),
    changed: Vec::new(),
    warnings: Vec::new(),
    moved_on_page: Vec::new(),
    pages: Vec::new(),
    moved: Vec::new(),
    trashed: 0,
    rename: None,
  };
  apply(&mut planner);
  if !planner.problems.is_empty() {
    return Err(planner.problems);
  }
  planner.settle_groups();
  planner.spatial();
  // As the client stamps an item it changes.
  let now = unix_now_secs_i64().ok();
  let items = planner
    .touched
    .iter()
    .filter(|id| !planner.deleted.contains(*id))
    .filter_map(|id| {
      let stored = db.item.get(id).ok()?.clone();
      let mut item = planner.working.get(id)?.clone();
      if let Some(now) = now {
        item.last_modified_date = now;
      }
      Some((stored, item))
    })
    .collect::<Vec<_>>();
  let created = planner.created.iter().filter_map(|id| planner.working.get(id).cloned()).collect::<Vec<_>>();
  if let Err(error) = db.item.validate_field_writes(created.iter().chain(items.iter().map(|(_, item)| item))) {
    planner.invalid("changes", error.to_string());
    return Err(planner.problems);
  }
  let deleted = planner.deleted.iter().filter_map(|id| db.item.get(id).ok().cloned()).collect();
  Ok(UpdatePlan {
    summary: planner.summary(),
    rename_token: planner.rename.map(|(token, _)| token),
    items,
    created,
    deleted,
    changed: planner.changed,
    warnings: planner.warnings,
  })
}

/// A change's `undo`, built as its fields are applied.
#[derive(Default)]
struct Undo {
  /// `moveTo` or `trash`, for a move.
  action: Option<(&'static str, Value)>,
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
    if let Some((name, value)) = self.action {
      undo[name] = value;
    }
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
  home_page_id: Uid,
  trash_page_id: Uid,
  /// The user's page shape, for a page a conversion makes, where the UI would use the screen's.
  natural_aspect: f64,
  problems: Vec<Problem>,
  /// Items as the changes so far leave them, those the call creates included.
  working: HashMap<Uid, Item>,
  /// Existing items changed, in the order first changed.
  touched: Vec<Uid>,
  /// Items the call creates, in order.
  created: Vec<Uid>,
  /// Existing items the call deletes.
  deleted: HashSet<Uid>,
  /// Groups items moved out of, and each item that moved out of one, with its group and change's path.
  groups: Vec<GroupMove>,
  moved_out: HashMap<Uid, (Uid, String)>,
  changed: Vec<Changed>,
  warnings: Vec<String>,
  /// The changes that moved or resized an item on a spatial page, or changed what sets its height, by index into
  /// `changed`, whose overlaps are checked.
  moved_on_page: Vec<usize>,
  /// How many items were changed on each page, as (its link, count), in the call's order: moved items by where they
  /// went, and trashed ones counted alone.
  pages: Vec<(String, usize)>,
  moved: Vec<(String, usize)>,
  trashed: usize,
  rename: Option<(String, String)>,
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

  /// An item as the changes so far leave it, or None once deleted.
  fn current(&self, id: &Uid) -> Option<&Item> {
    if self.deleted.contains(id) {
      return None;
    }
    self.working.get(id).or_else(|| self.db.item.get(id).ok())
  }

  /// A parent's children, or its attachments, as the changes so far leave them, in order.
  fn children(&self, parent_id: &Uid, attachments: bool) -> Vec<Item> {
    let stored = match attachments {
      true => self.db.item.get_attachments(parent_id),
      false => self.db.item.get_children(parent_id),
    };
    let mut ids = stored.unwrap_or_default().into_iter().map(|item| item.id.clone()).collect::<Vec<_>>();
    ids.extend(
      self.working.values().filter(|item| item.parent_id.as_ref() == Some(parent_id)).map(|item| item.id.clone()),
    );
    ids.sort();
    ids.dedup();
    let relationship = if attachments { RelationshipToParent::Attachment } else { RelationshipToParent::Child };
    let mut items = ids
      .iter()
      .filter_map(|id| self.current(id))
      .filter(|item| item.parent_id.as_ref() == Some(parent_id) && item.relationship_to_parent == relationship)
      .cloned()
      .collect::<Vec<_>>();
    items.sort_by(|a, b| compare_orderings(&a.ordering, &b.ordering).cmp(&0).then_with(|| a.id.cmp(&b.id)));
    items
  }

  /// Records an item as the changes leave it.
  fn put(&mut self, item: Item) {
    if !self.created.contains(&item.id) && !self.touched.contains(&item.id) {
      self.touched.push(item.id.clone());
    }
    self.working.insert(item.id.clone(), item);
  }

  fn create(&mut self, item: Item) {
    self.created.push(item.id.clone());
    self.working.insert(item.id.clone(), item);
  }

  /// Deletes an item: one the call made is just not made.
  fn delete(&mut self, id: &Uid) {
    match self.created.iter().position(|created| created == id) {
      Some(index) => {
        self.created.remove(index);
        self.working.remove(id);
      }
      None => {
        self.deleted.insert(id.clone());
      }
    }
  }

  /// The item a change names: the item with that id, never a link's target, since a link item is changed through its
  /// own link. Checks that the chat may change it. `restoring` for a change with only `moveTo`, which may take an item
  /// out of the trash: the way a trash's `undo` works. Where it goes is checked as for any move.
  fn resolve(&mut self, id: &Uid, path: &str, restoring: bool) -> Option<Item> {
    let not_found = "No item has this link. Use a link from a read or from an earlier result.";
    let Some(item) = self.current(id).filter(|item| readable(item, self.grant.user_id)) else {
      self.problem(ProblemCode::NotFound, path, not_found);
      return None;
    };
    let item = self.db.item.get(id).ok().unwrap_or(item);
    // An item directly in the trash is outside every scope, which never takes in the trash, and a chat knows its link
    // only from a result or read before it was trashed. Restoring it is how a trash is undone; where it goes must be
    // writable, which `moveTo` checks.
    let in_trash = item.parent_id.as_ref() == Some(&self.trash_page_id);
    let restore = restoring && in_trash;
    if in_trash && !restore {
      self.invalid(
        path,
        format!(
          "{} is in the trash, and items in the trash can't be changed. A change with only \"moveTo\" restores it \
           from the trash.",
          item_link(item)
        ),
      );
      return None;
    }
    if !restore && !self.grant.writable(self.db, item) {
      match (self.grant.visible(self.db, item), self.grant.scope.and_then(scope_name)) {
        (true, _) => {
          self.problem(ProblemCode::OutsideScope, path, self.grant.unwritable_message(self.db, item, "changed"))
        }
        (false, Some(scope)) => self.problem(
          ProblemCode::OutsideScope,
          path,
          format!("This item is outside this chat's scope, {scope}, so it can't be changed. The user can attach it to a message, or send one from its page."),
        ),
        (false, None) => self.problem(ProblemCode::NotFound, path, not_found),
      }
      return None;
    }
    if is_in_trash(self.db, item) && !restore {
      self.invalid(
        path,
        format!(
          "{} is in the trash, inside an item there, and can't be changed. Restore the item it is in.",
          item_link(item)
        ),
      );
      return None;
    }
    if ancestry(self.db, item).iter().any(|ancestor| ancestor.id == self.queries_page_id) {
      self.problem(
        ProblemCode::Protected,
        path,
        "The Chats page and everything in it hold chats and their settings. They can't be changed.",
      );
      return None;
    }
    if item.id == self.dock_page_id {
      self.problem(ProblemCode::Protected, path, "The dock can't be changed.");
      return None;
    }
    // Not even moved or trashed. Where a work item is decides what it reads (the item it's attached to, the cells of
    // its row), so a move would silently change its next answer; trashing a recipe leaves the work items using it
    // broken, where the UI first offers to detach them; and its fields follow rules (shared definitions, read-only
    // answers) that infumap_update doesn't check. What a chat needs to do to one is infumap_work's.
    if item.item_type == ItemType::Work {
      self.problem(
        ProblemCode::Protected,
        path,
        format!(
          "{} is a work item, which infumap_update can't change, move or trash. Use infumap_work: \"run\" for a new \
           answer, or \"detach\" to replace it with its answer, an ordinary item that can then be changed, moved or \
           trashed. Use \"edit\" for a recipe or \"remove\" for work items this chat made.",
          item_link(item)
        ),
      );
      return None;
    }
    if !changeable(item.item_type) {
      self.problem(ProblemCode::Protected, path, format!("{} can't be changed.", capitalized(article(item.item_type))));
      return None;
    }
    Some(self.current(id).cloned().unwrap_or_else(|| item.clone()))
  }

  /// What holds an item, as the changes so far leave it.
  fn holder(&self, item: &Item) -> (Holder, Option<Item>) {
    let parent = item.parent_id.as_ref().and_then(|id| self.current(id)).cloned();
    (Holder::of(item, parent.as_ref()), parent)
  }

  fn change(&mut self, change: &Change) {
    let restoring = change.move_to.is_some() && change.set.is_empty() && change.clear.is_empty();
    let Some(old) = self.resolve(&change.item, &format!("{}.item", change.path), restoring) else { return };
    if let Some(rename) = &change.rename_field {
      self.rename_field(&old, &change.path, rename);
      return;
    }
    let problems_before = self.problems.len();
    // A conversion comes first: "set" is for the item's new type.
    let mut conversion = None;
    let old = match change.convert_to {
      Some(to) => {
        let Some((converted, done)) = self.convert(&change.path, &old, to) else { return };
        conversion = Some(done);
        converted
      }
      None => old,
    };
    let set = Value::Object(change.set.clone());
    let Some(mut fields) = Fields::of(&set, &format!("{}.set", change.path), article(old.item_type), self) else {
      return;
    };
    let mut item = old.clone();
    let mut undo = Undo::default();
    let clears = change.clear.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>();

    // The move comes first: the fields of an item's place in "set" are for where it goes.
    let target = if change.trash { Some(Target::Trash) } else { change.move_to.as_ref().map(Target::To) };
    let mut moved: Option<Moved> = None;
    if let Some(target) = target {
      let Some((landed, info)) = self.move_item(&change.path, &old, target) else { return };
      if info.merged {
        if !change.set.is_empty() || !change.clear.is_empty() {
          self.invalid(
            &change.path,
            "Merging these composites deletes the original composite. Leave out \"set\" and \"clear\".",
          );
          return;
        }
        let page = self.nearest_page(&info.into);
        self.count(&mut Some(()), page);
        self.changed.push(Changed {
          path: change.path.clone(),
          item_id: old.id.clone(),
          undo: None,
          geometry: None,
          moved_to: Some(info.into.clone()),
          field: None,
          trashed: false,
        });
        return;
      }
      item = landed;
      moved = Some(info);
    }
    let (holder, parent) = self.holder(&item);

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
          undo.restore("title", current(&old, "title"));
          item.title = Some(value.trim().to_owned());
        }
      }
      ItemType::Rating => {
        if let Some(value) = fields.integer("value", false, self) {
          match (0..=5).contains(&value) {
            true => {
              undo.restore("value", current(&old, "value"));
              item.rating = Some(value);
            }
            false => self.invalid(&fields.path("value"), "A rating's \"value\" is a whole number from 0 to 5."),
          }
        }
        if let Some(display) = fields.choice("display", RATING_DISPLAYS, false, self) {
          undo.restore("display", current(&old, "display"));
          item.rating_type = Some(display);
        }
      }
      ItemType::Link => {
        if let Some(target) = fields.link("target", false, self) {
          let path = fields.path("target");
          if self.target(&target, &old, &path) {
            undo.restore("target", current(&old, "target"));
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
          undo.restore("title", current(&old, "title"));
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
      match restorable(setting, &old) {
        Some(current) => {
          undo.set.insert(setting.name.to_owned(), current);
        }
        None => no_undo.push(setting.name),
      }
      (setting.apply)(&mut item, value);
    }
    for name in no_undo.into_iter().filter(|_| conversion.is_none()) {
      self.warnings.push(format!(
        "{}: \"{name}\" had no value of its own, only the default the UI shows or one it follows, so the undo can't \
         restore it.",
        change.path
      ));
    }
    let placed = self.place(&mut fields, &old, &mut item, &mut undo, holder, parent.as_ref(), &chosen, &clears);
    self.clear(change, &old, &mut item, &mut undo, holder);
    // An item moved to a spatial page needs a position there, and one moved to a calendar page a date, as add's
    // items do.
    if let Some(moved) = moved.as_ref().filter(|moved| !moved.trashed) {
      let destination = parent.as_ref().map_or_else(String::new, item_link);
      let set_path = format!("{}.set", change.path);
      if holder == Holder::Spatial && !(change.set.contains_key("x") && change.set.contains_key("y")) {
        self.invalid(
          &set_path,
          format!(
            "{destination} is a spatial page: give \"x\" and \"y\" in \"set\", where the item's top left goes, in \
             blocks from the page's top left."
          ),
        );
      }
      if holder == Holder::Calendar && !change.set.contains_key("date") {
        self.invalid(&set_path, format!("{destination} is a calendar page: give \"date\": \"YYYY-MM-DD\" in \"set\"."));
      }
      if moved.placed_in_order && change.set.contains_key("pinned") {
        self.invalid(
          &fields.path("pinned"),
          "\"pinned\" puts the item at the end of its band. Leave out \"position\", \"after\" and \"before\", or \
           leave out \"pinned\": an item put beside a pinned one joins its band.",
        );
      }
    }
    fields.finish(self);
    if self.problems.len() > problems_before {
      return;
    }
    // A moved item's undo takes it back, with the fields its old place needs in place of those for the new one.
    if let Some(back) = moved.as_mut().and_then(|moved| moved.back.take()) {
      const PLACE: [&str; 7] = ["x", "y", "w", "h", "date", "endDate", "pinned"];
      // A size applies only on a spatial page, so its old value goes back only to one.
      let to_spatial = back.set.contains_key("x");
      let kept = |name: &str| !PLACE.contains(&name) || (to_spatial && (name == "w" || name == "h"));
      undo.set.retain(|name, _| kept(name));
      undo.clear.retain(|name| kept(name));
      undo.set.extend(back.set);
      undo.action = Some(back.action);
    }
    // A conversion's undo converts back, with what that wouldn't give back, whatever the fields set.
    if let Some(conversion) = &conversion {
      undo = self.conversion_undo(&change.path, conversion, &item);
    }

    // Overlaps are checked only for an item that moves or may change height, and not when the values given are the
    // ones it has: a read with "fields" gives all of them, so a model sending one back with a single field changed
    // would otherwise be warned about overlaps that were there before.
    let height_inputs = ["text", "style", "indent", "title", "icon", "border", "showTitle", "direction"];
    let given = placed || moved.is_some() || height_inputs.iter().any(|name| change.set.contains_key(*name));
    if holder == Holder::Spatial && given && item.to_api_json().ok() != old.to_api_json().ok() {
      self.moved_on_page.push(self.changed.len());
    }
    let trashed = moved.as_ref().is_some_and(|moved| moved.trashed);
    match &moved {
      Some(_) if trashed => self.trashed += 1,
      Some(_) => {
        let page = self.nearest_page(item.parent_id.as_ref().unwrap_or(&item.id));
        self.count(&mut Some(()), page);
      }
      None => {
        let page = ancestry(self.db, &old).into_iter().skip(1).find(|holder| holder.item_type == ItemType::Page);
        let page = page.map_or_else(|| item_link(&old), item_link);
        self.count(&mut None, page);
      }
    }
    let moved_to = moved.as_ref().filter(|_| !trashed).and_then(|_| item.parent_id.clone());
    self.changed.push(Changed {
      path: change.path.clone(),
      item_id: old.id.clone(),
      undo: Some(undo.json(&old.id)),
      geometry: None,
      moved_to,
      field: moved.and(item.field.clone()),
      trashed,
    });
    self.put(item);
  }

  /// Counts a change for the summary: by the page an item was changed on, or `moved` to.
  fn count(&mut self, moved: &mut Option<()>, page: String) {
    let counts = if moved.is_some() { &mut self.moved } else { &mut self.pages };
    match counts.iter_mut().find(|(known, _)| *known == page) {
      Some((_, count)) => *count += 1,
      None => counts.push((page, 1)),
    }
  }

  /// The nearest page to an item, itself included, as the changes leave them: the page it is on.
  fn nearest_page(&self, id: &Uid) -> String {
    let mut current = self.current(id);
    let mut steps = 0;
    while let Some(item) = current {
      if item.item_type == ItemType::Page || steps > 64 {
        return item_link(item);
      }
      steps += 1;
      current = item.parent_id.as_ref().and_then(|id| self.current(id));
    }
    format!("infumap://{id}")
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
    let new_style = style.unwrap_or(old_style);
    let mut flags = old_flags.bits();
    if let Some(style) = style {
      undo.restore("style", current(old, "style"));
      flags = (flags & !NOTE_STYLE_FLAGS.bits()) | style.flags().bits();
    }
    if let Some(indent) = indent {
      if !(0..=MAX_INDENT).contains(&indent) {
        self.invalid(&fields.path("indent"), format!("\"indent\" is a level from 0 to {MAX_INDENT}."));
      } else if indent > 0 && !new_style.is_list() {
        self.invalid(&fields.path("indent"), "\"indent\" nests list items: it is only for bullet and numbered notes.");
      } else {
        undo.restore("indent", current(old, "indent"));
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
      undo.restore("url", current(old, "url"));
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
      undo.restore("title", current(old, "title"));
      item.title = Some(value);
    }
    let layout = fields.choice("layout", LAYOUTS, false, self);
    if layout.is_some() {
      undo.restore("layout", current(old, "layout"));
    }
    // A change can switch to table layout and configure columns together.
    // The inverse restores the saved columns and sort before switching away.
    if layout == Some(ArrangeAlgorithm::Table) {
      item.arrange_algorithm = layout;
    }
    self.columns(fields, old, item, undo);
    if fields.has("sort") {
      let layout = if fields.has("columns") { item.arrange_algorithm } else { layout.or(item.arrange_algorithm) }
        .unwrap_or(ArrangeAlgorithm::SpatialStretch);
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
    if let Some(layout) = layout {
      item.arrange_algorithm = Some(layout);
    }
  }

  fn table(&mut self, fields: &mut Fields, old: &Item, item: &mut Item, undo: &mut Undo) {
    if let Some(value) = self.title(fields) {
      undo.restore("title", current(old, "title"));
      item.title = Some(value);
    }
    self.columns(fields, old, item, undo);
    let columns = column_specs(item);
    self.sort(fields, old, item, undo, &columns);
  }

  fn sort(&mut self, fields: &mut Fields, old: &Item, item: &mut Item, undo: &mut Undo, columns: &[ColumnSpec]) {
    if let Some(new) = sort(fields, columns, self) {
      match current(old, "sort") {
        Some(old_sort) => {
          undo.set.insert("sort".to_owned(), old_sort);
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
    if super::super::super::work_items::inside_answer(self.db, &target) {
      self.invalid(path, super::super::super::work_items::LINK_INTO_ANSWER);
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
          Holder::Attachment => "This item is an attachment: use moveTo with attachTo and an optional field".to_owned(),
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
    if holder == Holder::Spatial {
      if let Some(x) = x {
        undo.restore("x", current(old, "x"));
        item.spatial_position_gr.get_or_insert(Vector { x: 0, y: 0 }).x = gr(x);
      }
      if let Some(y) = y {
        undo.restore("y", current(old, "y"));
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
        let length = if was_vertical { "h" } else { "w" };
        undo.restore(length, current(old, length));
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
        undo.restore("w", current(old, "w"));
        item.spatial_width_gr = Some(gr(w));
      }
      if let Some(h) = h {
        undo.restore("h", current(old, "h"));
        // The toolbar's "Fixed height".
        if item_type == ItemType::Note {
          item.flags = Some(item.flags.unwrap_or(0) | NoteFlags::ExplicitHeight.bits());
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
        undo.restore("date", current(old, "date"));
        item.datetime = midday(date);
      }
      let new_date = date.unwrap_or(old_date);
      let new_end = if clears.contains(&"endDate") { None } else { end_date.or(old_end) };
      if let Some(end_date) = end_date {
        undo.restore("endDate", current(old, "endDate"));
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
          undo.restore("pinned", current(old, "pinned"));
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
          [] => format!("{} has no optional properties to clear.", capitalized(kind)),
          fields => format!("Only {} can be cleared on {kind}.", fields.join(" and ")),
        };
        self.invalid(path, format!("\"{name}\" can't be cleared: give it a new value in \"set\" instead. {which}"));
        continue;
      }
      match name.as_str() {
        // The note's text and its links stay as they are: `note` dropped only the link over the whole note.
        "url" => undo.restore("url", current(old, "url")),
        "h" => {
          undo.restore("h", current(old, "h"));
          // The height goes with the flag, so the undo of setting "h" leaves the note as it was.
          item.flags = Some(item.flags.unwrap_or(0) & !NoteFlags::ExplicitHeight.bits());
          item.spatial_height_gr = None;
        }
        "title" => {
          undo.restore("title", current(old, "title"));
          item.title = Some(String::new());
        }
        _ => undo.restore("endDate", current(old, "endDate")),
      }
    }
  }

  /// The geometry of every changed item on a spatial page, and overlaps where a change moved or resized one.
  fn spatial(&mut self) {
    let mut geometries = Vec::new();
    let mut warnings = Vec::new();
    for (index, changed) in self.changed.iter().enumerate() {
      let Some(item) = self.current(&changed.item_id).filter(|_| !changed.trashed) else { continue };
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
      for sibling in self.children(&page.id, false).into_iter().filter(|sibling| sibling.id != item.id) {
        // Items the chat can't read are left out, so a warning never names one.
        if !self.access.can_read(self.db, self.db.item.get(&sibling.id).ok().unwrap_or(&sibling)) {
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
    self
      .children(&composite.id, false)
      .into_iter()
      .map(|child| self.content(&child).filter(|content| self.access.can_read(self.db, content)))
      .collect()
  }

  /// "Changed 3 items in [Trip](…); moved 1 item to [Inbox](…); trashed 2 items."
  fn summary(&self) -> String {
    if let Some((_, summary)) = &self.rename {
      return summary.clone();
    }
    let items = |count: usize| format!("{count} item{}", if count == 1 { "" } else { "s" });
    let part = |verb: &str, preposition: &str, pages: &[(String, usize)]| match pages {
      [] => None,
      [(page, count)] => Some(format!("{verb} {} {preposition} {page}", items(*count))),
      pages => {
        let total = pages.iter().map(|(_, count)| count).sum::<usize>();
        let each = pages.iter().map(|(page, count)| format!("{count} {preposition} {page}")).collect::<Vec<_>>();
        Some(format!("{verb} {}: {}", items(total), each.join(", ")))
      }
    };
    let trashed = (self.trashed > 0).then(|| format!("trashed {}", items(self.trashed)));
    let parts = [part("changed", "in", &self.pages), part("moved", "to", &self.moved), trashed];
    let line = parts.into_iter().flatten().collect::<Vec<_>>().join("; ");
    format!("{}.", capitalized(&line))
  }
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

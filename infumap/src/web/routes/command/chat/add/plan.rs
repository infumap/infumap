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

//! An `infumap_add` call resolved against the database into a plan: the items to add, the placeholders they take the
//! place of, and the result for the model. Nothing is written here. Every check that depends on a destination is
//! made here: whether the chat may add there, and whether the call places items the way the destination orders them.

use std::collections::HashMap;

use infusdk::item::work::{WorkFields, WorkInput};
use infusdk::item::{
  ArrangeAlgorithm, DividerDirection, Item, ItemType, NoteFlags, NoteUrl, PinnedTo, RelationshipToParent, TableColumn,
  TableFlags, is_attachments_item_type, is_container_item_type, is_x_sizeable_item_type,
};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::uid::Uid;
use serde_json::{Value, json};

use super::spec::{
  AddCall, Addition, ColumnSpec, Destination, Place, Problem, ProblemCode, Spec, SpecKind, TextSpec, WorkSpec,
};
use crate::ai::search_eligibility::is_in_trash;
use crate::storage::db::Db;
use crate::util::ordering::{compare_orderings, new_ordering, new_ordering_within};
use crate::web::routes::command::chat::container_fragments::{
  Access, children_order, is_tabular, item_link, spatial_prefix,
};
use crate::web::routes::command::chat::fields::{has_pinned_bands, midday};
use crate::web::routes::command::chat::geometry::{Rect, gr, is_spatial_page};
pub use crate::web::routes::command::chat::grant::Grant;
use crate::web::routes::command::chat::grant::ancestry;
use crate::web::routes::command::chat::markdown::note_inline_text;
use crate::web::routes::command::chat::scope_name;
use crate::web::routes::command::scope::{readable, resolve_content};
use crate::web::routes::command::work_items::validate_archetype;

// The client's defaults for new items (the `create` functions in web/src/items), in blocks. A composite takes a note's
// width: the UI only makes one by wrapping an item, and gives it that item's width. The bare constructor's 4 is never
// what a user sees.
const NOTE_WIDTH_BL: i64 = 10;
const PAGE_WIDTH_BL: i64 = 4;
const LINK_WIDTH_BL: i64 = 4;
const LINK_HEIGHT_BL: i64 = 4;
const TABLE_WIDTH_BL: i64 = 11;
const TABLE_HEIGHT_BL: i64 = 6;
const DIVIDER_WIDTH_BL: i64 = 4;
const TEXT_WIDTH_BL: i64 = 8;
const WORK_WIDTH_BL: i64 = 8;
const COMPOSITE_WIDTH_BL: i64 = NOTE_WIDTH_BL;
const PAGE_INNER_WIDTH_BL: i64 = 60;
const PAGE_COLUMN_WIDTH_BL: i64 = 8;
const PAGE_GRID_COLUMNS: i64 = 6;
const PAGE_GRID_CELL_ASPECT: f64 = 1.5;
const PAGE_DOCUMENT_WIDTH_BL: i64 = 30;
const PAGE_JUSTIFIED_ROW_ASPECT: f64 = 7.0;
const PAGE_CALENDAR_DAY_ROW_HEIGHT_BL: f64 = 1.0;
/// The client sorts a new page's children by title, and keeps a new table's in the order given.
const PAGE_DEFAULT_ORDER: &str = "value[ASC]";

#[derive(Debug)]
pub struct AddPlan {
  /// The items to add, each after the item it is in or attached to.
  pub items: Vec<Item>,
  /// Placeholders that items in `items` take the place of, taking their orderings. They are to be removed.
  pub replaced: Vec<Uid>,
  /// Existing items moved into a composite made in their place for items added below them, as they are and as they
  /// will be. Written after `items`, which has the composite.
  pub moved: Vec<(Item, Item)>,
  pub created: Vec<Created>,
  /// Text items whose download failed, which aren't added, nor anything in them or attached to them.
  pub not_added: Vec<NotAdded>,
  pub warnings: Vec<String>,
  /// What was added where, in a line: "Added 3 items to [Trip](infumap://…)."
  pub summary: String,
}

/// An item of the call left out, at its path in the call, and why.
#[derive(Debug)]
pub struct NotAdded {
  pub path: String,
  pub reason: String,
}

/// How much of a downloaded text item's text its result entry gives: enough for a title or a date line, so the model
/// can check what it got and name it, without reading the whole of it into the chat.
const DOWNLOAD_START_CHARS: usize = 300;

/// An item the call creates, as the result lists it. Placeholders for empty cells aren't listed.
#[derive(Debug)]
pub struct Created {
  pub path: String,
  pub item_id: Uid,
  pub item_type: ItemType,
  /// What the item is in, or attached to.
  pub in_id: Uid,
  /// "@x,y w×h", as reads give it, for an item on a spatial page.
  pub geometry: Option<String>,
  /// For a text item downloaded from "fromUrl": where its text came from, after redirects if known.
  pub source: Option<String>,
  /// For a text item once downloaded: the start of its text.
  pub start: Option<String>,
}

impl AddPlan {
  pub fn result_json(&self) -> Value {
    let created = self
      .created
      .iter()
      .map(|created| {
        let mut entry = json!({
          "path": created.path,
          "link": format!("infumap://{}", created.item_id),
          "type": created.item_type.as_str(),
          "in": format!("infumap://{}", created.in_id),
        });
        if let Some(geometry) = &created.geometry {
          entry["geometry"] = Value::String(geometry.clone());
        }
        if let Some(source) = &created.source {
          entry["source"] = Value::String(source.clone());
        }
        if let Some(start) = &created.start {
          entry["start"] = Value::String(start.clone());
        }
        entry
      })
      .collect::<Vec<_>>();
    let mut result = json!({ "summary": self.summary, "created": created });
    if !self.not_added.is_empty() {
      result["notAdded"] =
        self.not_added.iter().map(|not_added| json!({ "path": not_added.path, "reason": not_added.reason })).collect();
    }
    if !self.warnings.is_empty() {
      result["warnings"] = json!(self.warnings);
    }
    result
  }
}

/// The error for a call with problems: the first problem's code, and each problem at its path, with its own code
/// where it differs.
pub fn problems_json(problems: &[Problem]) -> Value {
  let code = problems.first().map_or(ProblemCode::InvalidInput, |problem| problem.code);
  let problems = problems
    .iter()
    .map(|problem| {
      let mut entry = json!({ "path": problem.path, "message": problem.message });
      if problem.code != code {
        entry["code"] = Value::String(problem.code.as_str().to_owned());
      }
      entry
    })
    .collect::<Vec<_>>();
  json!({ "error": code.as_str(), "problems": problems })
}

/// Resolves a call read by `parse_call`. Every problem is reported; with any, nothing is to be added.
pub fn plan(db: &Db, grant: &Grant, call: &AddCall) -> Result<AddPlan, Vec<Problem>> {
  let Some(user) = db.user.get(&grant.user_id.to_owned()) else {
    return Err(vec![problem(ProblemCode::NotFound, "", "The user was not found.")]);
  };
  let mut planner = Planner {
    db,
    grant,
    access: Access { user_id: grant.user_id, scope: grant.scope, granted: Some(grant.granted) },
    queries_page_id: user.queries_page_id.clone(),
    dock_page_id: user.dock_page_id.clone(),
    natural_aspect: Some(user.default_page_natural_aspect).filter(|aspect| *aspect > 0.0).unwrap_or(2.0),
    problems: Vec::new(),
    items: Vec::new(),
    replaced: Vec::new(),
    moved: Vec::new(),
    created: Vec::new(),
    not_added: Vec::new(),
    warnings: Vec::new(),
    given: HashMap::new(),
    slots: HashMap::new(),
    stacked: HashMap::new(),
    added: Vec::new(),
  };
  for addition in &call.additions {
    planner.addition(addition);
  }
  if !planner.problems.is_empty() {
    return Err(planner.problems);
  }
  planner.place_on_spatial_pages();
  let mut summary = planner.summary();
  if !planner.not_added.is_empty() {
    let count = planner.not_added.len();
    summary.push_str(&format!(
      " {count} text item{} not added: {} download failed, as notAdded says.",
      if count == 1 { "" } else { "s" },
      if count == 1 { "its" } else { "their" }
    ));
  }
  Ok(AddPlan {
    summary,
    items: planner.items,
    replaced: planner.replaced,
    moved: planner.moved,
    created: planner.created,
    not_added: planner.not_added,
    warnings: planner.warnings,
  })
}

/// The first `DOWNLOAD_START_CHARS` characters of a text, marked where it is cut.
fn text_start(text: &str) -> String {
  let text = text.trim_start();
  match text.char_indices().nth(DOWNLOAD_START_CHARS) {
    Some((end, _)) => format!("{}…", &text[..end]),
    None => text.to_owned(),
  }
}

fn problem(code: ProblemCode, path: &str, message: impl Into<String>) -> Problem {
  Problem { code, path: path.to_owned(), message: message.into() }
}

/// What holds an item, which decides how it is placed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Holder {
  Spatial,
  Calendar,
  /// A document, list, grid, catalog or justified page.
  Ordered,
  Composite,
  TableRows,
  Attachment,
}

impl Holder {
  fn of_layout(layout: ArrangeAlgorithm) -> Holder {
    match layout {
      ArrangeAlgorithm::SpatialStretch => Holder::Spatial,
      ArrangeAlgorithm::Calendar => Holder::Calendar,
      ArrangeAlgorithm::Table => Holder::TableRows,
      _ => Holder::Ordered,
    }
  }
}

/// Where an item goes.
struct At {
  parent_id: Uid,
  relationship: RelationshipToParent,
  ordering: Vec<u8>,
  holder: Holder,
  /// The width of the composite an item is in, which its members take.
  composite_width_gr: Option<i64>,
  pinned_to: Option<PinnedTo>,
  /// Whether the parent is a list page with pinned bands, which a spec's "pinned" can put the item in.
  pins: bool,
}

/// How items went to a destination, for the summary.
#[derive(Clone, Copy, PartialEq)]
enum Went {
  Into,
  Attached,
  Below,
}

/// An attachment slot of an existing item, as the call leaves it so far.
#[derive(Clone)]
struct Slot {
  ordering: Vec<u8>,
  /// The placeholder an empty slot holds.
  placeholder: Option<Uid>,
}

struct Planner<'a, 'g> {
  db: &'a Db,
  grant: &'g Grant<'g>,
  access: Access<'g>,
  queries_page_id: Uid,
  dock_page_id: Uid,
  natural_aspect: f64,
  problems: Vec<Problem>,
  items: Vec<Item>,
  replaced: Vec<Uid>,
  moved: Vec<(Item, Item)>,
  created: Vec<Created>,
  not_added: Vec<NotAdded>,
  warnings: Vec<String>,
  /// Orderings given out to children of existing containers, so a later addition to the same container places its
  /// items among them.
  given: HashMap<Uid, Vec<Vec<u8>>>,
  /// Attachment slots of existing items, once the call touches them, so later additions see earlier ones.
  slots: HashMap<Uid, Vec<Slot>>,
  /// The composite made for items added below an item, by that item's id, and the item's ordering in it, so a later
  /// addition below the same item goes into the same composite.
  stacked: HashMap<Uid, (Item, Vec<u8>)>,
  /// How many items went to each destination, as (its link, how they went, count), in the call's order.
  added: Vec<(String, Went, usize)>,
}

impl<'a> Planner<'a, '_> {
  fn problem(&mut self, code: ProblemCode, path: &str, message: impl Into<String>) {
    self.problems.push(problem(code, path, message));
  }

  fn invalid(&mut self, path: &str, message: impl Into<String>) {
    self.problem(ProblemCode::InvalidInput, path, message);
  }

  /// Whether a spec is a text item whose download failed, which is then left out and reported. Nothing in it or
  /// attached to it is added either: it has nothing to be in.
  fn skip_failed(&mut self, spec: &Spec) -> bool {
    let Some(reason) = spec.failed_download() else {
      return false;
    };
    self.not_added.push(NotAdded { path: spec.path.clone(), reason: format!("Not added: {reason}.") });
    true
  }

  fn addition(&mut self, addition: &Addition) {
    // With every item's download failed there is nothing to add, so nothing is made for them, such as the composite
    // items below an item go in.
    if !addition.items.is_empty() && addition.items.iter().all(|spec| spec.failed_download().is_some()) {
      for spec in &addition.items {
        self.skip_failed(spec);
      }
      return;
    }
    let (problems, created) = (self.problems.len(), self.created.len());
    let (id, went) = match &addition.at {
      Destination::Into { container, place } => {
        self.into(addition, container, place);
        (container, Went::Into)
      }
      Destination::AttachTo { item, index } => {
        self.attach_to(addition, item, *index);
        (item, Went::Attached)
      }
      Destination::Below { item } => {
        self.below(addition, item);
        (item, Went::Below)
      }
    };
    // With a problem nothing is added, so there is nothing to sum up.
    if self.problems.len() > problems {
      return;
    }
    let Some(destination) =
      self.db.item.get(id).ok().and_then(|item| resolve_content(self.db, item, self.grant.user_id))
    else {
      return;
    };
    let (link, count) = (item_link(destination), self.created.len() - created);
    if count == 0 {
      return;
    }
    match self.added.iter_mut().find(|(known, known_went, _)| *known == link && *known_went == went) {
      Some((_, _, total)) => *total += count,
      None => self.added.push((link, went, count)),
    }
  }

  fn summary(&self) -> String {
    let items = |count: usize| format!("{count} item{}", if count == 1 { "" } else { "s" });
    match self.added.as_slice() {
      [] => "Nothing was added.".to_owned(),
      [(link, Went::Into, count)] => format!("Added {} to {link}.", items(*count)),
      [(link, Went::Attached, count)] => format!("Attached {} to {link}.", items(*count)),
      [(link, Went::Below, count)] => format!("Added {} below {link}.", items(*count)),
      added => {
        let total = added.iter().map(|(_, _, count)| count).sum::<usize>();
        let parts = added
          .iter()
          .map(|(link, went, count)| match went {
            Went::Into => format!("{count} to {link}"),
            Went::Attached => format!("{count} attached to {link}"),
            Went::Below => format!("{count} below {link}"),
          })
          .collect::<Vec<_>>();
        format!("Added {}: {}.", items(total), parts.join(", "))
      }
    }
  }

  /// The item a link in the call names, and what it shows: itself, or a link's target, as reads show targets. Checks
  /// that the chat may use it: the user's, not in the trash, and in the scope or on what the user attached. `write`
  /// for a destination, which is changed; otherwise, for a link's target, the chat need only be able to see it.
  fn resolve(&mut self, id: &Uid, path: &str, write: bool) -> Option<(&'a Item, &'a Item)> {
    let not_found = "No item has this link. Use a link from a read or from an earlier result: an item made in this \
                     call can't be used in the same call.";
    let Some(item) = self.db.item.get(id).ok().filter(|item| readable(item, self.grant.user_id)) else {
      self.problem(ProblemCode::NotFound, path, not_found);
      return None;
    };
    let Some(content) = resolve_content(self.db, item, self.grant.user_id) else {
      self.problem(ProblemCode::NotFound, path, "This link's item was not found.");
      return None;
    };
    if write && !self.writable(content) && self.visible(content) {
      self.problem(ProblemCode::OutsideScope, path, self.grant.unwritable_message(self.db, content, "added to"));
      return None;
    }
    if !self.visible(content) {
      match self.grant.scope.and_then(scope_name) {
        Some(scope) => self.problem(
          ProblemCode::OutsideScope,
          path,
          format!(
            "This item is outside this chat's scope, {scope}, so nothing can be added to it or link to it. The user \
             can attach it to a message, or send one from its page."
          ),
        ),
        None => self.problem(ProblemCode::NotFound, path, not_found),
      }
      return None;
    }
    if is_in_trash(self.db, content) {
      self.invalid(path, format!("{} is in the trash.", item_link(content)));
      return None;
    }
    Some((item, content))
  }

  fn visible(&self, item: &Item) -> bool {
    self.grant.visible(self.db, item)
  }

  fn writable(&self, item: &Item) -> bool {
    self.grant.writable(self.db, item)
  }

  /// The client gives the Queries page and everything in it capabilities that forbid edits, so nothing is added there.
  fn in_queries(&mut self, item: &'a Item, path: &str) -> bool {
    let inside = ancestry(self.db, item).iter().any(|ancestor| ancestor.id == self.queries_page_id);
    if inside {
      self.invalid(
        path,
        "The Queries page and everything in it hold chats and their settings. Nothing can be added there.",
      );
    }
    inside
  }

  fn into(&mut self, addition: &Addition, container_id: &Uid, place: &Place) {
    let path = format!("{}.at.into", addition.path);
    let Some((_, container)) = self.resolve(container_id, &path, true) else {
      return;
    };
    if self.in_queries(container, &path) {
      return;
    }
    let holder = match (container.item_type, container.arrange_algorithm) {
      (ItemType::Page, Some(ArrangeAlgorithm::SingleCell)) => {
        self.invalid(&path, format!("{} shows a single item. Change its layout first.", item_link(container)));
        return;
      }
      (ItemType::Page, Some(layout)) => Holder::of_layout(layout),
      (ItemType::Table, _) => Holder::TableRows,
      (ItemType::Composite, _) => Holder::Composite,
      (item_type, _) => {
        self.invalid(
          &path,
          format!(
            "{} is {}. Items go into a page, table or composite. To attach items to it, use {{\"attachTo\": …}}.",
            item_link(container),
            article(item_type)
          ),
        );
        return;
      }
    };
    let Some((mut after, before, pinned_to)) = self.place(addition, container, holder, place) else {
      return;
    };
    let pins = has_pinned_bands(container, &self.dock_page_id);
    for spec in addition.items.iter().filter(|spec| spec.pinned.is_some()) {
      let path = format!("{}.pinned", spec.path);
      if !pins {
        self.invalid(&path, format!("\"pinned\" is for items in a list page, and {} isn't one.", item_link(container)));
      } else if *place != Place::End {
        self.invalid(
          &path,
          "\"pinned\" puts the item at the end of its band. Leave out \"position\", \"after\" and \"before\", or leave \
           out \"pinned\": an item put beside a pinned one joins its band.",
        );
      }
    }
    for spec in &addition.items {
      self.check_placement(spec, container, holder);
      let ordering = new_ordering_within(after.as_ref(), before.as_ref());
      self.given.entry(container.id.clone()).or_default().push(ordering.clone());
      after = Some(ordering.clone());
      self.build(
        spec,
        At {
          parent_id: container.id.clone(),
          relationship: RelationshipToParent::Child,
          ordering,
          holder,
          composite_width_gr: container.spatial_width_gr.filter(|_| holder == Holder::Composite),
          pinned_to,
          pins,
        },
      );
    }
    if holder == Holder::TableRows {
      self.warn_hidden_cells(&addition.items, container);
    }
  }

  /// Directly below an item, in one composite: the item's, or a new one made in the item's place, with the item first
  /// in it, as dropping an item on the bottom of another does in the client (mouseUpHandler_moving_
  /// hitboxAttachToComposite).
  fn below(&mut self, addition: &Addition, anchor_id: &Uid) {
    let path = format!("{}.at.below", addition.path);
    let Some(anchor) =
      self.db.item.get(anchor_id).ok().filter(|item| readable(item, self.grant.user_id) && self.visible(item))
    else {
      self.problem(
        ProblemCode::NotFound,
        &path,
        "No item has this link. Use a link from a read or from an earlier result: an item made in this call can't be \
         used in the same call.",
      );
      return;
    };
    if !self.writable(anchor) {
      self.problem(ProblemCode::OutsideScope, &path, self.grant.unwritable_message(self.db, anchor, "added below"));
      return;
    }
    if is_in_trash(self.db, anchor) {
      self.invalid(&path, format!("{} is in the trash.", item_link(anchor)));
      return;
    }
    if self.in_queries(anchor, &path) {
      return;
    }
    if anchor.item_type == ItemType::Composite {
      self.invalid(&path, format!("{} is a composite. To add items to it, use {{\"into\": …}}.", item_link(anchor)));
      return;
    }
    let parent = anchor.parent_id.as_ref().and_then(|id| self.db.item.get(id).ok());
    let stacks = match parent {
      _ if anchor.relationship_to_parent != RelationshipToParent::Child => None,
      Some(parent) if parent.item_type == ItemType::Composite => Some((parent, true)),
      Some(parent) if parent.item_type == ItemType::Page => match parent.arrange_algorithm {
        Some(ArrangeAlgorithm::Calendar | ArrangeAlgorithm::SingleCell | ArrangeAlgorithm::Table) | None => None,
        Some(_) => Some((parent, false)),
      },
      _ => None,
    };
    let Some((parent, in_composite)) = stacks else {
      self.invalid(
        &path,
        format!(
          "{} isn't on a page or in a composite. Items stack below items on spatial, document and other ordered \
           pages, and in composites; not in tables, calendars or attachments.",
          item_link(anchor)
        ),
      );
      return;
    };
    for spec in addition.items.iter().filter(|spec| spec.pinned.is_some()) {
      self.invalid(
        &format!("{}.pinned", spec.path),
        "\"pinned\" is for items in a list page. Items below an item go in a composite with it.",
      );
    }
    let (composite, after) = match (in_composite, self.stacked.get(&anchor.id)) {
      (true, _) => (parent.clone(), anchor.ordering.clone()),
      (false, Some((composite, ordering))) => (composite.clone(), ordering.clone()),
      (false, None) => {
        // The composite takes the item's place, pin and width included; members take a composite's width. An item
        // with no width of its own gets CompositeFns.create's, not COMPOSITE_WIDTH_BL, which is for composites added.
        let width = anchor.spatial_width_gr.filter(|_| is_x_sizeable_item_type(anchor.item_type));
        let mut composite = Item::new_composite(
          &parent.id,
          anchor.ordering.clone(),
          anchor.spatial_position_gr.clone().unwrap_or(Vector { x: 0, y: 0 }),
          width.unwrap_or(4 * GRID_SIZE),
          RelationshipToParent::Child,
        );
        composite.owner_id = self.grant.user_id.to_owned();
        composite.pinned_to = anchor.pinned_to;
        // A pin and a group place an item in its parent, so they go when it leaves (moveToNewParent).
        let mut moved = anchor.clone();
        moved.parent_id = Some(composite.id.clone());
        moved.ordering = new_ordering();
        moved.spatial_position_gr = Some(Vector { x: 0, y: 0 });
        moved.pinned_to = None;
        moved.group_id = None;
        let after = moved.ordering.clone();
        self.given.entry(composite.id.clone()).or_default().push(after.clone());
        self.items.push(composite.clone());
        self.moved.push((anchor.clone(), moved));
        self.stacked.insert(anchor.id.clone(), (composite.clone(), after.clone()));
        (composite, after)
      }
    };
    // Directly below: before whatever follows the item, its other members and earlier additions alike.
    let next = self
      .db
      .item
      .get_children(&composite.id)
      .unwrap_or_default()
      .into_iter()
      .map(|child| child.ordering.clone())
      .chain(self.given.get(&composite.id).into_iter().flatten().cloned())
      .filter(|ordering| compare_orderings(ordering, &after) > 0)
      .min_by(|a, b| compare_orderings(a, b).cmp(&0));
    let mut after = Some(after);
    for spec in &addition.items {
      self.check_placement(spec, &composite, Holder::Composite);
      let ordering = new_ordering_within(after.as_ref(), next.as_ref());
      self.given.entry(composite.id.clone()).or_default().push(ordering.clone());
      after = Some(ordering.clone());
      self.build(
        spec,
        At {
          parent_id: composite.id.clone(),
          relationship: RelationshipToParent::Child,
          ordering,
          holder: Holder::Composite,
          composite_width_gr: composite.spatial_width_gr,
          pinned_to: None,
          pins: false,
        },
      );
    }
  }

  /// The orderings new children go between, and the pinned band they join, for a place in a container.
  #[allow(clippy::type_complexity)]
  fn place(
    &mut self,
    addition: &Addition,
    container: &'a Item,
    holder: Holder,
    place: &Place,
  ) -> Option<(Option<Vec<u8>>, Option<Vec<u8>>, Option<PinnedTo>)> {
    let path = format!("{}.at", addition.path);
    let mut orderings = self
      .db
      .item
      .get_children(&container.id)
      .unwrap_or_default()
      .into_iter()
      .map(|child| child.ordering.clone())
      .chain(self.given.get(&container.id).into_iter().flatten().cloned())
      .collect::<Vec<_>>();
    orderings.sort_by(|a, b| compare_orderings(a, b).cmp(&0));
    let unordered = match holder {
      Holder::Spatial => Some("is a spatial page: items go where their \"x\" and \"y\" put them, so"),
      Holder::Calendar => Some("is a calendar page: items go on the day of their \"date\", so"),
      _ => None,
    };
    let sort = children_order(container).filter(|order| order.starts_with("sorted"));
    let anchor_id = match place {
      Place::End => return Some((orderings.last().cloned(), None, None)),
      Place::After(anchor) | Place::Before(anchor) => Some(anchor),
      Place::Start => None,
    };
    if let Some(unordered) = unordered {
      self.invalid(
        &path,
        format!("{} {unordered} \"position\", \"after\" and \"before\" don't apply.", item_link(container)),
      );
      return None;
    }
    let Some(anchor_id) = anchor_id else {
      if let Some(sort) = sort {
        self.sorted(&path, container, &sort);
        return None;
      }
      return Some((None, orderings.first().cloned(), None));
    };
    let anchor_path = format!("{path}.{}", if matches!(place, Place::After(_)) { "after" } else { "before" });
    let anchor = self.anchor(container, anchor_id, &anchor_path)?;
    // A list page keeps its pinned bands in manual order whatever its sort, and an item put beside a pinned one joins
    // its band, as a drop in a band does in the client (placeItemsInListPageBand).
    let bands = has_pinned_bands(container, &self.dock_page_id);
    let pinned_to = anchor.pinned_to.filter(|_| bands);
    if let Some(sort) = sort.filter(|_| pinned_to.is_none()) {
      self.sorted(&anchor_path, container, &sort);
      return None;
    }
    let index = orderings.iter().position(|ordering| *ordering == anchor.ordering)?;
    Some(match place {
      Place::After(_) => (Some(anchor.ordering.clone()), orderings.get(index + 1).cloned(), pinned_to),
      _ => (index.checked_sub(1).map(|index| orderings[index].clone()), Some(anchor.ordering.clone()), pinned_to),
    })
  }

  fn sorted(&mut self, path: &str, container: &Item, sort: &str) {
    self.invalid(
      path,
      format!("{} is {sort}, so its sort decides where items show. Leave out the position.", item_link(container)),
    );
  }

  /// The child of `container` an anchor names: the child itself, or a link to it, since reads give a link's target.
  fn anchor(&mut self, container: &'a Item, anchor_id: &Uid, path: &str) -> Option<&'a Item> {
    let matches = self
      .db
      .item
      .get_children(&container.id)
      .unwrap_or_default()
      .into_iter()
      .filter(|child| {
        (child.id == *anchor_id || (child.item_type == ItemType::Link && child.link_to.as_ref() == Some(anchor_id)))
          && readable(child, self.grant.user_id)
          && self.visible(child)
      })
      .collect::<Vec<_>>();
    match matches.as_slice() {
      [anchor] => Some(anchor),
      [] => {
        let document = container.arrange_algorithm == Some(ArrangeAlgorithm::Document);
        self.problem(
          ProblemCode::NotFound,
          path,
          format!(
            "This item isn't in {}. \"after\" and \"before\" take an item in the container, by its link from a read.{}",
            item_link(container),
            if document { " Read a document page with \"blockLinks\": true to get a link for each block." } else { "" }
          ),
        );
        None
      }
      matches => {
        self.problem(
          ProblemCode::AmbiguousAnchor,
          path,
          format!(
            "{} shows this item {} times: the item and links to it. Use an item next to it as the anchor.",
            item_link(container),
            matches.len()
          ),
        );
        None
      }
    }
  }

  /// Whether an item added to an existing container is placed the way the container places items. The checks for
  /// items in containers created by the call were made when it was read.
  fn check_placement(&mut self, spec: &Spec, container: &Item, holder: Holder) {
    let link = item_link(container);
    for (name, value) in [("x", spec.x), ("y", spec.y), ("w", spec.w), ("h", spec.h)] {
      if value.is_none() || holder == Holder::Spatial {
        continue;
      }
      let why = match holder {
        Holder::Composite => format!("{link} is a composite, which stacks its items in order"),
        Holder::TableRows => format!("{link} is a table: a row has no position, rows show in the table's order"),
        Holder::Calendar => format!("{link} is a calendar page, which places items by \"date\""),
        _ => format!("{link} shows its items in order"),
      };
      self.invalid(&format!("{}.{name}", spec.path), format!("{why}. x, y, w and h are only for spatial pages."));
    }
    if holder == Holder::Spatial && (spec.x.is_none() || spec.y.is_none()) {
      self.invalid(
        &spec.path,
        format!(
          "{link} is a spatial page: give each item \"x\" and \"y\", where its top left goes, in blocks from the \
           page's top left."
        ),
      );
    }
    match holder {
      Holder::Calendar if spec.date.is_none() => {
        self.invalid(&spec.path, format!("{link} is a calendar page: give each item \"date\": \"YYYY-MM-DD\"."))
      }
      Holder::Calendar => {}
      _ => {
        for (name, value) in [("date", spec.date), ("endDate", spec.end_date)] {
          if value.is_some() {
            self.invalid(
              &format!("{}.{name}", spec.path),
              format!("\"{name}\" is only for items on a calendar page, and {link} isn't one."),
            );
          }
        }
      }
    }
    if spec.vertical() && holder != Holder::Spatial {
      self.invalid(
        &format!("{}.direction", spec.path),
        format!("{link} isn't a spatial page. Only a divider on a spatial page can be vertical."),
      );
    }
    if holder == Holder::Composite && matches!(spec.kind, SpecKind::Composite { .. }) {
      self.invalid(
        &format!("{}.type", spec.path),
        format!("{link} is a composite, and a composite can't hold a composite. Add the items themselves."),
      );
    }
    if holder != Holder::TableRows {
      for (index, _) in spec.attachments.iter().enumerate().filter(|(_, attachment)| attachment.is_none()) {
        self.invalid(
          &format!("{}.attachments[{index}]", spec.path),
          format!("null leaves a table cell empty, and {link} isn't a table, so this item isn't a row."),
        );
      }
    }
  }

  fn attach_to(&mut self, addition: &Addition, item_id: &Uid, index: Option<usize>) {
    let path = format!("{}.at.attachTo", addition.path);
    let Some((given, item)) = self.resolve(item_id, &path, true) else {
      return;
    };
    if self.in_queries(item, &path) {
      return;
    }
    if !is_attachments_item_type(item.item_type) {
      self.invalid(
        &path,
        format!(
          "{} is {}, which can't have attachments. Notes, pages, tables, files, images and text items can.",
          item_link(item),
          article(item.item_type)
        ),
      );
      return;
    }
    // The table a row is in: a row's attachments are its cells. A link in a table shows its target as the row.
    let table = [given, item].into_iter().find_map(|row| {
      (row.relationship_to_parent == RelationshipToParent::Child)
        .then(|| row.parent_id.as_ref().and_then(|id| self.db.item.get(id).ok()))
        .flatten()
        .filter(|parent| is_tabular(parent))
    });
    let mut slots = self.slots.remove(&item.id).unwrap_or_else(|| self.existing_slots(item));
    let index_path = format!("{}.at.index", addition.path);
    // A row's slots are its columns, so a failed item leaves its column empty. Elsewhere attachments leave no gaps,
    // so the items after it take its place.
    let mut skipped = 0;
    for (offset, spec) in addition.items.iter().enumerate() {
      if self.skip_failed(spec) {
        if table.is_none() {
          skipped += 1;
        }
        continue;
      }
      let slot = index.map(|index| index + offset - skipped);
      let ordering = match (table, slot) {
        (Some(table), None) => {
          self.invalid(
            &index_path,
            format!(
              "{} is a row of {}, where a row's attachments are its cells, so \"index\" is required: the column's \
               attachment number, from the Columns line of a read of the table.",
              item_link(item),
              item_link(table)
            ),
          );
          break;
        }
        (Some(table), Some(slot)) => {
          if slot >= visible_columns(table).saturating_sub(1) {
            self.warnings.push(format!(
              "{}: {} shows {} columns, so attachment {slot} of a row is hidden.",
              spec.path,
              item_link(table),
              visible_columns(table)
            ));
          }
          match slots.get(slot) {
            Some(Slot { placeholder: Some(_), .. }) => self.fill(&mut slots, slot),
            Some(_) => {
              let column = table
                .table_columns
                .iter()
                .flatten()
                .nth(slot + 1)
                .map(|column| column.name.trim())
                .filter(|name| !name.is_empty())
                .map_or_else(|| format!("column {}", slot + 2), |name| format!("the {name} column"));
              self.problem(
                ProblemCode::OccupiedCell,
                &index_path,
                format!(
                  "Attachment {slot} of {} is {column} of {}, which isn't empty. A table cell can only be filled when \
                   it is empty.",
                  item_link(item),
                  item_link(table)
                ),
              );
              continue;
            }
            None => {
              // As a drop on a cell past a row's last attachment, placeholders fill the slots up to it.
              while slots.len() < slot {
                let ordering = new_ordering_within(slots.last().map(|slot| &slot.ordering), None);
                let mut placeholder = Item::new_placeholder(&item.id, ordering.clone());
                placeholder.owner_id = self.grant.user_id.to_owned();
                slots.push(Slot { ordering, placeholder: Some(placeholder.id.clone()) });
                self.items.push(placeholder);
              }
              self.append(&mut slots)
            }
          }
        }
        (None, None) => self.append(&mut slots),
        (None, Some(slot)) if slot > slots.len() => {
          self.invalid(
            &index_path,
            format!(
              "{} has {} attachments, so \"index\" can be at most {}. Outside a table row, attachments leave no gaps.",
              item_link(item),
              slots.len(),
              slots.len()
            ),
          );
          break;
        }
        (None, Some(slot)) if slot == slots.len() => self.append(&mut slots),
        (None, Some(slot)) if slots[slot].placeholder.is_some() => self.fill(&mut slots, slot),
        // An occupied slot: the item goes in before it, moving the later attachments along, as a drop does.
        (None, Some(slot)) => {
          let before = slots.get(slot).map(|slot| slot.ordering.clone());
          let after = slot.checked_sub(1).map(|index| slots[index].ordering.clone());
          let ordering = new_ordering_within(after.as_ref(), before.as_ref());
          slots.insert(slot, Slot { ordering: ordering.clone(), placeholder: None });
          ordering
        }
      };
      self.build(
        spec,
        At {
          parent_id: item.id.clone(),
          relationship: RelationshipToParent::Attachment,
          ordering,
          holder: Holder::Attachment,
          composite_width_gr: None,
          pinned_to: None,
          pins: false,
        },
      );
    }
    self.slots.insert(item.id.clone(), slots);
  }

  fn existing_slots(&self, item: &Item) -> Vec<Slot> {
    let mut attachments = self.db.item.get_attachments(&item.id).unwrap_or_default();
    attachments.sort_by(|a, b| compare_orderings(&a.ordering, &b.ordering).cmp(&0).then_with(|| a.id.cmp(&b.id)));
    attachments
      .into_iter()
      .map(|attachment| Slot {
        ordering: attachment.ordering.clone(),
        placeholder: (attachment.item_type == ItemType::Placeholder).then(|| attachment.id.clone()),
      })
      .collect()
  }

  fn append(&mut self, slots: &mut Vec<Slot>) -> Vec<u8> {
    let ordering = new_ordering_within(slots.last().map(|slot| &slot.ordering), None);
    slots.push(Slot { ordering: ordering.clone(), placeholder: None });
    ordering
  }

  /// The ordering of an empty slot's placeholder, which the new item takes the place of.
  fn fill(&mut self, slots: &mut [Slot], slot: usize) -> Vec<u8> {
    let placeholder = slots[slot].placeholder.take().expect("an empty slot");
    let planned = self.items.len();
    self.items.retain(|item| item.id != placeholder);
    if self.items.len() == planned {
      self.replaced.push(placeholder);
    }
    slots[slot].ordering.clone()
  }

  /// A row with more attachments than its table shows columns has the extras hidden. Natively allowed, so a warning.
  fn warn_hidden_cells(&mut self, rows: &[Spec], table: &Item) {
    let visible = visible_columns(table);
    for row in rows.iter().filter(|row| row.attachments.len() + 1 > visible) {
      self.warnings.push(format!(
        "{}: {} shows {visible} columns, so this row's attachments after the first {} are hidden.",
        row.path,
        item_link(table),
        visible.saturating_sub(1)
      ));
    }
  }

  fn build(&mut self, spec: &Spec, at: At) {
    if self.skip_failed(spec) {
      return;
    }
    let row = at.holder == Holder::TableRows;
    let position = match at.holder {
      Holder::Spatial => Vector { x: gr(spec.x.unwrap_or(0.0)), y: gr(spec.y.unwrap_or(0.0)) },
      _ => Vector { x: 0, y: 0 },
    };
    // Members of a composite take its width, but for pages, which keep their own up to the composite's.
    let width = |default_bl: i64| match at.composite_width_gr {
      Some(width) if !matches!(spec.kind, SpecKind::Page(_)) => width,
      Some(width) => (default_bl * GRID_SIZE).min(width),
      None => spec.w.map_or(default_bl * GRID_SIZE, gr),
    };
    let parent_id = &at.parent_id;
    let relationship = at.relationship.clone();
    let ordering = at.ordering.clone();
    let mut item = match &spec.kind {
      SpecKind::Note(note) => {
        // A code note's text is code, so * and [ are kept as they are.
        let (text, marks, mut urls) = match note.flags().contains(NoteFlags::Code) {
          true => (note.text.clone(), Vec::new(), Vec::new()),
          false => note_inline_text(&note.text),
        };
        if let Some(url) = &note.url {
          if !urls.is_empty() {
            self.invalid(
              &format!("{}.url", spec.path),
              "\"url\" links the whole note, so its text can't have links of its own. Leave out the [text](…) \
               links, or the \"url\".",
            );
          }
          urls = vec![NoteUrl { start: 0, end: text.encode_utf16().count() as i64, url: url.clone() }];
        }
        let mut item =
          Item::new_note(parent_id, ordering, position, width(NOTE_WIDTH_BL), relationship, &text, note.flags(), None);
        item.inline_marks = Some(marks);
        item.urls = Some(urls);
        item
      }
      SpecKind::Page(page) => {
        let columns = match &page.columns {
          Some(columns) => table_columns(columns, None),
          None => {
            vec![TableColumn { width_gr: PAGE_COLUMN_WIDTH_BL * GRID_SIZE, name: "Title".to_owned(), align: None }]
          }
        };
        let column_count = columns.len() as i64;
        let order = page.sort.map_or_else(|| PAGE_DEFAULT_ORDER.to_owned(), |sort| sort.order_children_by());
        let mut item = Item::new_page(
          Some(parent_id),
          ordering,
          position,
          width(PAGE_WIDTH_BL),
          relationship,
          &page.title,
          &order,
          0,
          0,
          0,
          self.natural_aspect,
          PAGE_INNER_WIDTH_BL * GRID_SIZE,
          page.layout,
          PAGE_GRID_COLUMNS,
          PAGE_GRID_CELL_ASPECT,
          PAGE_DOCUMENT_WIDTH_BL,
          PAGE_JUSTIFIED_ROW_ASPECT,
          PAGE_CALENDAR_DAY_ROW_HEIGHT_BL,
          columns,
          column_count,
        );
        set_default_popup(&mut item);
        item
      }
      SpecKind::Composite { title, .. } => {
        let mut item = Item::new_composite(parent_id, ordering, position, width(COMPOSITE_WIDTH_BL), relationship);
        if let Some(title) = title {
          item.title = Some(title.clone());
        }
        item
      }
      SpecKind::Table(table) => {
        let width_gr = width(TABLE_WIDTH_BL);
        let columns = table_columns(&table.columns, Some(width_gr));
        let column_count = columns.len() as i64;
        // Column names are given, so the header shows them. Rows wrap, as tables made from chat Markdown do.
        Item::new_table(
          parent_id,
          ordering,
          position,
          width_gr,
          spec.h.map_or(TABLE_HEIGHT_BL * GRID_SIZE, gr),
          relationship,
          &table.title,
          TableFlags::ShowColHeader | TableFlags::WrapRows,
          columns,
          column_count,
          &table.sort.map(|sort| sort.order_children_by()).unwrap_or_default(),
        )
      }
      SpecKind::Rating { value, display } => {
        Item::new_rating(parent_id, ordering, position, relationship, *value, *display)
      }
      SpecKind::Link { target } => {
        let Some((_, target)) = self.resolve(target, &format!("{}.target", spec.path), false) else {
          return;
        };
        Item::new_link(
          parent_id,
          ordering,
          position,
          width(LINK_WIDTH_BL),
          LINK_HEIGHT_BL * GRID_SIZE,
          relationship,
          &target.id,
        )
      }
      // Made horizontal, with its length as its width; the direction setting turns it, swapping the two.
      SpecKind::Divider => Item::new_divider(
        parent_id,
        ordering,
        position,
        if spec.vertical() { spec.h.map_or(DIVIDER_WIDTH_BL * GRID_SIZE, gr) } else { width(DIVIDER_WIDTH_BL) },
        GRID_SIZE,
        relationship,
        DividerDirection::Horizontal,
      ),
      SpecKind::Text(text) => {
        let mut item = Item::new_text(
          parent_id,
          ordering,
          position,
          width(TEXT_WIDTH_BL),
          relationship,
          &text.title,
          text.mime_type,
          text.text.len() as i64,
        );
        item.id = text.id.clone();
        item
      }
      SpecKind::Work(work) => {
        let Some(fields) = self.work_fields(spec, work, &at.relationship) else {
          return;
        };
        let mut item = Item::new_work(parent_id, ordering, position, width(WORK_WIDTH_BL), relationship, fields);
        item.title = work.title.clone();
        item.owner_id = self.grant.user_id.to_owned();
        if work.archetype.is_some()
          && let Err(e) = validate_archetype(self.db, &item)
        {
          self.invalid(&format!("{}.archetype", spec.path), e.message().to_owned());
        }
        item
      }
    };
    for (setting, value) in &spec.settings {
      (setting.apply)(&mut item, value);
    }
    if let (SpecKind::Note(_), Some(h)) = (&spec.kind, spec.h) {
      // The toolbar's "Fixed height".
      item.flags = Some(item.flags.unwrap_or(0) | NoteFlags::ExplicitHeight.bits());
      item.spatial_height_gr = Some(gr(h));
    }
    item.owner_id = self.grant.user_id.to_owned();
    item.pinned_to = at.pinned_to;
    if let Some(pinned) = spec.pinned {
      match at.pins {
        true => item.pinned_to = pinned,
        // Only a page made in this call gets here: one that exists was checked with its place.
        false if at.holder == Holder::Ordered => self.invalid(
          &format!("{}.pinned", spec.path),
          "\"pinned\" is for items in a list page, and this page isn't one.",
        ),
        false => {}
      }
    }
    if at.holder == Holder::Calendar
      && let Some(date) = spec.date
    {
      item.datetime = midday(date);
      item.end_datetime = spec.end_date.filter(|end_date| *end_date > date).map(midday);
    }
    let id = item.id.clone();
    let composite_width_gr = item.spatial_width_gr;
    let (source, start) = match &spec.kind {
      SpecKind::Text(TextSpec { from_url: Some(from_url), final_url, text, .. }) => {
        let start = (!text.is_empty()).then(|| text_start(text));
        (Some(final_url.clone().unwrap_or_else(|| from_url.clone())), start)
      }
      _ => (None, None),
    };
    self.created.push(Created {
      path: spec.path.clone(),
      item_id: id.clone(),
      item_type: item.item_type,
      in_id: parent_id.clone(),
      geometry: None,
      source,
      start,
    });
    self.items.push(item);

    match &spec.kind {
      SpecKind::Page(page) => {
        self.build_children(
          &page.items,
          &id,
          Holder::of_layout(page.layout),
          None,
          page.layout == ArrangeAlgorithm::List,
        );
        if let Some(columns) = &page.columns {
          self.warn_hidden_new_cells(&page.items, columns.len(), &page.title);
        }
      }
      SpecKind::Composite { items, .. } => {
        self.build_children(items, &id, Holder::Composite, composite_width_gr, false)
      }
      SpecKind::Table(table) => {
        self.build_children(&table.items, &id, Holder::TableRows, None, false);
        self.warn_hidden_new_cells(&table.items, table.columns.len(), &table.title);
      }
      _ => {}
    }
    let mut ordering: Option<Vec<u8>> = None;
    for (index, attachment) in spec.attachments.iter().enumerate() {
      let next = new_ordering_within(ordering.as_ref(), None);
      ordering = Some(next.clone());
      match attachment {
        // A failed cell of a row is left empty, so the cells after it stay in their columns. With none after it,
        // there is nothing to keep in place, and an empty cell at the end would only show as a hatched box.
        Some(attachment) if row && self.skip_failed(attachment) => {
          let later = spec.attachments[index + 1..]
            .iter()
            .any(|later| later.as_ref().is_none_or(|later| later.failed_download().is_none()));
          if later {
            let mut placeholder = Item::new_placeholder(&id, next);
            placeholder.owner_id = self.grant.user_id.to_owned();
            self.items.push(placeholder);
          }
        }
        Some(attachment) => self.build(
          attachment,
          At {
            parent_id: id.clone(),
            relationship: RelationshipToParent::Attachment,
            ordering: next,
            holder: Holder::Attachment,
            composite_width_gr: None,
            pinned_to: None,
            pins: false,
          },
        ),
        None => {
          let mut placeholder = Item::new_placeholder(&id, next);
          placeholder.owner_id = self.grant.user_id.to_owned();
          self.items.push(placeholder);
        }
      }
    }
  }

  /// A work item's fields from its spec, with each link checked as one the chat may see and given as its target's id,
  /// so a link item stands for what it links to. None, with the problems reported, if anything is wrong.
  fn work_fields(&mut self, spec: &Spec, work: &WorkSpec, relationship: &RelationshipToParent) -> Option<WorkFields> {
    let mut ok = true;
    let archetype_id = match &work.archetype {
      None => None,
      Some(id) => {
        let path = format!("{}.archetype", spec.path);
        let found = match self.resolve(id, &path, false) {
          Some((_, content)) if content.item_type == ItemType::Work => Some(content.id.clone()),
          Some((_, content)) => {
            self.invalid(&path, format!("{} is not a work item.", item_link(content)));
            None
          }
          None => None,
        };
        ok &= found.is_some();
        found
      }
    };
    let mut inputs = Vec::new();
    for (index, input) in work.inputs.iter().flatten().enumerate() {
      let path = format!("{}.inputs[{index}]", spec.path);
      let container = |planner: &mut Self, id: &Uid, field: &str| -> Option<Uid> {
        let path = format!("{path}.{field}");
        let (_, content) = planner.resolve(id, &path, false)?;
        if !is_container_item_type(content.item_type) {
          planner.invalid(&path, format!("{} is not a page, table or composite.", item_link(content)));
          return None;
        }
        Some(content.id.clone())
      };
      let resolved = match input {
        WorkInput::Attached if relationship != &RelationshipToParent::Attachment => {
          self.invalid(
            &path,
            "{\"attached\": true} reads the item a work item is attached to, and this one isn't attached to one. \
             Add it with \"attachTo\", or name what it reads with \"item\".",
          );
          None
        }
        WorkInput::Parent if relationship != &RelationshipToParent::Child => {
          self.invalid(
            &path,
            "{\"parent\": true} reads the container a work item is in, and this one is attached to an item.",
          );
          None
        }
        WorkInput::Attached | WorkInput::Parent => Some(input.clone()),
        WorkInput::Item(id) => {
          self.resolve(id, &format!("{path}.item"), false).map(|(_, content)| WorkInput::Item(content.id.clone()))
        }
        WorkInput::Children(id) => container(self, id, "children").map(WorkInput::Children),
        WorkInput::Column { table_id, index } => {
          container(self, table_id, "column").map(|table_id| WorkInput::Column { table_id, index: *index })
        }
      };
      match resolved {
        Some(input) => inputs.push(input),
        None => ok = false,
      }
    }
    ok.then(|| WorkFields {
      archetype_id,
      instruction: work.instruction.clone(),
      shape: work.shape.clone(),
      inputs: work.inputs.as_ref().map(|_| inputs),
      model: None,
      run: None,
    })
  }

  fn build_children(
    &mut self,
    specs: &[Spec],
    parent_id: &Uid,
    holder: Holder,
    composite_width_gr: Option<i64>,
    pins: bool,
  ) {
    let mut ordering: Option<Vec<u8>> = None;
    for spec in specs {
      let next = new_ordering_within(ordering.as_ref(), None);
      ordering = Some(next.clone());
      self.build(
        spec,
        At {
          parent_id: parent_id.clone(),
          relationship: RelationshipToParent::Child,
          ordering: next,
          holder,
          composite_width_gr,
          pinned_to: None,
          pins,
        },
      );
    }
  }

  fn warn_hidden_new_cells(&mut self, rows: &[Spec], columns: usize, title: &str) {
    for row in rows.iter().filter(|row| row.attachments.len() + 1 > columns) {
      self.warnings.push(format!(
        "{}: {} has {columns} columns, so this row's attachments after the first {} are hidden.",
        row.path,
        Value::String(title.to_owned()),
        columns.saturating_sub(1)
      ));
    }
  }

  /// Gives each item placed on a spatial page its geometry, and warns where one may overlap another. Heights are the
  /// read tools' estimates; an overlap only warns, since a false failure would cost the model a call.
  fn place_on_spatial_pages(&mut self) {
    let planned = self.items.iter().map(|item| (&item.id, item)).collect::<HashMap<_, _>>();
    let mut planned_children = HashMap::<&Uid, Vec<&Item>>::new();
    for item in &self.items {
      if item.relationship_to_parent == RelationshipToParent::Child
        && let Some(parent_id) = &item.parent_id
      {
        planned_children.entry(parent_id).or_default().push(item);
      }
    }
    let content = |item: &'a Item| match item.item_type {
      ItemType::Link => item.link_to.as_ref().and_then(|id| self.db.item.get(id).ok()),
      _ => Some(item),
    };
    // The members of a composite, read as reads see them.
    let members = |composite: Option<&Item>| -> Vec<Option<&Item>> {
      let Some(composite) = composite.filter(|item| item.item_type == ItemType::Composite) else {
        return Vec::new();
      };
      match planned_children.get(&composite.id) {
        Some(children) => children.iter().map(|child| Some(*child)).collect(),
        None => {
          let mut children = self.db.item.get_children(&composite.id).unwrap_or_default();
          children.sort_by(|a, b| compare_orderings(&a.ordering, &b.ordering).cmp(&0));
          children.into_iter().map(|child| self.access.content(self.db, child)).collect()
        }
      }
    };
    let mut pages = Vec::<(&Item, Vec<(usize, Rect)>)>::new();
    let mut geometries = Vec::new();
    for (index, created) in self.created.iter().enumerate() {
      let item = planned[&created.item_id];
      let page = match item.relationship_to_parent {
        RelationshipToParent::Child => {
          planned.get(&created.in_id).copied().or_else(|| self.db.item.get(&created.in_id).ok())
        }
        _ => None,
      };
      let Some(page) = page.filter(|page| is_spatial_page(page)) else {
        continue;
      };
      // A link's target is in the database: links in the call target existing items.
      let item_content = match item.item_type {
        ItemType::Link => item.link_to.as_ref().and_then(|id| self.db.item.get(id).ok()),
        _ => Some(item),
      };
      let item_members = members(item_content);
      geometries.push((index, spatial_prefix(item, item_content, &item_members).trim_end().to_owned()));
      let Some(rect) = Rect::of(item, item_content, &item_members) else {
        continue;
      };
      match pages.iter_mut().find(|(known, _)| known.id == page.id) {
        Some((_, rects)) => rects.push((index, rect)),
        None => pages.push((page, vec![(index, rect)])),
      }
    }
    let mut warnings = Vec::new();
    for (page, rects) in &pages {
      // Items the chat can't read are left out, so a warning never names one.
      let existing = match planned.contains_key(&page.id) {
        true => Vec::new(),
        false => self
          .db
          .item
          .get_children(&page.id)
          .unwrap_or_default()
          .into_iter()
          .filter(|child| self.access.can_read(self.db, child))
          .filter_map(|child| {
            let child_content = content(child).filter(|content| self.access.can_read(self.db, content));
            let rect = Rect::of(child, child_content, &members(child_content))?;
            Some((item_link(child_content.unwrap_or(child)), rect))
          })
          .collect::<Vec<_>>(),
      };
      for (position, (index, rect)) in rects.iter().enumerate() {
        let path = &self.created[*index].path;
        let earlier = rects[..position].iter().map(|(other, rect)| (self.created[*other].path.clone(), rect));
        for (label, other) in existing.iter().map(|(label, rect)| (label.clone(), rect)).chain(earlier) {
          if rect.overlaps(other) {
            let estimate = if rect.estimated || other.estimated { " (text heights are estimates)" } else { "" };
            warnings.push(format!("{path}: may overlap {label}{estimate}."));
          }
        }
      }
    }
    for (index, geometry) in geometries {
      self.created[index].geometry = Some(geometry);
    }
    self.warnings.extend(warnings);
  }
}

/// How many of a table's columns show.
pub fn visible_columns(table: &Item) -> usize {
  let columns = table.table_columns.as_ref().map_or(1, Vec::len);
  table.number_of_visible_columns.map_or(columns, |count| count.max(1) as usize).min(columns.max(1))
}

/// Columns as stored. Widths not given share what the given ones leave of `total_gr`, a table's width, or are a new
/// page's column width when there is no total.
fn table_columns(columns: &[ColumnSpec], total_gr: Option<i64>) -> Vec<TableColumn> {
  let given = columns.iter().filter_map(|column| column.w).map(gr).sum::<i64>();
  let open = columns.iter().filter(|column| column.w.is_none()).count() as i64;
  let shared = match total_gr {
    Some(total) if open > 0 => ((total - given) / open).max(GRID_SIZE),
    _ => PAGE_COLUMN_WIDTH_BL * GRID_SIZE,
  };
  columns
    .iter()
    .map(|column| TableColumn { width_gr: column.w.map_or(shared, gr), name: column.name.clone(), align: column.align })
    .collect()
}

/// The default popup of a new page, as the client sets it once it knows the page's shape
/// (applyAutoPageAspectToNewPage), and the default popup of a table cell.
fn set_default_popup(page: &mut Item) {
  let inner_width_gr = page.inner_spatial_width_gr.unwrap_or(PAGE_INNER_WIDTH_BL * GRID_SIZE) as f64;
  let aspect = page.natural_aspect.unwrap_or(2.0);
  let grid = GRID_SIZE as f64;
  page.default_popup_position_gr = Some(Vector {
    x: ((inner_width_gr / 2.0) / grid).round() as i64 * GRID_SIZE,
    y: ((inner_width_gr / aspect) * 0.4 / grid).round() as i64 * GRID_SIZE,
  });
  let width_candidate = ((inner_width_gr / 2.0) / grid).floor() * grid;
  let height_candidate = (((inner_width_gr / aspect) / 2.0) / grid).floor() * grid;
  let width_candidate_2 = (height_candidate * aspect / grid).floor() * grid;
  page.default_popup_width_gr = Some(width_candidate.min(width_candidate_2) as i64);
  page.default_cell_popup_position_norm = Some(Vector { x: 0.5, y: 0.5 });
  page.default_cell_popup_width_norm = Some(0.6);
}

fn article(item_type: ItemType) -> String {
  let name = item_type.as_str();
  let vowel = name.starts_with(['a', 'e', 'i', 'o', 'u']);
  format!("{} {name}", if vowel { "an" } else { "a" })
}

#[cfg(test)]
mod tests {
  use super::super::spec::parse_call;
  use super::*;
  use crate::web::routes::command::chat::container_fragments::readable_children_in_display_order;
  use crate::web::routes::command::chat::grant::pages_below;
  use crate::web::routes::command::scope::test_db::TestDb;
  use crate::web::routes::command::scope::{ResolvedScope, resolve_item_scope};
  use infusdk::web::WebApiJsonSerializable;
  use std::collections::HashSet;

  fn link(id: &Uid) -> String {
    format!("infumap://{id}")
  }

  /// In a chat limited to the home page, so to everything below it, with every page below it granted, so it may
  /// write anywhere below it.
  fn run(t: &TestDb, call: Value) -> Result<AddPlan, Vec<Problem>> {
    let home = resolve_item_scope(&t.db, &t.user_id, std::slice::from_ref(&t.home_id)).unwrap();
    run_with(t, Some(&home), &pages_below(&t.db, &t.home_id), call)
  }

  fn run_with(
    t: &TestDb,
    scope: Option<&ResolvedScope>,
    granted: &HashSet<Uid>,
    call: Value,
  ) -> Result<AddPlan, Vec<Problem>> {
    let call = parse_call(&call).unwrap_or_else(|problems| panic!("{problems:?}"));
    plan(&t.db, &Grant { user_id: &t.user_id, scope, granted }, &call)
  }

  fn planned(result: Result<AddPlan, Vec<Problem>>) -> AddPlan {
    result.unwrap_or_else(|problems| panic!("{problems:#?}"))
  }

  /// Each problem as (code, path, message).
  fn problems(result: Result<AddPlan, Vec<Problem>>) -> Vec<(ProblemCode, String, String)> {
    match result {
      Ok(plan) => panic!("expected problems, got {plan:#?}"),
      Err(problems) => problems.into_iter().map(|problem| (problem.code, problem.path, problem.message)).collect(),
    }
  }

  /// Applies a plan as step 5 will, so display order can be checked.
  async fn write(t: &mut TestDb, plan: &AddPlan) {
    for id in &plan.replaced {
      t.db.item.remove(id).await.unwrap();
    }
    for item in &plan.items {
      t.db.item.add(item.clone()).await.unwrap();
    }
  }

  fn titles(t: &TestDb, container: &Uid) -> Vec<String> {
    let access = Access { user_id: &t.user_id, scope: None, granted: None };
    let container = t.db.item.get(container).unwrap();
    readable_children_in_display_order(&t.db, &access, container)
      .unwrap()
      .into_iter()
      .map(|child| child.title.clone().unwrap_or_default())
      .collect()
  }

  async fn arranged(t: &mut TestDb, parent: &Uid, title: &str, layout: ArrangeAlgorithm, order: &str) -> Uid {
    let id = t.page(parent, title).await;
    let mut page = t.db.item.get(&id).unwrap().clone();
    page.arrange_algorithm = Some(layout);
    page.order_children_by = Some(order.to_owned());
    t.db.item.update(&page).await.unwrap();
    id
  }

  async fn table(t: &mut TestDb, parent: &Uid, title: &str, columns: &[&str]) -> Uid {
    let columns = columns
      .iter()
      .map(|name| TableColumn { width_gr: 4 * GRID_SIZE, name: (*name).to_owned(), align: None })
      .collect::<Vec<_>>();
    let count = columns.len() as i64;
    let item = Item::new_table(
      parent,
      vec![],
      Vector { x: 0, y: 0 },
      12 * GRID_SIZE,
      6 * GRID_SIZE,
      RelationshipToParent::Child,
      title,
      TableFlags::None,
      columns,
      count,
      "",
    );
    t.add(item).await
  }

  async fn placed_note(t: &mut TestDb, page: &Uid, text: &str, x: i64, y: i64, w: i64) -> Uid {
    t.note_with(page, text, |item| {
      item.spatial_position_gr = Some(Vector { x: x * GRID_SIZE, y: y * GRID_SIZE });
      item.spatial_width_gr = Some(w * GRID_SIZE);
    })
    .await
  }

  #[tokio::test]
  async fn items_are_built_as_the_client_builds_them() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let target = t.page(&home, "Budget").await;
    let result = planned(run(
      &t,
      json!({"additions": [{"at": {"into": link(&home)}, "items": [
        {"type": "composite", "x": 24, "y": 2, "w": 12, "items": [
          {"type": "note", "text": "Kyoto options", "style": "heading2"},
          {"type": "note", "text": "Two inns, **both** with [breakfast](https://example.com/b)."}]},
        {"type": "table", "title": "Inns", "x": 24, "y": 7, "w": 15, "h": 4,
          "columns": [{"name": "Inn"}, {"name": "Rating", "align": "center", "w": 3}, {"name": "Website"}],
          "items": [
            {"type": "note", "text": "Kyoto Inn", "attachments": [{"type": "rating", "value": 4},
              {"type": "note", "text": "kyotoinn.example", "url": "https://kyotoinn.example"}]},
            {"type": "note", "text": "Gion House", "attachments": [null, {"type": "note", "text": "gion.example"}]}]},
        {"type": "page", "title": "Steps", "layout": "list", "sort": "manual", "x": 2, "y": 20,
          "items": [{"type": "note", "text": "First"}, {"type": "divider"}, {"type": "link", "target": link(&target)}]},
        {"type": "page", "title": "Topics", "layout": "grid", "x": 8, "y": 20}]}]}),
    ));
    let by_id = result.items.iter().map(|item| (item.id.clone(), item)).collect::<HashMap<_, _>>();
    let created = |path: &str| by_id[&result.created.iter().find(|created| created.path == path).unwrap().item_id];

    // Every item is the user's, comes after what holds it, and is valid as stored.
    for (index, item) in result.items.iter().enumerate() {
      assert_eq!(item.owner_id, t.user_id);
      let parent = item.parent_id.as_ref().unwrap();
      assert!(*parent == home || result.items[..index].iter().any(|earlier| earlier.id == *parent));
      let json = item.to_api_json().unwrap();
      assert_eq!(Item::from_api_json(&json).unwrap().id, item.id, "{json:?}");
    }
    // The placeholder for the empty cell is built but not listed.
    assert_eq!(result.items.len(), 15);
    assert_eq!(result.created.len(), 14);

    let composite = created("additions[0].items[0]");
    assert_eq!(composite.spatial_position_gr, Some(Vector { x: 24 * GRID_SIZE, y: 2 * GRID_SIZE }));
    assert_eq!(composite.spatial_width_gr, Some(12 * GRID_SIZE));
    let heading = created("additions[0].items[0].items[0]");
    assert_eq!(heading.flags, Some(NoteFlags::Heading2.bits()));
    assert_eq!(heading.spatial_width_gr, Some(12 * GRID_SIZE), "members take the composite's width");
    let text = created("additions[0].items[0].items[1]");
    assert_eq!(text.title.as_deref(), Some("Two inns, both with breakfast."));
    assert_eq!(text.inline_marks, Some(vec![10, 14, 1]));
    assert_eq!(text.urls.as_ref().unwrap()[0].url, "https://example.com/b");
    assert!(compare_orderings(&heading.ordering, &text.ordering) < 0);

    let inns = created("additions[0].items[1]");
    assert_eq!(inns.spatial_height_gr, Some(4 * GRID_SIZE));
    assert_eq!(inns.flags, Some((TableFlags::ShowColHeader | TableFlags::WrapRows).bits()));
    assert_eq!(inns.order_children_by.as_deref(), Some(""), "a new table is in manual order");
    let widths = inns.table_columns.as_ref().unwrap().iter().map(|column| column.width_gr).collect::<Vec<_>>();
    assert_eq!(widths, [6 * GRID_SIZE, 3 * GRID_SIZE, 6 * GRID_SIZE], "unset widths share what is left");
    assert_eq!(inns.table_columns.as_ref().unwrap()[1].align, Some(infusdk::item::TableColumnAlign::Center));
    let rating = created("additions[0].items[1].items[0].attachments[0]");
    assert_eq!((rating.rating, rating.relationship_to_parent.clone()), (Some(4), RelationshipToParent::Attachment));
    let website = created("additions[0].items[1].items[0].attachments[1]");
    assert_eq!(website.urls.as_ref().unwrap()[0].end, 16);
    let gion = created("additions[0].items[1].items[1]");
    let gion_cells = result.items.iter().filter(|item| item.parent_id.as_ref() == Some(&gion.id)).collect::<Vec<_>>();
    assert_eq!(
      gion_cells.iter().map(|item| item.item_type).collect::<Vec<_>>(),
      [ItemType::Placeholder, ItemType::Note]
    );
    assert!(compare_orderings(&gion_cells[0].ordering, &gion_cells[1].ordering) < 0);

    let steps = created("additions[0].items[2]");
    assert_eq!(steps.arrange_algorithm, Some(ArrangeAlgorithm::List));
    assert_eq!(steps.order_children_by.as_deref(), Some(""));
    assert_eq!(steps.spatial_width_gr, Some(PAGE_WIDTH_BL * GRID_SIZE));
    assert_eq!(created("additions[0].items[2].items[1]").spatial_width_gr, Some(DIVIDER_WIDTH_BL * GRID_SIZE));
    assert_eq!(created("additions[0].items[2].items[2]").link_to.as_ref(), Some(&target));
    assert_eq!(created("additions[0].items[3]").order_children_by.as_deref(), Some("value[ASC]"));

    // Geometry for items on the spatial page, in the form reads use; none inside the list page.
    let json = result.result_json();
    let entries = json["created"].as_array().unwrap();
    assert_eq!(entries[0]["path"], "additions[0].items[0]");
    // A heading (1.45), a gap (0.15) and a line of text (1), rounded up to half a block.
    assert_eq!(entries[0]["geometry"], "@24,2 12×~3");
    assert_eq!(entries[0]["in"], link(&home));
    assert_eq!(entries[3]["geometry"], "@24,7 15×4");
    let in_list = entries.iter().find(|entry| entry["path"] == "additions[0].items[2].items[0]").unwrap();
    assert!(in_list.get("geometry").is_none());
    assert!(json.get("warnings").is_none(), "{json}");
    assert_eq!(json["summary"], format!("Added 14 items to [test](infumap://{home})."));

    write(&mut t, &result).await;
    assert_eq!(titles(&t, &steps.id), ["First", "", ""]);
  }

  #[tokio::test]
  async fn ordered_destinations_take_a_position_and_sorted_ones_refuse_it() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let list = arranged(&mut t, &home, "Chapters", ArrangeAlgorithm::List, "").await;
    let one = t.note(&list, "One", RelationshipToParent::Child).await;
    let three = t.note(&list, "Three", RelationshipToParent::Child).await;
    let call = |at: Value, texts: &[&str]| json!({"additions": [{"at": at, "items": texts.iter().map(|text| json!({"type": "note", "text": text})).collect::<Vec<_>>()}]});
    let result = planned(run(&t, call(json!({"into": link(&list), "after": link(&one)}), &["Two", "Two and a half"])));
    write(&mut t, &result).await;
    let result = planned(run(&t, call(json!({"into": link(&list), "position": "start"}), &["Zero"])));
    write(&mut t, &result).await;
    let result = planned(run(&t, call(json!({"into": link(&list), "before": link(&three)}), &["Before three"])));
    write(&mut t, &result).await;
    let result = planned(run(&t, call(json!({"into": link(&list)}), &["Four"])));
    write(&mut t, &result).await;
    assert_eq!(titles(&t, &list), ["Zero", "One", "Two", "Two and a half", "Before three", "Three", "Four"]);

    // Two additions to one place in a call: the second goes after the first.
    let result = planned(run(
      &t,
      json!({"additions": [
        {"at": {"into": link(&list), "after": link(&one)}, "items": [{"type": "note", "text": "A"}]},
        {"at": {"into": link(&list)}, "items": [{"type": "note", "text": "Five"}]},
        {"at": {"into": link(&list)}, "items": [{"type": "note", "text": "Six"}]}]}),
    ));
    write(&mut t, &result).await;
    assert_eq!(titles(&t, &list)[1..3], ["One", "A"]);
    assert_eq!(titles(&t, &list)[8..], ["Five", "Six"]);

    // A sorted page decides where items go, except in a pinned band, which keeps its manual order.
    let sorted = arranged(&mut t, &home, "Hotels", ArrangeAlgorithm::List, "value[ASC]").await;
    let pinned = t.note_with(&sorted, "Pinned", |item| item.pinned_to = Some(PinnedTo::Top)).await;
    let plain = t.note(&sorted, "Plain", RelationshipToParent::Child).await;
    let found = problems(run(&t, call(json!({"into": link(&sorted), "after": link(&plain)}), &["x"])));
    assert_eq!(found[0].1, "additions[0].at.after");
    assert!(found[0].2.contains("is sorted by title A→Z, so its sort decides where items show"), "{found:?}");
    let found = problems(run(&t, call(json!({"into": link(&sorted), "position": "start"}), &["x"])));
    assert_eq!(found[0].1, "additions[0].at");
    let result = planned(run(&t, call(json!({"into": link(&sorted), "before": link(&pinned)}), &["Zed"])));
    assert_eq!(result.items[0].pinned_to, Some(PinnedTo::Top));
    write(&mut t, &result).await;
    let result = planned(run(&t, call(json!({"into": link(&sorted), "position": "end"}), &["Alpha"])));
    write(&mut t, &result).await;
    assert_eq!(titles(&t, &sorted), ["Zed", "Pinned", "Alpha", "Plain"]);

    // Spatial and calendar pages place items by position and date.
    let found = problems(run(&t, call(json!({"into": link(&home), "position": "start"}), &["x"])));
    assert!(found[0].2.contains("is a spatial page"), "{found:?}");
    let found = problems(run(&t, call(json!({"into": link(&home)}), &["x"])));
    assert_eq!(found[0].1, "additions[0].items[0]");
    assert!(found[0].2.contains("give each item \"x\" and \"y\""), "{found:?}");
    let calendar = arranged(&mut t, &home, "Trip", ArrangeAlgorithm::Calendar, "").await;
    let found = problems(run(&t, call(json!({"into": link(&calendar)}), &["x"])));
    assert!(found[0].2.contains("give each item \"date\""), "{found:?}");
    let result = planned(run(
      &t,
      json!({"additions": [{"at": {"into": link(&calendar)}, "items": [
        {"type": "note", "text": "Flight", "date": "2026-03-14"},
        {"type": "note", "text": "Kyoto", "date": "2026-03-15", "endDate": "2026-03-18"},
        {"type": "note", "text": "Day trip", "date": "2026-03-16", "endDate": "2026-03-16"}]}]}),
    ));
    // 2026-03-14 12:00 UTC.
    let midday = 1773489600;
    assert_eq!((result.items[0].datetime, result.items[0].end_datetime), (midday, None));
    assert_eq!(result.items[1].end_datetime, Some(midday + 4 * 24 * 60 * 60));
    assert_eq!(result.items[2].end_datetime, None, "a range of one day is a date");

    // Fields that don't apply where an item goes are refused, saying why.
    let found = problems(run(
      &t,
      json!({"additions": [{"at": {"into": link(&list)}, "items": [
        {"type": "note", "text": "x", "x": 1, "y": 2, "date": "2026-01-01"},
        {"type": "note", "text": "y", "attachments": [null]}]}]}),
    ));
    let paths = found.iter().map(|(_, path, _)| path.as_str()).collect::<Vec<_>>();
    assert_eq!(
      paths,
      [
        "additions[0].items[0].x",
        "additions[0].items[0].y",
        "additions[0].items[0].date",
        "additions[0].items[1].attachments[0]"
      ]
    );
    assert!(found[0].2.contains("shows its items in order"), "{found:?}");
  }

  #[tokio::test]
  async fn destinations_and_targets_must_be_the_chats_to_use() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let inside = t.page(&home, "Inside").await;
    let outside = t.page(&home, "Outside").await;
    let nested = table(&mut t, &outside, "Nested", &["Name"]).await;
    let note = t.note(&inside, "A note", RelationshipToParent::Child).await;
    let scope = t.scope_hiding(&[&inside], &[]).await;
    let none = HashSet::new();
    let into = |id: &Uid| json!({"additions": [{"at": {"into": link(id)}, "items": [{"type": "note", "text": "x"}]}]});

    // In scope, but a scope doesn't let a chat write: only what the user gave it.
    let found = problems(run_with(&t, Some(&scope), &none, into(&inside)));
    assert_eq!(found[0].0, ProblemCode::OutsideScope);
    assert!(found[0].2.contains(&format!("[Inside](infumap://{inside}) is none of these")), "{found:?}");
    assert!(run_with(&t, Some(&scope), &HashSet::from([inside.clone()]), into(&inside)).is_ok());
    let found = problems(run_with(&t, Some(&scope), &none, into(&outside)));
    assert_eq!(found[0].0, ProblemCode::OutsideScope);
    assert!(found[0].2.contains("the collection \"Scope\""), "{found:?}");
    // Given to the chat, outside its scope: the item and what is on it, up to the pages inside it.
    let attached = HashSet::from([outside.clone()]);
    assert!(run_with(&t, Some(&scope), &attached, into(&outside)).is_ok());
    assert!(run_with(&t, Some(&scope), &attached, into(&nested)).is_ok());
    let on_outside = t.note(&outside, "On outside", RelationshipToParent::Child).await;
    let attach =
      |id: &Uid| json!({"additions": [{"at": {"attachTo": link(id)}, "items": [{"type": "note", "text": "x"}]}]});
    assert!(run_with(&t, Some(&scope), &attached, attach(&on_outside)).is_ok());
    let inner = t.page(&outside, "Inner").await;
    let inner_table = table(&mut t, &inner, "Deeper", &["Name"]).await;
    for deeper in [&inner, &inner_table] {
      let found = problems(run_with(&t, Some(&scope), &attached, into(deeper)));
      assert_eq!((found[0].0, found[0].1.as_str()), (ProblemCode::OutsideScope, "additions[0].at.into"));
      assert!(found[0].2.contains("only what is directly on such a page"), "{found:?}");
      assert!(found[0].2.contains(&format!("[Inner](infumap://{inner}) is none of these")), "{found:?}");
    }
    // Seen, though not changed: an item deeper in an attached page can be linked to.
    let link_to_inner = json!({"additions": [{"at": {"into": link(&outside)}, "items": [{"type": "link", "target": link(&inner_table)}]}]});
    assert!(run_with(&t, Some(&scope), &attached, link_to_inner).is_ok());
    // Attaching the inner page, or a table on its own, lets the chat add to it.
    assert!(run_with(&t, Some(&scope), &HashSet::from([inner.clone()]), into(&inner_table)).is_ok());
    assert!(run_with(&t, Some(&scope), &HashSet::from([inner_table.clone()]), into(&inner_table)).is_ok());
    assert!(run_with(&t, Some(&scope), &HashSet::from([inner_table.clone()]), into(&inner)).is_err());
    // A link target is checked the same way.
    let found = problems(run_with(
      &t,
      Some(&scope),
      &HashSet::from([inside.clone()]),
      json!({"additions": [{"at": {"into": link(&inside)}, "items": [{"type": "link", "target": link(&outside)}]}]}),
    ));
    assert_eq!((found[0].0, found[0].1.as_str()), (ProblemCode::OutsideScope, "additions[0].items[0].target"));

    let found = problems(run(&t, into(&"0123456789abcdef0123456789abcdef".to_owned())));
    assert_eq!((found[0].0, found[0].1.as_str()), (ProblemCode::NotFound, "additions[0].at.into"));
    let found = problems(run(&t, into(&note)));
    assert!(found[0].2.contains("is a note. Items go into a page, table or composite"), "{found:?}");
    // Outside the home page, but attached, which doesn't get past the trash or the Queries page.
    let only = |id: &Uid| HashSet::from([id.clone()]);
    let trashed = t.page(&t.trash_id.clone(), "Old").await;
    let found = problems(run_with(&t, None, &only(&trashed), into(&trashed)));
    assert!(found[0].2.contains("is in the trash"), "{found:?}");
    let queries = t.db.user.get(&t.user_id).unwrap().queries_page_id.clone();
    let found = problems(run_with(&t, None, &only(&queries), into(&queries)));
    assert!(found[0].2.contains("The Queries page"), "{found:?}");
    let chat = t.note(&queries, "A chat", RelationshipToParent::Child).await;
    let found = problems(run_with(
      &t,
      None,
      &only(&queries),
      json!({"additions": [{"at": {"attachTo": link(&chat)}, "items": [{"type": "note", "text": "x"}]}]}),
    ));
    assert!(found[0].2.contains("The Queries page"), "{found:?}");

    // A chat that reads everything writes the same way: to what it was given, and not to the pages inside it.
    let found = problems(run_with(&t, None, &none, into(&inside)));
    assert_eq!(found[0].0, ProblemCode::OutsideScope);
    assert_eq!(
      found[0].2,
      format!(
        "This chat can change only what is directly on a page a user message was sent from, on an item the user \
         attached, or on a page this chat made. [Inside](infumap://{inside}) is none of these. The user can send a \
         message from it, or attach it to one."
      )
    );
    assert!(run_with(&t, None, &only(&inside), into(&inside)).is_ok());
    assert!(run_with(&t, None, &only(&outside), into(&nested)).is_ok());
    assert!(run_with(&t, None, &only(&home), into(&inside)).is_err());

    // A link as the destination is its target, as reads show it.
    let to_inside = t.link(&home, &inside).await;
    let result = planned(run(&t, into(&to_inside)));
    assert_eq!(result.items[0].parent_id.as_ref(), Some(&inside));
    let result = planned(run(
      &t,
      json!({"additions": [{"at": {"attachTo": link(&to_inside)}, "items": [{"type": "rating", "value": 2}]}]}),
    ));
    assert_eq!(result.items[0].parent_id.as_ref(), Some(&inside));

    // A composite holds no composites, and can't have attachments.
    let composite = t
      .non_note(&inside, "", |item| {
        item.item_type = ItemType::Composite;
        item.order_children_by = Some(String::new());
      })
      .await;
    let found = problems(run(
      &t,
      json!({"additions": [
        {"at": {"into": link(&composite)}, "items": [{"type": "composite", "items": [{"type": "note", "text": "x"}]}]},
        {"at": {"attachTo": link(&composite)}, "items": [{"type": "note", "text": "x"}]}]}),
    ));
    assert_eq!(found[0].1, "additions[0].items[0].type");
    assert!(found[1].2.contains("is a composite, which can't have attachments"), "{found:?}");
  }

  #[tokio::test]
  async fn anchors_are_children_or_links_to_them_and_must_be_one() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let document = arranged(&mut t, &home, "Doc", ArrangeAlgorithm::Document, "").await;
    let elsewhere = t.note(&home, "Elsewhere", RelationshipToParent::Child).await;
    let shown = t.note(&home, "Shown twice", RelationshipToParent::Child).await;
    let linked = t.link(&document, &elsewhere).await;
    t.link(&document, &shown).await;
    t.link(&document, &shown).await;
    let after = |anchor: &Uid| json!({"additions": [{"at": {"into": link(&document), "after": link(anchor)}, "items": [{"type": "note", "text": "x"}]}]});
    // Reads give a link's target, so the target names the link.
    let result = planned(run(&t, after(&elsewhere)));
    assert!(compare_orderings(&t.db.item.get(&linked).unwrap().ordering, &result.items[0].ordering) < 0);
    let found = problems(run(&t, after(&shown)));
    assert_eq!(found[0].0, ProblemCode::AmbiguousAnchor);
    let found = problems(run(&t, after(&home)));
    assert_eq!((found[0].0, found[0].1.as_str()), (ProblemCode::NotFound, "additions[0].at.after"));
    assert!(found[0].2.contains("\"blockLinks\": true"), "{found:?}");
  }

  #[tokio::test]
  async fn cells_of_table_rows_are_filled_only_when_empty() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let hotels = table(&mut t, &home, "Hotels", &["Name", "Rating", "Website", "Notes"]).await;
    let row = t.note(&hotels, "Kyoto Inn", RelationshipToParent::Child).await;
    let empty = t.add(Item::new_placeholder(&row, vec![])).await;
    t.note(&row, "kyotoinn.example", RelationshipToParent::Attachment).await;
    let attach = |index: Option<usize>, count: usize| {
      let items = (0..count).map(|_| json!({"type": "rating", "value": 3})).collect::<Vec<_>>();
      json!({"additions": [{"at": {"attachTo": link(&row), "index": index}, "items": items}]})
    };

    // An empty cell's placeholder is replaced, the new item taking its place.
    let result = planned(run(&t, attach(Some(0), 1)));
    assert_eq!(result.replaced, std::slice::from_ref(&empty));
    assert_eq!(result.items[0].ordering, t.db.item.get(&empty).unwrap().ordering);
    // A filled cell is refused, naming the column.
    let found = problems(run(&t, attach(Some(1), 1)));
    assert_eq!(found[0].0, ProblemCode::OccupiedCell);
    assert!(found[0].2.contains("is the Website column of [Hotels]"), "{found:?}");
    // Past the last attachment, placeholders fill the slots up to it. Consecutive items fill consecutive slots.
    let result = planned(run(&t, attach(Some(3), 1)));
    assert_eq!(
      result.items.iter().map(|item| item.item_type).collect::<Vec<_>>(),
      [ItemType::Placeholder, ItemType::Rating]
    );
    assert_eq!(result.warnings.len(), 1, "{:?}", result.warnings);
    assert!(result.warnings[0].contains("shows 4 columns, so attachment 3 of a row is hidden"));
    let found = problems(run(&t, attach(Some(0), 2)));
    assert_eq!(found.len(), 1, "the second item lands on the filled cell: {found:?}");
    // In a table row the index is the column, so it is required.
    let found = problems(run(&t, attach(None, 1)));
    assert!(found[0].2.contains("\"index\" is required"), "{found:?}");
    // A placeholder planned earlier in the call is filled in place, not added and then replaced.
    let result = planned(run(
      &t,
      json!({"additions": [
        {"at": {"attachTo": link(&row), "index": 3}, "items": [{"type": "note", "text": "late"}]},
        {"at": {"attachTo": link(&row), "index": 2}, "items": [{"type": "note", "text": "filled"}]}]}),
    ));
    assert!(result.replaced.is_empty());
    assert!(result.items.iter().all(|item| item.item_type == ItemType::Note));
    assert_eq!(result.summary, format!("Attached 2 items to [Kyoto Inn](infumap://{row})."));
    write(&mut t, &result).await;
    let cells = |t: &TestDb| {
      let mut cells = t.db.item.get_attachments(&row).unwrap();
      cells.sort_by(|a, b| compare_orderings(&a.ordering, &b.ordering).cmp(&0));
      cells.iter().map(|cell| cell.title.clone().unwrap_or_else(|| cell.item_type.to_string())).collect::<Vec<_>>()
    };
    assert_eq!(cells(&t), ["placeholder", "kyotoinn.example", "filled", "late"]);

    // A new row with more cells than the table shows.
    let result = planned(run(
      &t,
      json!({"additions": [{"at": {"into": link(&hotels)}, "items": [{"type": "note", "text": "Big", "attachments": [
        {"type": "note", "text": "1"}, {"type": "note", "text": "2"}, {"type": "note", "text": "3"}, {"type": "note", "text": "4"}]}]}]}),
    ));
    assert!(result.warnings[0].starts_with("additions[0].items[0]: [Hotels]"), "{:?}", result.warnings);

    // Outside a table, an occupied slot is inserted before, and no gap can be left.
    let page = t.page(&home, "Report").await;
    let first = t.note(&page, "first", RelationshipToParent::Attachment).await;
    let attach_page = |index: usize| json!({"additions": [{"at": {"attachTo": link(&page), "index": index}, "items": [{"type": "note", "text": "new"}]}]});
    let result = planned(run(&t, attach_page(0)));
    assert!(compare_orderings(&result.items[0].ordering, &t.db.item.get(&first).unwrap().ordering) < 0);
    assert!(planned(run(&t, attach_page(1))).items.len() == 1);
    let found = problems(run(&t, attach_page(2)));
    assert!(found[0].2.contains("has 1 attachments, so \"index\" can be at most 1"), "{found:?}");
  }

  #[tokio::test]
  async fn overlaps_on_spatial_pages_warn() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    placed_note(&mut t, &home, "Budget", 2, 2, 10).await;
    let note = |x: i64, y: i64| json!({"type": "note", "text": "New", "x": x, "y": y});
    let result = planned(run(&t, json!({"additions": [{"at": {"into": link(&home)}, "items": [note(20, 2)]}]})));
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    assert_eq!(result.created[0].geometry.as_deref(), Some("@20,2 10×~1"));
    let result =
      planned(run(&t, json!({"additions": [{"at": {"into": link(&home)}, "items": [note(5, 2), note(8, 2)]}]})));
    assert_eq!(result.warnings.len(), 3, "{:?}", result.warnings);
    assert!(result.warnings[0].starts_with("additions[0].items[0]: may overlap [Budget](infumap://"));
    assert!(result.warnings[0].ends_with("(text heights are estimates)."));
    assert_eq!(
      result.warnings[2],
      "additions[0].items[1]: may overlap additions[0].items[0] (text heights are estimates)."
    );
    // Touching is not overlapping.
    let result = planned(run(&t, json!({"additions": [{"at": {"into": link(&home)}, "items": [note(12, 2)]}]})));
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
  }

  #[tokio::test]
  async fn note_text_keeps_inline_marks_but_a_url_links_all_of_it() {
    let t = TestDb::new().await;
    let page = t.home_id.clone();
    let at = |items: Value| json!({"additions": [{"at": {"attachTo": link(&page)}, "items": items}]});
    let result = planned(run(&t, at(json!([{"type": "note", "text": "a **b** *c*", "style": "code"}]))));
    assert_eq!(result.items[0].title.as_deref(), Some("a **b** *c*"));
    assert_eq!(result.items[0].inline_marks, Some(vec![]));
    let found = problems(run(
      &t,
      at(json!([{"type": "note", "text": "see [x](https://x.example)", "url": "https://y.example"}])),
    ));
    assert_eq!(found[0].1, "additions[0].items[0].url");
    let json =
      problems_json(&[problem(ProblemCode::InvalidInput, "a", "first"), problem(ProblemCode::NotFound, "b", "second")]);
    assert_eq!(json["error"], "invalid_input");
    assert!(json["problems"][0].get("code").is_none());
    assert_eq!(json["problems"][1]["code"], "not_found");
  }

  #[tokio::test]
  async fn toolbar_options_are_stored_as_the_toolbars_store_them() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let result = planned(run(
      &t,
      json!({"additions": [{"at": {"into": link(&home)}, "items": [
        {"type": "note", "text": "Total", "align": "center", "border": false, "copyButton": true, "icon": "🧾",
          "x": 1, "y": 1, "h": 3},
        {"type": "page", "title": "Board", "layout": "grid", "gridColumns": 4, "cellAspect": 2, "color": 2,
          "embedded": true, "x": 12, "y": 1},
        {"type": "table", "title": "Inns", "showHeader": false, "showTitle": false, "wrapRows": false,
          "columns": [{"name": "Inn"}], "x": 1, "y": 6},
        {"type": "composite", "title": "Card", "showTitle": true, "border": false, "x": 20, "y": 1,
          "items": [{"type": "note", "text": "x"}]},
        {"type": "divider", "direction": "vertical", "x": 30, "y": 1, "h": 6}]}]}),
    ));
    let by_path = |path: &str| {
      &result.items[result
        .items
        .iter()
        .position(|item| item.id == result.created.iter().find(|created| created.path == path).unwrap().item_id)
        .unwrap()]
    };
    let note = by_path("additions[0].items[0]");
    assert_eq!(
      note.flags,
      Some(
        (NoteFlags::AlignCenter | NoteFlags::HideBorder | NoteFlags::ShowCopyIcon | NoteFlags::ExplicitHeight).bits()
      )
    );
    assert_eq!((note.emoji.as_deref(), note.spatial_height_gr), (Some("🧾"), Some(3 * GRID_SIZE)));
    let page = by_path("additions[0].items[1]");
    assert_eq!(
      (page.grid_number_of_columns, page.grid_cell_aspect, page.background_color_index),
      (Some(4), Some(2.0), Some(2))
    );
    assert_eq!(page.flags.unwrap() & 0x001, 0x001, "interactive when embedded");
    assert_eq!(by_path("additions[0].items[2]").flags, Some(TableFlags::HideTitle.bits()));
    let composite = by_path("additions[0].items[3]");
    assert_eq!((composite.title.as_deref(), composite.flags), (Some("Card"), Some(0x003)));
    let divider = by_path("additions[0].items[4]");
    assert_eq!(divider.divider_direction, Some(DividerDirection::Vertical));
    assert_eq!((divider.spatial_width_gr, divider.spatial_height_gr), (Some(GRID_SIZE), Some(6 * GRID_SIZE)));
    for item in &result.items {
      let json = item.to_api_json().unwrap();
      assert_eq!(Item::from_api_json(&json).unwrap().id, item.id, "{json:?}");
    }

    // A pin puts an item in a list page's band, at its end; elsewhere it is a problem, as is a vertical divider.
    let list = arranged(&mut t, &home, "List", ArrangeAlgorithm::List, "").await;
    let first = t.note(&list, "First", RelationshipToParent::Child).await;
    let pinned = planned(run(
      &t,
      json!({"additions": [{"at": {"into": link(&list)}, "items": [
      {"type": "note", "text": "On top", "pinned": "top"}]}]}),
    ));
    assert_eq!(pinned.items[0].pinned_to, Some(PinnedTo::Top));
    let found = problems(run(
      &t,
      json!({"additions": [
      {"at": {"into": link(&list), "after": link(&first)}, "items": [{"type": "note", "text": "x", "pinned": "bottom"}]},
      {"at": {"into": link(&home)}, "items": [{"type": "note", "text": "x", "x": 1, "y": 1, "pinned": "top"}]},
      {"at": {"into": link(&list)}, "items": [{"type": "divider", "direction": "vertical"}]},
      {"at": {"into": link(&home)}, "items": [{"type": "page", "title": "Steps", "layout": "grid", "x": 1, "y": 1,
        "items": [{"type": "note", "text": "x", "pinned": "top"}]}]}]}),
    ));
    let paths = found.iter().map(|(_, path, _)| path.as_str()).collect::<Vec<_>>();
    assert_eq!(
      paths,
      [
        "additions[0].items[0].pinned",
        "additions[1].items[0].pinned",
        "additions[2].items[0].direction",
        "additions[3].items[0].items[0].pinned"
      ],
      "{found:?}"
    );
  }

  #[test]
  fn the_explanation_names_every_toolbar_option_of_the_items_it_makes() {
    let makes =
      [ItemType::Note, ItemType::Page, ItemType::Composite, ItemType::Table, ItemType::Divider, ItemType::Text];
    for setting in crate::web::routes::command::chat::fields::SETTINGS {
      if setting.types.iter().any(|item_type| makes.contains(item_type)) {
        assert!(
          crate::web::routes::command::chat::WRITE_SYSTEM_PROMPT.contains(&format!("\"{}\"", setting.name)),
          "{}",
          setting.name
        );
      }
    }
  }
}

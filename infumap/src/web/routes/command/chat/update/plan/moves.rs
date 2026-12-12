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

//! Moves and trash, as a drop in the UI does them (mouse_up.ts): the item leaves its place, which may leave a
//! placeholder in an attachment slot, empty slots at the end of the attachments, or a composite with one member or none;
//! it lands where its destination puts it, with its position reset where the UI resets it; and its `undo` is a change
//! that puts it back.

use infusdk::item::{
  ArrangeAlgorithm, CompositeFlags, Item, ItemType, PinnedTo, RelationshipToParent, is_attachments_item_type,
  is_x_sizeable_item_type,
};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::uid::Uid;
use serde_json::{Map, Value, json};

use super::{Planner, current};
use crate::ai::search_eligibility::is_in_trash;
use crate::util::ordering::{compare_orderings, new_ordering, new_ordering_after, new_ordering_within};
use crate::web::routes::command::chat::add::{Destination, Place, visible_columns};
use crate::web::routes::command::chat::column::{self, Column};
use crate::web::routes::command::chat::container_fragments::{children_order, is_tabular, item_link};
use crate::web::routes::command::chat::fields::{ProblemCode, has_pinned_bands};
use crate::web::routes::command::chat::scope_name;
use crate::web::routes::command::chat::update::current::Holder;
use crate::web::routes::command::scope::readable;
use infusdk::item::table_row::{RowCell, TableRow};

/// Where a change sends an item.
#[derive(Clone, Copy)]
pub enum Target<'c> {
  Trash,
  To(&'c Destination),
}

/// A change that puts an item back where it was: its action and the fields its old place needs.
pub struct Back {
  /// `("moveTo", destination)` or `("trash", true)`.
  pub action: (&'static str, Value),
  /// x and y on a spatial page, the date on a calendar page, or the pinned band of a list page.
  pub set: Map<String, Value>,
}

/// A move made.
pub struct Moved {
  /// What the item is in or attached to now; for a composite merged into another, that composite.
  pub into: Uid,
  pub column: Option<String>,
  /// How to put the item back. None for a composite merged into another, which no longer exists.
  pub back: Option<Back>,
  pub trashed: bool,
  /// Whether `into` gave a place other than the end, where "pinned" can't go.
  pub placed_in_order: bool,
  /// Whether the item was a composite whose members joined another composite, and was deleted.
  pub merged: bool,
}

#[derive(Clone, PartialEq)]
enum Position {
  /// As the UI keeps it on ordered pages and in tables, unused, and as given by "x" and "y" on a spatial page.
  Keep,
  /// As the UI resets it in a composite, in attachments, and in a page dropped onto closed, such as the trash.
  Zero,
  At(Vector<i64>),
}

/// Where an item lands.
struct Landing {
  parent: Uid,
  relationship: RelationshipToParent,
  ordering: Vec<u8>,
  position: Position,
  /// The pinned band the landing decides: Some(None) is out of the bands. None leaves "pinned" to "set".
  pinned: Option<Option<PinnedTo>>,
}

/// The members a group has where an item moving out of it was, recorded the first time one of them moves out.
pub struct GroupMove {
  pub group: Uid,
  pub from: Uid,
  pub members: Vec<Uid>,
}

impl Planner<'_, '_> {
  /// Moves an item, as the changes so far leave it, to where `target` says: the moved item, or None with a problem.
  pub(super) fn move_item(&mut self, path: &str, old: &Item, target: Target) -> Option<(Item, Moved)> {
    let action_path = match target {
      Target::Trash => format!("{path}.trash"),
      Target::To(_) => format!("{path}.moveTo"),
    };
    let Some(old_parent) = old.parent_id.as_ref().and_then(|id| self.current(id)).cloned() else {
      self.problem(ProblemCode::Protected, &action_path, "This page isn't in another item, so it can't be moved.");
      return None;
    };
    if old.id == self.home_page_id || old.id == self.trash_page_id {
      self.problem(ProblemCode::Protected, &action_path, "The home page and the trash can't be moved or trashed.");
      return None;
    }
    let mut back = self.back(old, &old_parent);
    // A group member that moves after the rest of its group has is no longer in a group where it is, but is still
    // part of the group moving.
    let group = self.group_of(old, &old_parent).or_else(|| {
      let group = old.group_id.as_ref()?;
      let known = self
        .groups
        .iter()
        .find(|known| known.group == *group && known.from == old_parent.id && known.members.contains(&old.id))?;
      Some((known.group.clone(), known.members.clone()))
    });

    // Out of its place while the destination is worked out, so it isn't among the items there. Taken out of a slot
    // that isn't the last, it leaves a placeholder, so the later attachments, a row's later cells, keep their slots.
    let was_attachment = old.relationship_to_parent == RelationshipToParent::Attachment;
    if was_attachment
      && old.field.is_none()
      && self
        .children(&old_parent.id, true)
        .iter()
        .rev()
        .find(|cell| cell.field.is_none())
        .is_some_and(|last| last.id != old.id)
    {
      let mut placeholder = Item::new_placeholder(&old_parent.id, old.ordering.clone());
      placeholder.owner_id = old.owner_id.clone();
      self.create(placeholder);
    }
    let mut in_flight = old.clone();
    in_flight.parent_id = None;
    self.working.insert(old.id.clone(), in_flight);

    let mut placed_in_order = false;
    let mut resolved_column = None;
    let mut field = None;
    let landing = match target {
      Target::Trash => Some(self.to_trash()),
      Target::To(Destination::Into { container, place }) => {
        placed_in_order = *place != Place::End;
        self.container_landing(old, container, place, &action_path)
      }
      Target::To(Destination::AttachTo { item, index }) => {
        let (landing, label, name) = self.attach(old, item, *index, None, None, &action_path)?;
        resolved_column = label;
        field = name;
        Some(landing)
      }
      Target::To(Destination::AttachmentField { item, field: name, index }) => {
        let (landing, label, name) = self.attach(old, item, *index, None, Some(name), &action_path)?;
        resolved_column = label;
        field = name;
        Some(landing)
      }
      Target::To(Destination::TableCell { item, column }) => {
        let (landing, label, name) = self.attach(old, item, None, Some(column), None, &action_path)?;
        resolved_column = label;
        field = name;
        Some(landing)
      }
      Target::To(Destination::Below { item }) => match self.below(old, item, &action_path)? {
        Below::Landing(landing) => Some(landing),
        Below::Merged(into) => {
          self.warnings.push(format!(
            "{path}: the composite's items joined the composite below the item, and it was deleted, so this change has \
             no undo."
          ));
          let moved = Moved { into, column: None, back: None, trashed: false, placed_in_order: false, merged: true };
          return Some((old.clone(), moved));
        }
      },
    }?;

    let mut item = old.clone();
    let left_parent =
      old.parent_id.as_ref() != Some(&landing.parent) || old.relationship_to_parent != landing.relationship;
    item.parent_id = Some(landing.parent.clone());
    item.relationship_to_parent = landing.relationship.clone();
    if let Some(previous) = &old.field
      && old.field != field
    {
      let effect = field.as_ref().map_or_else(|| "cleared".to_owned(), |f| format!("changed to {f:?}"));
      self.warnings.push(format!("{path}: The attachment field {previous:?} will be {effect}."));
    }
    item.field = field;
    item.ordering = landing.ordering;
    match landing.position {
      Position::Keep => {}
      Position::Zero => item.spatial_position_gr = Some(Vector { x: 0, y: 0 }),
      Position::At(position) => item.spatial_position_gr = Some(position),
    }
    // A pin and a group place an item in its parent, so they go when it leaves (moveToNewParent). A whole group
    // moved to one page keeps its group: decided once all the changes are made.
    if left_parent {
      item.pinned_to = None;
      item.group_id = None;
      if let Some((group, members)) = group {
        self.moved_out.insert(old.id.clone(), (group.clone(), path.to_owned()));
        if !self.groups.iter().any(|known| known.group == group && known.from == old_parent.id) {
          self.groups.push(GroupMove { group, from: old_parent.id.clone(), members });
        }
      }
    }
    if let Some(pinned) = landing.pinned {
      item.pinned_to = pinned;
    }
    self.put(item.clone());

    if was_attachment {
      self.trim_placeholders(&old_parent.id);
      if let ("moveTo", Value::Object(to)) = (back.action.0, &mut back.action.1)
        && let Some(index) = to.get("index").and_then(Value::as_u64)
      {
        let row = old_parent.parent_id.as_ref().and_then(|id| self.current(id)).is_some_and(is_tabular)
          && old_parent.relationship_to_parent == RelationshipToParent::Child;
        let count = self.children(&old_parent.id, true).len() as u64;
        if !row && old.field.is_none() && item.field.is_some() {
          // Restoring an unnamed attachment outside a table must undo a field assigned at the destination.
          to.insert("field".to_owned(), Value::from(""));
        }
        if (!row || to.contains_key("field")) && index > count {
          to.insert("index".to_owned(), Value::from(count));
          self.warnings.push(format!(
            "{path}: the empty slots before this item's slot were removed, so the undo puts it last, at {count}."
          ));
        }
      }
    }
    // Work cleanup is confined to the named work items, even when only one composite member remains.
    if left_parent && old_parent.item_type == ItemType::Composite && old.item_type != ItemType::Work {
      back = self.dissolve(&old_parent, old, back, path);
    }
    let trashed = matches!(target, Target::Trash);
    Some((
      item,
      Moved {
        into: landing.parent,
        column: resolved_column,
        back: Some(back),
        trashed,
        placed_in_order,
        merged: false,
      },
    ))
  }

  /// Where an item is, as a change that puts it back there once it has moved.
  fn back(&self, item: &Item, parent: &Item) -> Back {
    let mut set = Map::new();
    if parent.id == self.trash_page_id {
      return Back { action: ("trash", Value::Bool(true)), set };
    }
    if item.relationship_to_parent == RelationshipToParent::Attachment {
      let siblings = self.children(&parent.id, true);
      let mut slot = siblings.iter().position(|slot| slot.id == item.id).unwrap_or(0);
      let mut to = json!({ "attachTo": link(&parent.id) });
      if let Some(field) = &item.field {
        to["field"] = Value::from(field.clone());
      } else if let Some(table) = parent
        .parent_id
        .as_ref()
        .and_then(|id| self.current(id))
        .filter(|table| parent.relationship_to_parent == RelationshipToParent::Child && is_tabular(table))
      {
        let columns = table.table_columns.as_ref().map_or(1, Vec::len);
        let ordered = siblings.iter().collect::<Vec<_>>();
        if let Ok(mapping) = TableRow::from_items(table, parent, parent, &ordered, columns + siblings.len())
          && let Some(column) = mapping.cells.iter().position(|cell| *cell == RowCell::Attachment(&item.id))
        {
          slot = column - 1;
        }
      }
      to["index"] = Value::from(slot);
      return Back { action: ("moveTo", to), set };
    }
    let mut to = json!({ "into": link(&parent.id) });
    match Holder::of(item, Some(parent)) {
      Holder::Spatial => {
        for name in ["x", "y"] {
          if let Some(value) = current(item, name) {
            set.insert(name.to_owned(), value);
          }
        }
      }
      Holder::Calendar => {
        for name in ["date", "endDate"] {
          if let Some(value) = current(item, name) {
            set.insert(name.to_owned(), value);
          }
        }
      }
      Holder::Composite | Holder::Ordered | Holder::TableRows => {
        let bands = has_pinned_bands(parent, &self.dock_page_id);
        let sorted = children_order(parent).is_some_and(|order| order.starts_with("sorted"));
        // In a sorted container the sort decides where the item shows, so no place is given; in a band, an item put
        // beside a pinned one joins its band whatever the sort.
        if !sorted || (bands && item.pinned_to.is_some()) {
          let all = self.children(&parent.id, false);
          let band = all.iter().filter(|child| !bands || child.pinned_to == item.pinned_to).collect::<Vec<_>>();
          let index = band.iter().position(|child| child.id == item.id).unwrap_or(0);
          // An anchor names a child by its own id or its target's, so a child shown again by a link can't be one.
          let unambiguous = |anchor: &Item| {
            !all.iter().any(|child| child.item_type == ItemType::Link && child.link_to.as_ref() == Some(&anchor.id))
          };
          let after = index.checked_sub(1).and_then(|index| band.get(index)).filter(|anchor| unambiguous(anchor));
          let before = band.get(index + 1).filter(|anchor| unambiguous(anchor));
          match (after, before) {
            (Some(anchor), _) => to["after"] = Value::from(link(&anchor.id)),
            (None, Some(anchor)) => to["before"] = Value::from(link(&anchor.id)),
            (None, None) if bands && item.pinned_to.is_some() => {
              set.insert("pinned".to_owned(), current(item, "pinned").unwrap_or(Value::Null));
            }
            (None, None) if index == 0 && band.len() > 1 => to["position"] = Value::from("start"),
            (None, None) => {}
          }
        }
      }
      Holder::Attachment | Holder::Root => {}
    }
    Back { action: ("moveTo", to), set }
  }

  /// The group an item is in and its members there, if it is in one: two or more children of one parent sharing a
  /// group id. A group id left on one child alone is no group (GroupFns.effectiveGroupId).
  fn group_of(&self, item: &Item, parent: &Item) -> Option<(Uid, Vec<Uid>)> {
    let group = item.group_id.clone().filter(|_| item.relationship_to_parent == RelationshipToParent::Child)?;
    let members = self
      .children(&parent.id, false)
      .into_iter()
      .filter(|child| child.group_id.as_ref() == Some(&group))
      .map(|child| child.id)
      .collect::<Vec<_>>();
    (members.len() >= 2).then_some((group, members))
  }

  fn to_trash(&mut self) -> Landing {
    let last = self.children(&self.trash_page_id.clone(), false).last().map(|item| item.ordering.clone());
    Landing {
      parent: self.trash_page_id.clone(),
      relationship: RelationshipToParent::Child,
      ordering: new_ordering_within(last.as_ref(), None),
      position: Position::Zero,
      pinned: Some(None),
    }
  }

  /// The item a destination names, and what it shows: itself, or a link's target, as reads show targets. Checks that
  /// the chat may write to it.
  fn destination(&mut self, id: &Uid, path: &str) -> Option<Item> {
    let not_found = "No item has this link. Use a link from a read or from an earlier result.";
    let Some(given) = self.current(id).filter(|item| readable(item, self.grant.user_id)).cloned() else {
      self.problem(ProblemCode::NotFound, path, not_found);
      return None;
    };
    let content = match given.item_type {
      ItemType::Link => given.link_to.as_ref().and_then(|id| self.current(id)).cloned(),
      _ => Some(given),
    };
    let Some(content) = content.filter(|item| readable(item, self.grant.user_id)) else {
      self.problem(ProblemCode::NotFound, path, "This link's item was not found.");
      return None;
    };
    // The trash is outside every scope, so this is said before the scope is.
    if content.id == self.trash_page_id {
      self.invalid(path, "To move an item to the trash, use \"trash\": true.");
      return None;
    }
    if !self.writable(&content, path, "moved to") {
      return None;
    }
    if is_in_trash(self.db, &content) {
      self.invalid(path, format!("{} is in the trash. Restore it first.", item_link(&content)));
      return None;
    }
    if self.within(&content.id, &self.queries_page_id.clone()) {
      self.problem(
        ProblemCode::Protected,
        path,
        "The Queries page and everything in it hold chats and their settings. Nothing can be moved there.",
      );
      return None;
    }
    Some(content)
  }

  /// Whether the chat may write to `item`, with a problem saying why not. `done` is what writing would do.
  pub(super) fn writable(&mut self, item: &Item, path: &str, done: &str) -> bool {
    let stored = self.db.item.get(&item.id).ok().unwrap_or(item);
    if self.grant.writable(self.db, stored) {
      return true;
    }
    match (self.grant.visible(self.db, stored), self.grant.scope.and_then(scope_name)) {
      (true, _) => {
        let message = self.grant.unwritable_message(self.db, stored, done);
        self.problem(ProblemCode::OutsideScope, path, message)
      }
      (false, Some(scope)) => self.problem(
        ProblemCode::OutsideScope,
        path,
        format!("This item is outside this chat's scope, {scope}, so nothing can be {done} it. The user can attach it to a message, or send one from its page."),
      ),
      (false, None) => {
        self.problem(ProblemCode::NotFound, path, "No item has this link. Use a link from a read or from an earlier result.")
      }
    }
    false
  }

  /// Whether `id` is `ancestor` or is in or attached to it, as the changes so far leave them.
  pub(super) fn within(&self, id: &Uid, ancestor: &Uid) -> bool {
    let mut current = Some(id.clone());
    let mut steps = 0;
    while let Some(id) = current {
      if id == *ancestor {
        return true;
      }
      steps += 1;
      if steps > 64 {
        return false;
      }
      current = self.current(&id).and_then(|item| item.parent_id.clone());
    }
    false
  }

  fn container_landing(&mut self, old: &Item, container_id: &Uid, place: &Place, path: &str) -> Option<Landing> {
    let into_path = format!("{path}.into");
    let container = self.destination(container_id, &into_path)?;
    let holder = match (container.item_type, container.arrange_algorithm) {
      (ItemType::Page, Some(ArrangeAlgorithm::SingleCell)) => {
        self.invalid(&into_path, format!("{} shows a single item. Change its layout first.", item_link(&container)));
        return None;
      }
      (ItemType::Page, layout) => match layout {
        Some(ArrangeAlgorithm::SpatialStretch) | None => Holder::Spatial,
        Some(ArrangeAlgorithm::Calendar) => Holder::Calendar,
        Some(ArrangeAlgorithm::Table) => Holder::TableRows,
        _ => Holder::Ordered,
      },
      (ItemType::Table, _) => Holder::TableRows,
      (ItemType::Composite, _) => Holder::Composite,
      _ => {
        self.invalid(
          &into_path,
          format!(
            "{} isn't a page, table or composite. To attach the item to it, use {{\"attachTo\": …}}.",
            item_link(&container)
          ),
        );
        return None;
      }
    };
    if self.within(&container.id, &old.id) {
      self.invalid(&into_path, "An item can't move into itself or into anything in it.");
      return None;
    }
    if old.item_type == ItemType::Composite && holder == Holder::Composite {
      self.invalid(
        &into_path,
        format!(
          "{} is a composite, and a composite can't hold a composite. To stack this composite's items into it, move \
           this one \"below\" an item in it.",
          item_link(&container)
        ),
      );
      return None;
    }
    let children = self.children(&container.id, false);
    let unordered = match holder {
      Holder::Spatial => Some("is a spatial page: items go where their \"x\" and \"y\" put them, so"),
      Holder::Calendar => Some("is a calendar page: items go on the day of their \"date\", so"),
      _ => None,
    };
    let bands = has_pinned_bands(&container, &self.dock_page_id);
    let sort = children_order(&container).filter(|order| order.starts_with("sorted"));
    let position = match holder {
      Holder::Composite => Position::Zero,
      _ => Position::Keep,
    };
    let land = |after: Option<&Vec<u8>>, before: Option<&Vec<u8>>, pinned: Option<Option<PinnedTo>>| Landing {
      parent: container.id.clone(),
      relationship: RelationshipToParent::Child,
      ordering: new_ordering_within(after, before),
      position,
      pinned,
    };
    // Dropped in a list page's list, an item is out of its bands (mouseUpHandler_moving_toOrderedPage).
    let unpinned = bands.then_some(None);
    let anchor_id = match place {
      Place::End => return Some(land(children.last().map(|child| &child.ordering), None, unpinned)),
      Place::Start | Place::After(_) | Place::Before(_) if unordered.is_some() => {
        self.invalid(
          path,
          format!(
            "{} {} \"position\", \"after\" and \"before\" don't apply.",
            item_link(&container),
            unordered.unwrap_or_default()
          ),
        );
        return None;
      }
      Place::Start => {
        if let Some(sort) = sort {
          self.sorted(path, &container, &sort);
          return None;
        }
        return Some(land(None, children.first().map(|child| &child.ordering), unpinned));
      }
      Place::After(anchor) | Place::Before(anchor) => anchor,
    };
    let anchor_path = format!("{path}.{}", if matches!(place, Place::After(_)) { "after" } else { "before" });
    let matches = children
      .iter()
      .filter(|child| {
        (child.id == *anchor_id || (child.item_type == ItemType::Link && child.link_to.as_ref() == Some(anchor_id)))
          && readable(child, self.grant.user_id)
          && self.grant.visible(self.db, self.db.item.get(&child.id).ok().unwrap_or(child))
      })
      .collect::<Vec<_>>();
    let anchor = match matches.as_slice() {
      [anchor] => (*anchor).clone(),
      [] => {
        let what =
          if *anchor_id == old.id { "The item can't be placed beside itself" } else { "This item isn't there" };
        self.problem(
          ProblemCode::NotFound,
          &anchor_path,
          format!(
            "{what}: \"after\" and \"before\" take an item in {}, by its link from a read.",
            item_link(&container)
          ),
        );
        return None;
      }
      matches => {
        self.problem(
          ProblemCode::AmbiguousAnchor,
          &anchor_path,
          format!(
            "{} shows this item {} times: the item and links to it. Use an item next to it as the anchor.",
            item_link(&container),
            matches.len()
          ),
        );
        return None;
      }
    };
    // Put beside a pinned item, an item joins its band, whatever the sort (placeItemsInListPageBand).
    let band = anchor.pinned_to.filter(|_| bands);
    if let Some(sort) = sort.filter(|_| band.is_none()) {
      self.sorted(&anchor_path, &container, &sort);
      return None;
    }
    let index = children.iter().position(|child| child.id == anchor.id)?;
    let pinned = bands.then_some(band);
    Some(match place {
      Place::After(_) => land(Some(&anchor.ordering), children.get(index + 1).map(|child| &child.ordering), pinned),
      _ => land(index.checked_sub(1).map(|index| &children[index].ordering), Some(&anchor.ordering), pinned),
    })
  }

  fn sorted(&mut self, path: &str, container: &Item, sort: &str) {
    self.invalid(
      path,
      format!("{} is {sort}, so its sort decides where items show. Leave out the position.", item_link(container)),
    );
  }

  fn attach(
    &mut self,
    old: &Item,
    item_id: &Uid,
    index: Option<usize>,
    column: Option<&Column>,
    explicit: Option<&str>,
    path: &str,
  ) -> Option<(Landing, Option<String>, Option<String>)> {
    let attach_path = format!("{path}.attachTo");
    let given = self.current(item_id).cloned();
    let item = self.destination(item_id, &attach_path)?;
    if !is_attachments_item_type(item.item_type) {
      self.invalid(
        &attach_path,
        format!("{} can't have attachments. Notes, pages, tables, files, images and text items can.", item_link(&item)),
      );
      return None;
    }
    if self.within(&item.id, &old.id) {
      self.invalid(&attach_path, "An item can't be attached to itself or to anything in it.");
      return None;
    }
    // The table a row is in: a row's attachments are its cells. A link in a table shows its target as the row.
    let table = [given.as_ref(), Some(&item)].into_iter().flatten().find_map(|row| {
      (row.relationship_to_parent == RelationshipToParent::Child)
        .then(|| row.parent_id.as_ref().and_then(|id| self.current(id)).cloned())
        .flatten()
        .filter(is_tabular)
    });
    let slots = self.children(&item.id, true);
    let index_path = format!("{path}.{}", if column.is_some() { "column" } else { "index" });
    let readable_table = table.as_ref().filter(|t| self.grant.access().can_read_contents(self.db, t));
    let index = if let Some(column) = column {
      match column.attachment_slot(readable_table) {
        Ok(slot) => Some(slot),
        Err(message) => {
          self.invalid(&index_path, message);
          return None;
        }
      }
    } else {
      index
    };
    let label = readable_table.zip(index).map(|(table, slot)| column::destination(table, slot + 1));
    let land = |ordering: Vec<u8>| Landing {
      parent: item.id.clone(),
      relationship: RelationshipToParent::Attachment,
      ordering,
      position: Position::Zero,
      pinned: Some(None),
    };
    let after_last = |slots: &[Item]| new_ordering_within(slots.last().map(|slot| &slot.ordering), None);
    if table.is_some() && readable_table.is_none() && explicit.is_none() {
      self.problem(ProblemCode::OutsideScope, path, "This chat cannot read the destination table.");
      return None;
    }
    let mut field = old.field.clone();
    if let Some(name) = explicit {
      field = (!name.is_empty()).then(|| name.to_owned());
    }
    // Undo of a named placement records the physical index as well as the field.
    // Named values never replace a positional placeholder, including outside tables.
    if (table.is_none() || explicit.is_some())
      && let Some(name) = field.as_deref()
    {
      if slots.iter().any(|s| s.field.as_ref().is_some_and(|f| f.eq_ignore_ascii_case(name))) {
        self.problem(ProblemCode::OccupiedCell, &attach_path, "This field already has a value.");
        return None;
      }
      let position = index.unwrap_or(slots.len());
      if position > slots.len() {
        self.invalid(&index_path, "This attachment index is out of range.");
        return None;
      }
      let ordering = new_ordering_within(
        position.checked_sub(1).map(|i| &slots[i].ordering),
        slots.get(position).map(|s| &s.ordering),
      );
      return Some((land(ordering), Some(format!("field {name:?}")), field));
    }
    let ordering = match (&table, index) {
      (Some(table), None) => {
        self.invalid(
          &index_path,
          format!(
            "{} is a row of {}. Give \"column\" with the heading or number from a table read.",
            item_link(&item),
            item_link(table)
          ),
        );
        return None;
      }
      (Some(table), Some(slot)) => {
        if slot >= visible_columns(table).saturating_sub(1) {
          self.warnings.push(format!(
            "{path}: {} shows {} columns, so column {} is hidden.",
            item_link(table),
            visible_columns(table),
            slot + 1
          ));
        }
        let ordered = slots.iter().collect::<Vec<_>>();
        let mapping = match TableRow::from_items(table, &item, &item, &ordered, slot + 2) {
          Ok(mapping) => mapping,
          Err(error) => {
            self.invalid(&index_path, error);
            return None;
          }
        };
        field = None;
        match mapping.cells[slot + 1] {
          RowCell::Replace(id) => {
            let placeholder = slots.iter().find(|s| s.id == *id).expect("mapped placeholder");
            self.delete(id);
            placeholder.ordering.clone()
          }
          RowCell::Field(name) => {
            field = Some(name.to_owned());
            after_last(&slots)
          }
          RowCell::Attachment(_) | RowCell::Row(_) => {
            self.problem(
              ProblemCode::OccupiedCell,
              &index_path,
              format!(
                "{} already has a value in {}. Only an empty cell can be filled.",
                item_link(&item),
                label.unwrap_or_else(|| format!("column {}", slot + 1))
              ),
            );
            return None;
          }
          RowCell::Append { gaps } => {
            // As a drop on a cell past a row's last attachment, placeholders fill the slots up to it.
            let mut last = slots.last().map(|slot| slot.ordering.clone());
            for _ in 0..gaps {
              let ordering = new_ordering_within(last.as_ref(), None);
              let mut placeholder = Item::new_placeholder(&item.id, ordering.clone());
              placeholder.owner_id = old.owner_id.clone();
              self.create(placeholder);
              last = Some(ordering);
            }
            new_ordering_within(last.as_ref(), None)
          }
        }
      }
      (None, None) => after_last(&slots),
      (None, Some(slot)) if slot > slots.len() => {
        self.invalid(
          &index_path,
          format!(
            "{} has {} attachments, so \"index\" can be at most {}. Outside a table row, attachments leave no gaps.",
            item_link(&item),
            slots.len(),
            slots.len()
          ),
        );
        return None;
      }
      (None, Some(slot)) if slot == slots.len() => after_last(&slots),
      (None, Some(slot)) if slots[slot].item_type == ItemType::Placeholder => {
        self.delete(&slots[slot].id);
        slots[slot].ordering.clone()
      }
      // An occupied slot: the item goes in before it, moving the later attachments along, as a drop does.
      (None, Some(slot)) => {
        new_ordering_within(slot.checked_sub(1).map(|index| &slots[index].ordering), Some(&slots[slot].ordering))
      }
    };
    Some((land(ordering), label, field))
  }

  /// Directly below an item, in one composite: the item's, or a new one in the item's place (mouseUpHandler_moving_
  /// hitboxAttachToComposite).
  fn below(&mut self, old: &Item, anchor_id: &Uid, path: &str) -> Option<Below> {
    let below_path = format!("{path}.below");
    let Some(anchor) = self.current(anchor_id).filter(|item| readable(item, self.grant.user_id)).cloned() else {
      self.problem(
        ProblemCode::NotFound,
        &below_path,
        "No item has this link. Use a link from a read or from an earlier result.",
      );
      return None;
    };
    if !self.writable(&anchor, &below_path, "stacked below") {
      return None;
    }
    if is_in_trash(self.db, &anchor) {
      self.invalid(&below_path, format!("{} is in the trash.", item_link(&anchor)));
      return None;
    }
    if anchor.id == old.id || self.within(&anchor.id, &old.id) {
      self.invalid(&below_path, "An item can't go below itself or below anything in it.");
      return None;
    }
    if anchor.item_type == ItemType::Composite {
      self.invalid(
        &below_path,
        format!("{} is a composite. To put the item in it, use {{\"into\": …}}.", item_link(&anchor)),
      );
      return None;
    }
    let parent = anchor.parent_id.as_ref().and_then(|id| self.current(id)).cloned();
    if self.within(&anchor.id, &self.queries_page_id.clone()) {
      self.problem(ProblemCode::Protected, &below_path, "The Queries page and everything in it can't be changed.");
      return None;
    }
    match Holder::of(&anchor, parent.as_ref()) {
      Holder::Composite => {
        let composite = parent?;
        let siblings = self.children(&composite.id, false);
        let next = siblings.iter().position(|child| child.id == anchor.id).and_then(|index| siblings.get(index + 1));
        let next = next.map(|next| next.ordering.clone());
        if old.item_type == ItemType::Composite {
          // Composites don't nest: the members go in after the item, and the emptied composite is deleted.
          let mut after = anchor.ordering.clone();
          for mut member in self.children(&old.id, false) {
            let ordering = new_ordering_within(Some(&after), next.as_ref());
            member.parent_id = Some(composite.id.clone());
            member.ordering = ordering.clone();
            member.spatial_position_gr = Some(Vector { x: 0, y: 0 });
            self.put(member);
            after = ordering;
          }
          self.delete(&old.id);
          return Some(Below::Merged(composite.id.clone()));
        }
        Some(Below::Landing(Landing {
          parent: composite.id.clone(),
          relationship: RelationshipToParent::Child,
          ordering: new_ordering_within(Some(&anchor.ordering), next.as_ref()),
          position: Position::Zero,
          pinned: Some(None),
        }))
      }
      Holder::Spatial | Holder::Ordered => {
        let parent = parent?;
        let position = anchor.spatial_position_gr.clone().unwrap_or(Vector { x: 0, y: 0 });
        let mut moved_anchor = anchor.clone();
        moved_anchor.relationship_to_parent = RelationshipToParent::Child;
        moved_anchor.field = None;
        moved_anchor.spatial_position_gr = Some(Vector { x: 0, y: 0 });
        moved_anchor.pinned_to = None;
        moved_anchor.group_id = None;
        if old.item_type == ItemType::Composite {
          // The composite takes the item's place, with the item first in it.
          let first = self.children(&old.id, false).first().map(|member| member.ordering.clone());
          moved_anchor.parent_id = Some(old.id.clone());
          moved_anchor.ordering = new_ordering_within(None, first.as_ref());
          self.put(moved_anchor);
          self.warnings.push(format!(
            "{path}: {} went into the composite, first; the undo moves the composite back, but leaves the item in it.",
            item_link(&anchor)
          ));
          return Some(Below::Landing(Landing {
            parent: parent.id.clone(),
            relationship: RelationshipToParent::Child,
            ordering: anchor.ordering.clone(),
            position: Position::At(position),
            pinned: Some(anchor.pinned_to),
          }));
        }
        // A new composite takes the item's place, pin and width included, with the item and then this one in it.
        let width = if is_x_sizeable_item_type(anchor.item_type) { anchor.spatial_width_gr } else { None };
        let mut composite = Item::new_composite(
          &parent.id,
          anchor.ordering.clone(),
          position,
          width.unwrap_or(4 * GRID_SIZE),
          RelationshipToParent::Child,
        );
        composite.owner_id = anchor.owner_id.clone();
        composite.pinned_to = anchor.pinned_to;
        let composite_id = composite.id.clone();
        self.create(composite);
        moved_anchor.parent_id = Some(composite_id.clone());
        moved_anchor.ordering = new_ordering();
        let after = moved_anchor.ordering.clone();
        self.put(moved_anchor);
        Some(Below::Landing(Landing {
          parent: composite_id,
          relationship: RelationshipToParent::Child,
          ordering: new_ordering_after(&after),
          position: Position::Zero,
          pinned: Some(None),
        }))
      }
      _ => {
        self.invalid(
          &below_path,
          format!(
            "{} isn't on a page or in a composite. Items stack below items on spatial, document and other ordered \
             pages, and in composites; not in tables, calendars or attachments.",
            item_link(&anchor)
          ),
        );
        None
      }
    }
  }

  /// Placeholders at the end of an item's attachments are deleted, so attachments never end in empty slots.
  fn trim_placeholders(&mut self, parent_id: &Uid) {
    while let Some(last) = self.children(parent_id, true).into_iter().rev().find(|s| s.field.is_none()) {
      if last.item_type != ItemType::Placeholder {
        break;
      }
      self.delete(&last.id);
    }
  }

  /// A composite an item left: deleted when empty, and when one member is left and its title isn't shown, that member
  /// takes its place. Not one in a group, which would break the group. The moved item's way back changes with it.
  fn dissolve(&mut self, composite: &Item, moved: &Item, back: Back, path: &str) -> Back {
    let Some(parent) = composite.parent_id.as_ref().and_then(|id| self.current(id)).cloned() else { return back };
    if self.group_of(composite, &parent).is_some() {
      return back;
    }
    let members = self.children(&composite.id, false);
    let show_title = composite.flags.unwrap_or(0) & CompositeFlags::ShowTitle.bits() != 0;
    match members.as_slice() {
      [] => {
        let back = self.back(composite, &parent);
        self.delete(&composite.id);
        back
      }
      [member] if !show_title => {
        let mut member = member.clone();
        let was_above = compare_orderings(&moved.ordering, &member.ordering) < 0;
        member.parent_id = composite.parent_id.clone();
        member.relationship_to_parent = RelationshipToParent::Child;
        member.ordering = composite.ordering.clone();
        member.spatial_position_gr = composite.spatial_position_gr.clone();
        member.pinned_to = composite.pinned_to;
        // The width it was shown at, as the UI's text-edit path does it (its drag path doesn't).
        if is_x_sizeable_item_type(member.item_type) {
          member.spatial_width_gr = composite.spatial_width_gr;
        }
        let member_id = member.id.clone();
        self.put(member);
        self.delete(&composite.id);
        if was_above {
          self.warnings.push(format!(
            "{path}: the composite this item left was dissolved; the undo stacks the item below {}, where it was above.",
            link(&member_id)
          ));
        }
        Back { action: ("moveTo", json!({ "below": link(&member_id) })), set: Map::new() }
      }
      _ => back,
    }
  }

  /// Once every change is made: a group keeps its id only if all its members moved, as children, to one page.
  pub(super) fn settle_groups(&mut self) {
    for group in std::mem::take(&mut self.groups) {
      let parents = group
        .members
        .iter()
        .map(|id| {
          let moved = self.moved_out.get(id).is_some_and(|(known, _)| *known == group.group);
          let item = self.current(id).filter(|_| moved);
          item
            .filter(|item| item.relationship_to_parent == RelationshipToParent::Child)
            .and_then(|item| item.parent_id.clone())
        })
        .collect::<Vec<_>>();
      let together = parents.first().cloned().flatten().filter(|first| {
        parents.iter().all(|parent| parent.as_ref() == Some(first))
          && self.current(first).is_some_and(|page| page.item_type == ItemType::Page)
      });
      for id in &group.members {
        let Some((_, path)) = self.moved_out.get(id).filter(|(known, _)| *known == group.group).cloned() else {
          continue;
        };
        match together {
          Some(_) => {
            if let Some(mut item) = self.current(id).cloned() {
              item.group_id = Some(group.group.clone());
              self.put(item);
            }
          }
          None => {
            let label = self.current(id).map_or_else(|| link(id), item_link);
            self.warnings.push(format!(
              "{path}: {label} left its group, since the rest of the group didn't move with it. The undo can't put it \
               back in the group."
            ));
          }
        }
      }
    }
  }
}

enum Below {
  Landing(Landing),
  /// Into this composite.
  Merged(Uid),
}

fn link(id: &Uid) -> String {
  format!("infumap://{id}")
}

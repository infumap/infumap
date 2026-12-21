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

//! `convertTo`: the conversions the UI offers, a table-layout page to a table and back and a document page to a
//! composite and back, made by the convert commands' own code, with the same restrictions. The undo is the reverse
//! conversion, with `set` and `clear` for what the reverse wouldn't give back.

use std::collections::HashSet;

use infusdk::item::{ArrangeAlgorithm, Item, ItemType, RelationshipToParent};
use infusdk::util::infu::InfuResult;
use infusdk::web::WebApiJsonSerializable;
use serde_json::{Map, Value};

use super::{CLEARABLE, Planner, Undo};
use crate::web::routes::command::item_ops::{
  convert_composite_to_page, convert_page_to_composite, convert_page_to_table, convert_table_to_page,
  promotable_heading,
};
use crate::web::routes::command::workspace_tools::container_fragments::item_link;
use crate::web::routes::command::workspace_tools::fields::{ProblemCode, SETTINGS, capitalized};
use crate::web::routes::command::workspace_tools::update::current::item_fields;

/// What a conversion did, for its undo.
pub struct Conversion {
  /// The item before it, which the undo converts back to.
  pub original: Item,
}

/// The stored fields a change's fields don't name, mapped from those that name them. Toolbar options are found by
/// applying them.
const STORED_BY_FIELD: &[(&str, &[&str])] = &[
  ("title", &["title"]),
  ("layout", &["arrangeAlgorithm"]),
  ("sort", &["orderChildrenBy"]),
  ("columns", &["tableColumns", "numberOfVisibleColumns"]),
  ("x", &["spatialPositionGr"]),
  ("y", &["spatialPositionGr"]),
  ("w", &["spatialWidthGr"]),
  ("h", &["spatialHeightGr"]),
];

/// Stored fields that differ after a conversion and back without anything being lost: what each form keeps of the
/// other's settings, and the change stamp.
const NOT_LOST: &[&str] = &["lastModifiedDate", "savedPageSettings", "savedTableSettings"];

fn type_name(item_type: ItemType) -> &'static str {
  match item_type {
    ItemType::Page => "page",
    ItemType::Table => "table",
    _ => "composite",
  }
}

impl Planner<'_, '_> {
  /// `old` converted to `to`, as the convert command would convert it, or a problem saying why it can't be.
  pub(super) fn convert(&mut self, path: &str, old: &Item, to: ItemType) -> Option<(Item, Conversion)> {
    let path = format!("{path}.convertTo");
    let special = [&self.home_page_id, &self.trash_page_id, &self.dock_page_id, &self.queries_page_id];
    if special.contains(&&old.id) {
      self.problem(ProblemCode::Protected, &path, "The home, trash, dock and Chats pages can't be converted.");
      return None;
    }
    let article = |item_type: ItemType| match item_type {
      ItemType::Page => "a page",
      ItemType::Table => "a table",
      ItemType::Composite => "a composite",
      _ => "this item",
    };
    if old.item_type == to {
      self.invalid(&path, format!("{} is {} already.", item_link(old), article(to)));
      return None;
    }
    let pairs = [
      (ItemType::Page, ItemType::Table),
      (ItemType::Table, ItemType::Page),
      (ItemType::Page, ItemType::Composite),
      (ItemType::Composite, ItemType::Page),
    ];
    if !pairs.contains(&(old.item_type, to)) {
      self.invalid(
        &path,
        format!(
          "{} can't be converted to {}. The conversions are the UI's: a page with the table layout to a table and \
           back, and a document page to a composite and back. For anything else, add an item of the new type and \
           trash this one.",
          capitalized(article(old.item_type)),
          article(to)
        ),
      );
      return None;
    }
    let parent = old.parent_id.as_ref().and_then(|id| self.current(id)).cloned();
    let Some(parent) = parent
      .filter(|parent| parent.item_type == ItemType::Page && old.relationship_to_parent == RelationshipToParent::Child)
    else {
      self.invalid(
        &path,
        format!("{} isn't directly on a page. As in the UI, only an item on a page can be converted.", item_link(old)),
      );
      return None;
    };
    let layout = old.arrange_algorithm;
    match (old.item_type, to) {
      (ItemType::Page, ItemType::Table) if layout != Some(ArrangeAlgorithm::Table) => {
        self.invalid(
          &path,
          format!(
            "{} doesn't have the table layout, and only a page with it converts to a table. Set \"layout\": \
             \"table\" in one call, and convert it in the next.",
            item_link(old)
          ),
        );
        return None;
      }
      (ItemType::Page, ItemType::Composite) => {
        let children = self.children(&old.id, false);
        let why = if layout != Some(ArrangeAlgorithm::Document) {
          Some(
            "doesn't have the document layout, and only a document page converts to a composite. Set \"layout\": \
                \"document\" in one call, and convert it in the next",
          )
        } else if !self.children(&old.id, true).is_empty() {
          Some("has attachments, which a composite can't have")
        } else if children.is_empty() {
          Some("is empty, and an empty composite has nothing to show")
        } else if children.iter().any(|child| child.item_type == ItemType::Composite) {
          Some("has a composite in it, and composites don't go in composites")
        } else {
          None
        };
        if let Some(why) = why {
          self.invalid(&path, format!("{} {why}.", item_link(old)));
          return None;
        }
      }
      _ => {}
    }

    let promoted = match (old.item_type, to) {
      (ItemType::Composite, ItemType::Page) => self.children(&old.id, false).into_iter().next().filter(|first| {
        let attached = !self.children(&first.id, true).is_empty();
        let linked = !self.db.item.get_linked_from_ids(&first.id).is_empty();
        promotable_heading(old, first, attached, linked)
      }),
      _ => None,
    };
    let converted = match self.converted(old, &parent, to, promoted.as_ref()) {
      Ok(converted) => converted,
      Err(e) => {
        self.invalid(&path, format!("{} can't be converted: {e}", item_link(old)));
        return None;
      }
    };
    if let Some(note) = &promoted {
      self.delete(&note.id);
      self.warnings.push(format!(
        "{path}: the composite's first note, the heading {}, became the page's title and was removed, as the UI \
         does. The undo can't bring the note back.",
        item_link(note)
      ));
    }
    Some((converted, Conversion { original: old.clone() }))
  }

  fn converted(&self, item: &Item, parent: &Item, to: ItemType, promoted: Option<&Item>) -> InfuResult<Item> {
    let mut converted = item.clone();
    match (item.item_type, to) {
      (ItemType::Page, ItemType::Table) => convert_page_to_table(item, parent, &mut converted)?,
      (ItemType::Table, ItemType::Page) => convert_table_to_page(item, &mut converted, Some(self.natural_aspect))?,
      (ItemType::Page, ItemType::Composite) => convert_page_to_composite(item, &mut converted)?,
      (ItemType::Composite, ItemType::Page) => {
        convert_composite_to_page(item, parent, promoted, &mut converted, self.natural_aspect)?
      }
      _ => return Err("This conversion isn't one the UI offers.".into()),
    }
    Ok(converted)
  }

  /// The undo of a conversion: the reverse conversion of the item as the change leaves it, with `set` and `clear` for
  /// the fields the reverse gives differently. A warning names what neither can restore.
  pub(super) fn conversion_undo(&mut self, path: &str, conversion: &Conversion, item: &Item) -> Undo {
    let original = &conversion.original;
    let mut undo = Undo { action: Some(("convertTo", Value::from(type_name(original.item_type)))), ..Undo::default() };
    let parent = original.parent_id.as_ref().and_then(|id| self.current(id)).cloned();
    let Some(reverse) = parent.as_ref().and_then(|parent| self.converted(item, parent, original.item_type, None).ok())
    else {
      return undo;
    };
    let fields = |item: &Item| match item_fields(item, parent.as_ref(), &self.dock_page_id) {
      Value::Object(mut map) => match map.remove("set") {
        Some(Value::Object(set)) => set,
        _ => Map::new(),
      },
      _ => Map::new(),
    };
    let (was, back) = (fields(original), fields(&reverse));
    for (name, value) in &was {
      if back.get(name) != Some(value) {
        undo.set.insert(name.clone(), value.clone());
      }
    }
    // A snapshot must restore the visible and hidden lists together, even if only one changed.
    if undo.set.contains_key("columns") || undo.set.contains_key("hiddenColumns") {
      for name in ["columns", "hiddenColumns"] {
        if let Some(value) = was.get(name) {
          undo.set.insert(name.to_owned(), value.clone());
        }
      }
    }
    let mut unrestorable = Vec::new();
    for name in back.keys().filter(|name| !was.contains_key(*name)) {
      let clearable = CLEARABLE
        .iter()
        .any(|(field, types)| field == name && (types.is_empty() || types.contains(&original.item_type)));
      match clearable {
        true => undo.clear.push(name.clone()),
        false => unrestorable.push(name.clone()),
      }
    }

    // What the item stores that the reverse and the undo's fields still leave different.
    let stored = |item: &Item| item.to_api_json().unwrap_or_default();
    let (before, after) = (stored(original), stored(&reverse));
    let mut covered = NOT_LOST.iter().map(|key| key.to_string()).collect::<HashSet<_>>();
    for name in undo.set.keys().chain(undo.clear.iter()) {
      if let Some((_, keys)) = STORED_BY_FIELD.iter().find(|(field, _)| field == name) {
        covered.extend(keys.iter().map(|key| key.to_string()));
      }
      let setting = SETTINGS.iter().find(|setting| setting.name == name && setting.types.contains(&original.item_type));
      if let (Some(setting), Some(value)) = (setting, setting.and_then(|setting| (setting.current)(original))) {
        let mut applied = reverse.clone();
        (setting.apply)(&mut applied, &value);
        let applied = stored(&applied);
        covered.extend(applied.keys().filter(|key| applied.get(*key) != after.get(*key)).cloned());
      }
    }
    let mut lost = before
      .keys()
      .chain(after.keys())
      .filter(|key| before.get(*key) != after.get(*key) && !covered.contains(*key))
      .cloned()
      .collect::<Vec<_>>();
    lost.sort();
    lost.dedup();
    lost.extend(unrestorable);
    if !lost.is_empty() {
      self.warnings.push(format!(
        "{path}: the undo converts it back, but can't restore all it stored: {}.",
        lost.iter().map(|key| format!("\"{key}\"")).collect::<Vec<_>>().join(", ")
      ));
    }
    undo
  }
}

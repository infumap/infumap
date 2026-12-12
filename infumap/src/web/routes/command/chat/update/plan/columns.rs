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

//! `columns` on a table or a table-layout page: the column list replaced, with each existing column named by `from`,
//! and every row's cells moved with their columns, as the UI's Insert column and Delete column move them. A column
//! left out has its cells trashed rather than deleted, as the UI does, so each can be restored by its own undo.

use std::collections::HashSet;

use infusdk::item::is_attachments_item_type;
use infusdk::item::work::WorkInput;
use infusdk::item::{ArrangeAlgorithm, Item, ItemType, RelationshipToParent, TableColumn, TableColumnAlign};
use infusdk::util::geometry::Vector;
use infusdk::util::uid::Uid;
use serde_json::{Value, json};

use super::{Changed, Planner, Undo, current};
use crate::ai::search_eligibility::is_in_trash;
use crate::util::ordering::{new_ordering, new_ordering_after};
use crate::web::routes::command::chat::add::visible_columns;
use crate::web::routes::command::chat::container_fragments::item_link;
use crate::web::routes::command::chat::fields::{ALIGNS, Fields, MAX_SIZE_BL, ProblemCode, Sort};
use crate::web::routes::command::chat::geometry::gr;
use crate::web::routes::command::chat::update::current::column_json;
use crate::web::routes::command::work_items::remap_column_inputs;

/// The width of a column the UI inserts (TableColumnContextMenu's newColToRight).
const NEW_COLUMN_WIDTH_GR: i64 = 120;

/// A column as a change gives it.
struct Entry {
  /// The column it was, by its number from 0, the row item's column; None for a new column.
  from: Option<usize>,
  name: Option<String>,
  w: Option<f64>,
  /// Given, and which: None is left.
  align: Option<Option<TableColumnAlign>>,
}

impl Planner<'_, '_> {
  /// `columns`, with `headersOnly`, in the `set` of a change to a table or a table-layout page. `item` is the item as
  /// the change has left it so far, so a page given the table layout in the same change takes columns.
  pub(super) fn columns(&mut self, fields: &mut Fields, old: &Item, item: &mut Item, undo: &mut Undo) {
    let headers_only = fields.boolean("headersOnly", self);
    let Some(values) = fields.array("columns", false, self) else {
      if headers_only.is_some() {
        self
          .invalid(&fields.path("headersOnly"), "\"headersOnly\" goes with \"columns\", for the headings it changes.");
      }
      return;
    };
    let path = fields.path("columns");
    let headers_only = headers_only.unwrap_or(false);
    if item.item_type == ItemType::Page && item.arrange_algorithm != Some(ArrangeAlgorithm::Table) {
      self.invalid(&path, "Only a page with the table layout has columns. Set \"layout\": \"table\" first.");
      return;
    }
    let old_columns = item.table_columns.clone().unwrap_or_default();
    let shown = visible_columns(item);
    let Some(entries) = self.entries(values, &path, shown) else { return };

    // The headings: those shown replaced, those hidden after them kept, as the UI keeps a hidden column's settings.
    let mut columns = entries
      .iter()
      .map(|entry| {
        let mut column = match entry.from {
          Some(from) => old_columns[from].clone(),
          None => TableColumn { width_gr: NEW_COLUMN_WIDTH_GR, name: String::new(), field: None, align: None },
        };
        if let Some(name) = &entry.name {
          column.name = name.clone();
        }
        if let Some(w) = entry.w {
          column.width_gr = gr(w);
        }
        if let Some(align) = entry.align {
          column.align = align;
        }
        column
      })
      .collect::<Vec<_>>();
    columns.extend(old_columns.iter().skip(shown).cloned());
    item.table_columns = Some(columns);
    item.number_of_visible_columns = Some(entries.len() as i64);

    // The undo gives the old headings back; without headersOnly, each still here by where it is now, so its cells
    // move back with it, and each gone as a new column, whose cells come back by their own undo.
    let restored = old_columns
      .iter()
      .take(shown)
      .enumerate()
      .map(|(index, column)| {
        let now = entries.iter().position(|entry| entry.from == Some(index));
        let mut entry = match headers_only {
          true => column_json((index == 0).then_some(0), column),
          false => column_json(now, column),
        };
        // A column given by "from" keeps its alignment unless one is given, so left, which reads leave out, is said.
        if entry.get("align").is_none() {
          entry["align"] = Value::from("left");
        }
        entry
      })
      .collect::<Vec<_>>();
    undo.set.insert("columns".to_owned(), Value::Array(restored));
    let before = self.hidden_rows(item, shown);
    if headers_only {
      undo.set.insert("headersOnly".to_owned(), Value::Bool(true));
      if self.hidden_rows(item, entries.len()) > before {
        self.warn_hidden(&path, item, entries.len());
      }
      return;
    }

    // A sort by a column follows it, or falls back to the first column when it goes (remapSortColumn).
    let order = item.order_children_by.clone().unwrap_or_default();
    if let Some(Sort::Column { index, descending }) = Sort::of(&order)
      && index > 0
    {
      let now = match index < shown {
        true => entries.iter().position(|entry| entry.from == Some(index)).unwrap_or(0),
        false => index - shown + entries.len(),
      };
      let new = Sort::Column { index: now, descending }.order_children_by();
      if new != order {
        if !fields.has("sort") {
          undo.restore("sort", current(old, "sort"));
        }
        item.order_children_by = Some(new);
      }
    }

    for row in self.rows(&item.id, &path) {
      self.move_cells(&row, &entries, shown, &path);
    }
    self.remap_readers(item, &old_columns, &entries, shown, &path);
    let after = self.hidden_rows(item, entries.len());
    if after > before {
      self.warn_hidden(&path, item, entries.len());
    }
  }

  /// The work items reading the table's columns follow their cells, wherever they are. They change because the cells
  /// they read moved, not because the chat chose to change them, so the grant isn't asked about them, as the UI's
  /// column menu remaps readers on pages it hasn't loaded.
  ///
  /// They get no undo entries of their own: this change's undo is itself a column change, which remaps them back. A
  /// reader of a column left out is the exception: undo brings the column back as a new one, and the reader still
  /// says its column was deleted, which a warning tells.
  fn remap_readers(&mut self, item: &Item, old_columns: &[TableColumn], entries: &[Entry], shown: usize, path: &str) {
    let map = |column: usize| match column < shown {
      true => entries.iter().position(|entry| entry.from == Some(column)),
      false => Some(column - shown + entries.len()),
    };
    let name = |column: usize| old_columns.get(column).map(|column| column.name.trim().to_owned()).unwrap_or_default();
    let changed = remap_column_inputs(self.db, &item.owner_id, &item.id, map, name);
    let broken = changed
      .iter()
      .filter(|work| {
        let was = self.db.item.get(&work.id).ok().and_then(|old| old.work.as_ref()?.inputs.clone()).unwrap_or_default();
        let deleted =
          |inputs: &[WorkInput]| inputs.iter().filter(|input| matches!(input, WorkInput::DeletedColumn { .. })).count();
        deleted(work.work.as_ref().and_then(|work| work.inputs.as_deref()).unwrap_or(&[])) > deleted(&was)
      })
      .map(item_link)
      .collect::<Vec<_>>();
    if !broken.is_empty() {
      self.warnings.push(format!(
        "{path}: {} read a column left out, and now say{} it was deleted: {}. Undoing this doesn't change that; tell \
         the user, who can choose another column for {}.",
        if broken.len() == 1 { "1 work item".to_owned() } else { format!("{} work items", broken.len()) },
        if broken.len() == 1 { "s" } else { "" },
        broken.join(", "),
        if broken.len() == 1 { "it" } else { "them" },
      ));
    }
    for work in changed {
      self.put(work);
    }
  }

  fn entries(&mut self, values: &[Value], path: &str, shown: usize) -> Option<Vec<Entry>> {
    if values.is_empty() {
      self.invalid(path, "\"columns\" needs at least one column: {\"from\": 0}, the row item's.");
      return None;
    }
    let problems = self.problems.len();
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for (index, value) in values.iter().enumerate() {
      let entry_path = format!("{path}[{index}]");
      let Some(mut column) = Fields::of(value, &entry_path, "A column", self) else { continue };
      let from = column.integer("from", false, self);
      let name = column.string("name", false, self);
      let w = column.number("w", self);
      let align = column.choice("align", ALIGNS, false, self);
      column.finish(self);
      let from = match from {
        Some(from) if from < 0 || from as usize >= shown => {
          self.invalid(
            &column.path("from"),
            format!("\"from\" is a column's number now, from 0, the row item's, to {}.", shown.saturating_sub(1)),
          );
          continue;
        }
        Some(from) => Some(from as usize),
        None => None,
      };
      if let Some(from) = from
        && !seen.insert(from)
      {
        self.invalid(&column.path("from"), format!("Column {from} is given twice. A column goes in one place."));
      }
      match (index, from) {
        (0, Some(0)) => {}
        (0, _) => self.invalid(
          &entry_path,
          "The first column is the row item itself, so the list starts with {\"from\": 0}. It can be renamed, but not \
           moved or left out.",
        ),
        (_, Some(0)) => self.invalid(
          &column.path("from"),
          "Column 0 is the row item itself, and stays first: {\"from\": 0} is the first column, and only there.",
        ),
        _ => {}
      }
      if from.is_none() && name.is_none() {
        self.invalid(&entry_path, "A new column needs \"name\". An existing one is given by \"from\", its number now.");
      }
      if let Some(w) = w
        && !(w > 0.0 && w <= MAX_SIZE_BL)
      {
        self.invalid(&column.path("w"), format!("A column's \"w\" is in blocks, up to {MAX_SIZE_BL}."));
      }
      if name.as_ref().is_some_and(|name| name.contains('\n')) {
        self.invalid(&column.path("name"), "A column's name is one line.");
      }
      entries.push(Entry { from, name: name.map(|name| name.trim().to_owned()), w, align });
    }
    (self.problems.len() == problems).then_some(entries)
  }

  /// The items whose attachments are a container's cells: its rows, or for a row shown by a link, the link's target,
  /// whose attachments the row shows. A row the chat can't change is a problem, as the UI refuses a column change
  /// with a row it can't edit.
  fn rows(&mut self, container_id: &Uid, path: &str) -> Vec<Item> {
    let mut rows = Vec::<Item>::new();
    for child in self.children(container_id, false) {
      let row = match child.item_type {
        ItemType::Link => match child.link_to.as_ref().and_then(|id| self.current(id)).cloned() {
          Some(target) => target,
          None => continue,
        },
        _ => child,
      };
      let skipped = !is_attachments_item_type(row.item_type) || is_in_trash(self.db, &row);
      if skipped || rows.iter().any(|known| known.id == row.id) {
        continue;
      }
      if self.children(&row.id, true).is_empty() {
        continue;
      }
      let stored = self.db.item.get(&row.id).ok().unwrap_or(&row);
      if !self.grant.writable(self.db, stored) {
        self.problem(
          ProblemCode::OutsideScope,
          path,
          format!(
            "A row shows {} through a link, and this chat can't change it, so its cells can't move with their \
             columns. Use \"headersOnly\": true to change only the headings, or ask the user to attach its page.",
            item_link(&row)
          ),
        );
        continue;
      }
      rows.push(row);
    }
    rows
  }

  /// One row's cells, in their new columns. Cells of columns left out go to the trash, with an undo each that puts
  /// them back in their slot once the table's undo has brought their column back; empty cells are deleted.
  fn move_cells(&mut self, row: &Item, entries: &[Entry], shown: usize, path: &str) {
    let cells = self.children(&row.id, true);
    // Cell n is column n + 1; cells beyond the shown columns stay after them, as the UI's insert and delete move
    // them along.
    let mut slots =
      entries.iter().skip(1).map(|entry| entry.from.and_then(|from| cells.get(from - 1)).cloned()).collect::<Vec<_>>();
    slots.extend(cells.iter().skip(shown.saturating_sub(1)).cloned().map(Some));
    let empty = |slot: &Option<Item>| slot.as_ref().is_none_or(|cell| cell.item_type == ItemType::Placeholder);
    while slots.last().is_some_and(empty) {
      slots.pop();
    }
    // A row whose cells stay where they are is left alone, empty cells at its end included.
    let mut ends = cells.iter().cloned().map(Some).collect::<Vec<_>>();
    while ends.last().is_some_and(empty) {
      ends.pop();
    }
    let same = |a: &Option<Item>, b: &Option<Item>| a.as_ref().map(|a| &a.id) == b.as_ref().map(|b| &b.id);
    if slots.len() == ends.len() && slots.iter().zip(&ends).all(|(a, b)| same(a, b)) {
      return;
    }
    let kept = slots.iter().flatten().map(|cell| cell.id.clone()).collect::<HashSet<_>>();

    for (index, cell) in cells.iter().enumerate().filter(|(_, cell)| !kept.contains(&cell.id)) {
      if cell.item_type == ItemType::Placeholder {
        self.delete(&cell.id);
        continue;
      }
      // At the end of the trash, as a move to the trash puts an item.
      let trash = self.trash_page_id.clone();
      let last = self.children(&trash, false).last().map(|item| item.ordering.clone());
      let mut trashed = cell.clone();
      trashed.parent_id = Some(trash);
      trashed.relationship_to_parent = RelationshipToParent::Child;
      trashed.field = None;
      trashed.ordering = last.as_ref().map_or_else(new_ordering, new_ordering_after);
      trashed.spatial_position_gr = Some(Vector { x: 0, y: 0 });
      trashed.pinned_to = None;
      trashed.group_id = None;
      self.put(trashed);
      self.trashed += 1;
      self.changed.push(Changed {
        path: path.to_owned(),
        item_id: cell.id.clone(),
        undo: Some(json!({
          "item": format!("infumap://{}", cell.id),
          "moveTo": { "attachTo": format!("infumap://{}", row.id), "index": index },
        })),
        geometry: None,
        moved_to: None,
        column: None,
        trashed: true,
      });
    }

    let mut ordering: Option<Vec<u8>> = None;
    for slot in slots {
      let next = ordering.as_ref().map_or_else(new_ordering, new_ordering_after);
      match slot {
        Some(mut cell) => {
          cell.ordering = next.clone();
          self.put(cell);
        }
        None => {
          let mut placeholder = Item::new_placeholder(&row.id, next.clone());
          placeholder.owner_id = row.owner_id.clone();
          self.create(placeholder);
        }
      }
      ordering = Some(next);
    }
  }

  /// How many rows have cells, not empty ones, beyond the columns shown.
  fn hidden_rows(&self, container: &Item, shown: usize) -> usize {
    let mut count = 0;
    for child in self.children(&container.id, false) {
      let row = match child.item_type {
        ItemType::Link => child.link_to.as_ref().and_then(|id| self.current(id)).cloned(),
        _ => Some(child),
      };
      let Some(row) = row else { continue };
      let cells = self.children(&row.id, true);
      if cells.iter().skip(shown.saturating_sub(1)).any(|cell| cell.item_type != ItemType::Placeholder) {
        count += 1;
      }
    }
    count
  }

  fn warn_hidden(&mut self, path: &str, container: &Item, shown: usize) {
    let rows = self.hidden_rows(container, shown);
    if rows > 0 {
      self.warnings.push(format!(
        "{path}: {rows} row{} of {} {} cells beyond its {shown} columns, which don't show.",
        if rows == 1 { "" } else { "s" },
        item_link(container),
        if rows == 1 { "has" } else { "have" },
      ));
    }
  }
}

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

//! A column change only selects which fields the view shows. Attachments stay on their holders.

use std::collections::HashSet;

use infusdk::item::table_row::TableRow;
use infusdk::item::work::WorkInput;
use infusdk::item::{ArrangeAlgorithm, Item, ItemType, TableColumn, TableColumnAlign};
use serde_json::Value;

use super::{Planner, Undo, current};
use crate::web::routes::command::chat::add::visible_columns;
use crate::web::routes::command::chat::container_fragments::item_link;
use crate::web::routes::command::chat::fields::{ALIGNS, Fields, MAX_SIZE_BL, Sort};
use crate::web::routes::command::chat::geometry::gr;
use crate::web::routes::command::chat::update::current::column_json;
use crate::web::routes::command::work_items::remap_column_inputs;

/// Match the column menu's default width.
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
  /// Apply the layout change first so a page switched to table layout can take columns in the same edit.
  pub(super) fn columns(&mut self, fields: &mut Fields, old: &Item, item: &mut Item, undo: &mut Undo) {
    let Some(values) = fields.array("columns", false, self) else { return };
    let path = fields.path("columns");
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
          None => TableColumn { width_gr: NEW_COLUMN_WIDTH_GR, name: String::new(), align: None },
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
    let before = self.hidden_rows(item);
    item.table_columns = Some(columns);
    item.number_of_visible_columns = Some(entries.len() as i64);

    if let Err(error) = item.validate_fields() {
      self.invalid(&path, error.to_string());
      return;
    }
    // Undo restores the view. A removed field is still present on its holders.
    let restored = old_columns
      .iter()
      .take(shown)
      .enumerate()
      .map(|(index, column)| {
        let now = entries.iter().position(|entry| entry.from == Some(index));
        let mut entry = column_json(now, column);
        // A column given by "from" keeps its alignment unless one is given, so left, which reads leave out, is said.
        if entry.get("align").is_none() {
          entry["align"] = Value::from("left");
        }
        entry
      })
      .collect::<Vec<_>>();
    undo.set.insert("columns".to_owned(), Value::Array(restored));
    let map = |index: usize| {
      if index == 0 {
        Some(0)
      } else if index >= shown {
        Some(index - shown + entries.len())
      } else {
        entries.iter().position(|e| e.from == Some(index))
      }
    };
    for (index, column) in old_columns.iter().take(shown).enumerate().skip(1) {
      if map(index).is_none() {
        self.warnings.push(format!(
          "{path}: Removing the column for {:?} keeps its attachments under ▸N, including on linked rows. Undo restores the column.",
          column.name
        ));
      }
    }

    // A sort by a column follows it, or falls back to the first column when it goes (remapSortColumn).
    let order = item.order_children_by.clone().unwrap_or_default();
    if let Some(Sort::Column { index, descending }) = Sort::of(&order)
      && index > 0
    {
      let now = map(index).unwrap_or(0);
      let new = Sort::Column { index: now, descending }.order_children_by();
      if new != order {
        if !fields.has("sort") {
          undo.restore("sort", current(old, "sort"));
        }
        item.order_children_by = Some(new);
      }
    }

    self.remap_readers(item, &old_columns, map, &path);
    let after = self.hidden_rows(item);
    if after > before {
      self.warn_hidden(&path, item, entries.len(), after);
    }
  }

  /// The work items reading the table's columns follow their cells, wherever they are. They change because the cells
  /// they read moved, not because the chat chose to change them, so the grant isn't asked about them, as the UI's
  /// column menu remaps readers on pages it hasn't loaded.
  ///
  /// They get no undo entries of their own: this change's undo is itself a column change, which remaps them back. A
  /// reader of a column left out is the exception: undo brings the column back as a new one, and the reader still
  /// says its column was deleted, which a warning tells.
  fn remap_readers(
    &mut self,
    item: &Item,
    old_columns: &[TableColumn],
    map: impl Fn(usize) -> Option<usize>,
    path: &str,
  ) {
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

  /// How many rows have cells, not empty ones, beyond the columns shown.
  fn hidden_rows(&self, container: &Item) -> usize {
    let access = self.grant.access();
    let mut count = 0;
    for child in self.children(&container.id, false) {
      if !access.can_read(self.db, &child) {
        continue;
      }
      let row = match child.item_type {
        ItemType::Link => child.link_to.as_ref().and_then(|id| self.current(id)),
        _ => Some(&child),
      };
      let Some(row) = row.filter(|r| access.can_read(self.db, r)) else { continue };
      let cells = self.children(&row.id, true);
      let ordered = cells.iter().collect::<Vec<_>>();
      if let Ok(mapping) = TableRow::from_items(container, &child, row, &ordered, 0)
        && cells.iter().any(|c| mapping.leftovers.contains(&&c.id) && access.can_read(self.db, c))
      {
        count += 1;
      }
    }
    count
  }

  fn warn_hidden(&mut self, path: &str, container: &Item, shown: usize, rows: usize) {
    if rows > 0 {
      self.warnings.push(format!(
        "{path}: {rows} row{} of {} {} attachments outside the {shown} visible columns. Open ▸N to see them.",
        if rows == 1 { "" } else { "s" },
        item_link(container),
        if rows == 1 { "has" } else { "have" },
      ));
    }
  }
}

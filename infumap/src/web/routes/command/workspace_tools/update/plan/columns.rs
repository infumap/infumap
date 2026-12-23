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

//! View edits leave values alone. Only a standalone field rename touches attachments.

use infusdk::item::table_row::TableRow;
use infusdk::item::{Item, ItemType, TableColumn};
use serde_json::Value;

use super::super::spec::RenameField;
use super::{Changed, Planner, Undo, ancestry, current};
use crate::web::routes::command::field_rename;
use crate::web::routes::command::workspace_tools::add::visible_columns;
use crate::web::routes::command::workspace_tools::container_fragments::{is_tabular, item_link};
use crate::web::routes::command::workspace_tools::fields::{Fields, Sort, column_list};
use crate::web::routes::command::workspace_tools::geometry::gr;

/// Same initial width as the column menus.
fn new_column(name: String) -> TableColumn {
  TableColumn { width_gr: 120, name, align: None }
}

/// The row heading can match a field. It is never a field selector.
fn index_of(columns: &[TableColumn], field: &str) -> Option<usize> {
  columns.iter().enumerate().skip(1).find(|(_, c)| c.name.eq_ignore_ascii_case(field)).map(|(i, _)| i)
}

impl Planner<'_, '_> {
  pub(super) fn rename_field(&mut self, table: &Item, change: &str, rename: &RenameField) {
    let path = format!("{change}.renameField");
    let columns = table.table_columns.as_deref().unwrap_or_default();
    let Some(column) = index_of(columns, &rename.from).filter(|_| is_tabular(table)) else {
      self.invalid(&path, "Choose an existing field column. The row heading is the first entry in set.columns.");
      return;
    };
    if rename.to.is_empty()
      || rename.to.contains(['\n', '\r'])
      || rename.to == columns[column].name
      || index_of(columns, &rename.to).is_some_and(|i| i != column)
    {
      self.invalid(&path, "Give a different, nonempty name on one line, unused by any visible or hidden field column.");
      return;
    }
    let request = field_rename::Request {
      table_id: table.id.clone(),
      column,
      from: columns[column].name.clone(),
      to: rename.to.clone(),
      include_links: rename.include_links,
      confirm: None,
    };
    let allowed = |item: &Item| {
      self.access.can_read_contents(self.db, item)
        && self.grant.writable(self.db, item)
        && item.id != self.dock_page_id
        && !ancestry(self.db, item).iter().any(|a| a.id == self.queries_page_id)
    };
    // The UI also checks references elsewhere in the account. Limit the report to this chat's read scope.
    let readable = |item: &Item| self.access.can_read_contents(self.db, item);
    let Ok((report, changes)) = field_rename::plan(self.db, &table.owner_id, &request, allowed, readable) else {
      self.invalid(&path, "Cannot rename this field. Check that the chat can edit the rows and values, or use Rename field in the table menu.");
      return;
    };
    if !report.conflicts.is_empty() {
      self.invalid(
        &path,
        "A row has both fields or a value is protected. Review conflicts in the table's Rename field menu.",
      );
      return;
    }
    let count = report.values.len();
    let affected = match count {
      0 => "heading only".to_owned(),
      1 => "heading and 1 attachment".to_owned(),
      _ => format!("heading and {count} attachments"),
    };
    let summary = format!("Renamed {:?} to {:?} in {} ({affected}).", request.from, request.to, item_link(table));
    self.rename = Some((report.token, summary));
    if count > 25 {
      self.warnings.push(format!("This rename affects {count} attachments."));
    }
    if report.existing > 0 {
      self
        .warnings
        .push(format!("{} rows already use the destination field. Those values stay in place.", report.existing));
    }
    if report.linked_rows > 0 {
      self.warnings.push(if rename.include_links {
        format!("Includes eligible linked items you own. {} links excluded.", report.excluded_links)
      } else {
        "Only direct rows are included. Linked rows may appear empty after the rename.".to_owned()
      });
    }
    for (kind, entries) in
      [("Other affected views", report.other_views), ("Work and recipe references", report.references)]
    {
      if !entries.is_empty() {
        let examples = entries.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        self.warnings.push(format!("{kind} to review in this chat's scope ({}): {examples}.", entries.len()));
      }
    }
    // A reverse rename could also move pre-existing values or new rows added later.
    self
      .warnings
      .push("Other views and work inputs keep their names. A field rename has no automatic undo.".to_owned());
    // The rename planner already deduplicated these items, including repeated link targets.
    for (_, updated) in changes {
      self.touched.push(updated.id.clone());
      self.working.insert(updated.id.clone(), updated);
    }
    self.changed.push(Changed {
      path: change.to_owned(),
      item_id: table.id.clone(),
      undo: None,
      geometry: None,
      moved_to: None,
      field: None,
      trashed: false,
    });
  }

  pub(super) fn columns(&mut self, fields: &mut Fields, old: &Item, item: &mut Item, undo: &mut Undo) {
    let list = fields.value("columns");
    let hidden = fields.value("hiddenColumns");
    let heading = fields.string("rowHeading", false, self);
    let hide = fields.string("hideColumn", false, self);
    let show = fields.string("showColumn", false, self);
    let remove = fields.string("removeColumn", false, self);
    let single = heading.is_some() || hide.is_some() || show.is_some() || remove.is_some();
    if !single && list.is_none() && hidden.is_none() {
      return;
    }
    let path = fields.path("columns");
    if !is_tabular(item) {
      self.invalid(&path, "Only a table or a page with the table layout has columns.");
      return;
    }
    if (single && list.is_some()) || (list.is_none() && hidden.is_some()) {
      self.invalid(&path, "Give the full visible list in set.columns, row heading first. Omit other column edits.");
      return;
    }
    let original = item.table_columns.as_deref().unwrap_or_default();
    let mut shown = visible_columns(item).min(original.len());
    let mut columns = original.to_vec();
    if let Some(list) = list {
      let Some(mut visible) = self.view_columns(list, &path, true, original) else { return };
      shown = visible.len();
      if let Some(hidden) = hidden {
        let Some(saved) = self.view_columns(hidden, &fields.path("hiddenColumns"), false, original) else { return };
        visible.extend(saved);
      } else {
        // A short list is a change of view. Only an explicit removal drops a saved column.
        for column in original.iter().skip(1) {
          if index_of(&visible, &column.name).is_none() {
            visible.push(column.clone());
          }
        }
      }
      columns = visible;
    } else {
      if shown == 0 {
        self.invalid(&path, "Give the full visible list in set.columns, row heading first.");
        return;
      }
      if let Some(heading) = heading {
        if heading.contains(['\n', '\r']) {
          self.invalid(&fields.path("rowHeading"), "A heading is one line.");
          return;
        }
        columns[0].name = heading.trim().to_owned();
      }
      let mut used = Vec::<String>::new();
      for (key, name) in [("hideColumn", hide), ("removeColumn", remove), ("showColumn", show)] {
        let Some(name) = name else { continue };
        let name = name.trim();
        if name.is_empty() || name.contains(['\n', '\r']) || used.iter().any(|old| old.eq_ignore_ascii_case(name)) {
          self.invalid(&fields.path(key), "Give a nonempty field name on one line, once per field.");
          return;
        }
        used.push(name.to_owned());
        let index = index_of(&columns, name);
        if key == "showColumn" {
          if index.is_some_and(|i| i < shown) {
            continue;
          }
          let column = index.map_or_else(|| new_column(name.to_owned()), |i| columns.remove(i));
          columns.insert(shown, column);
          shown += 1;
        } else if let Some(index) = index {
          if key == "removeColumn" {
            columns.remove(index);
            shown -= usize::from(index < shown);
            self.warnings.push(format!("Removing column {name:?} drops its saved settings. Row values stay in place."));
          } else if index < shown {
            let column = columns.remove(index);
            shown -= 1;
            columns.insert(shown, column);
          }
        } else {
          self.invalid(
            &fields.path(key),
            format!("No saved field column {name:?}. The row heading is the first entry in set.columns."),
          );
          return;
        }
      }
    }

    let before = self.hidden_rows(item);
    item.table_columns = Some(columns);
    item.number_of_visible_columns = Some(shown as i64);
    if let Err(error) = item.validate_fields() {
      self.invalid(&path, error.to_string());
      return;
    }
    for key in ["columns", "hiddenColumns"] {
      undo.restore(key, current(old, key));
    }
    // Follow the sorted field through reorders. Hiding it resets the sort to the row, as in the UI.
    if let Some(Sort::Column { index, descending }) = item.order_children_by.as_deref().and_then(Sort::of)
      && index > 0
      && !fields.has("sort")
    {
      let old_column = old.table_columns.as_ref().and_then(|cols| cols.get(index));
      let visible = &item.table_columns.as_ref().unwrap()[..shown];
      let now = old_column.and_then(|column| index_of(visible, &column.name)).unwrap_or(0);
      if now != index {
        undo.restore("sort", current(old, "sort"));
        item.order_children_by = Some(Sort::Column { index: now, descending }.order_children_by());
      }
    }
    let after = self.hidden_rows(item);
    if after > before {
      self.warn_hidden(&path, item, shown, after);
    }
  }

  /// A name reuses the saved settings, including for a hidden column. An explicit alignment
  /// of left clears an old alignment, while an omitted alignment keeps it.
  fn view_columns(
    &mut self,
    list: &Value,
    path: &str,
    visible: bool,
    original: &[TableColumn],
  ) -> Option<Vec<TableColumn>> {
    let Some(values) = list.as_array() else {
      self.invalid(path, "Give a list of names or column settings.");
      return None;
    };
    let specs = column_list(values, path, visible, self)?;
    let mut result = Vec::new();
    for (i, spec) in specs.into_iter().enumerate() {
      let row = visible && i == 0;
      let previous = if row { original.first() } else { index_of(original, &spec.name).map(|index| &original[index]) };
      let mut column = previous.cloned().unwrap_or_else(|| new_column(spec.name.clone()));
      if row {
        column.name = spec.name;
      }
      if let Some(w) = spec.w {
        column.width_gr = gr(w);
      }
      if values[i].get("align").is_some_and(|value| !value.is_null()) {
        column.align = spec.align;
      }
      result.push(column);
    }
    Some(result)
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
      if let Ok(mapping) = TableRow::from_items(container, &child, row, &ordered)
        && cells.iter().any(|c| mapping.overflow.contains(&&c.id) && access.can_read(self.db, c))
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

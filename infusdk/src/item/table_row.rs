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

//! Table positions belong to a view. Map placements before following links or substituting work answers.

use std::collections::{HashMap, HashSet};

use super::{Item, ItemType, RelationshipToParent, TableColumn};
use crate::util::infu::InfuResult;
use crate::util::uid::Uid;

#[derive(Clone, Copy, serde::Serialize)]
pub struct RowAttachment<'a> {
  pub id: &'a Uid,
  pub field: Option<&'a str>,
  pub placeholder: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowCell<'a> {
  Row(&'a Uid),
  Attachment(&'a Uid),
  /// Empty. Reuse this placeholder's ordering.
  Replace(&'a Uid),
  /// Empty. Append this many unnamed placeholders before the new attachment.
  Append {
    gaps: usize,
  },
  /// Empty. Create a named attachment using the binding's trimmed spelling.
  Field(&'a str),
}

#[derive(Debug, PartialEq)]
pub struct TableRow<'a> {
  /// May differ from the row placement in column zero when the row is a link.
  pub holder_id: &'a Uid,
  pub cells: Vec<RowCell<'a>>,
  /// Includes real values in hidden columns, in attachment order.
  pub leftovers: Vec<&'a Uid>,
}

impl<'a> TableRow<'a> {
  /// Fill-like can start past the last configured column. Include extra positional
  /// columns up to `min_columns` for that operation.
  pub fn from_items(
    table: &'a Item,
    row: &'a Item,
    holder: &'a Item,
    ordered: &[&'a Item],
    min_columns: usize,
  ) -> Result<Self, String> {
    let columns = table.table_columns.as_deref().unwrap_or_default();
    let count = columns.len();
    let extra = std::iter::repeat_n(None, min_columns.saturating_sub(count));
    let visible = table.number_of_visible_columns.map_or(count, |n| n.max(0) as usize);
    resolve_table_row(
      &row.id,
      &holder.id,
      column_fields(columns).chain(extra),
      visible.min(count),
      ordered.iter().map(|item| RowAttachment {
        id: &item.id,
        field: item.field.as_deref(),
        placeholder: item.item_type == ItemType::Placeholder,
      }),
    )
  }

  /// Listings and work inputs can read hidden columns too. In that case only values
  /// without any column belong after the row, still in the holder's attachment order.
  fn outside_columns(&self) -> impl Iterator<Item = &'a Uid> + '_ {
    let mut assigned = HashSet::new();
    if !self.leftovers.is_empty() {
      for cell in &self.cells {
        if let RowCell::Attachment(id) = cell {
          assigned.insert(*id);
        }
      }
    }
    self.leftovers.iter().copied().filter(move |id| !assigned.contains(*id))
  }

  /// All values once, in column order followed by attachments without a column.
  pub fn ordered_attachments(&self) -> impl Iterator<Item = (Option<usize>, &'a Uid)> + '_ {
    self
      .cells
      .iter()
      .enumerate()
      .filter_map(|(index, cell)| match cell {
        RowCell::Attachment(id) => Some((Some(index), *id)),
        _ => None,
      })
      .chain(self.outside_columns().map(|id| (None, id)))
  }

  pub fn attachment_id(&self, column: usize) -> Option<&'a Uid> {
    match self.cells.get(column) {
      Some(RowCell::Attachment(id)) => Some(id),
      _ => None,
    }
  }
}

pub(crate) fn field_name(field: Option<&str>) -> Option<&str> {
  field.map(str::trim).filter(|name| !name.is_empty())
}

fn bind_column(named: &mut HashMap<String, usize>, column: usize, name: &str) -> Result<(), String> {
  if column == 0 {
    return Err("The row column cannot have a field binding.".into());
  }
  if named.insert(name.to_ascii_lowercase(), column).is_some() {
    return Err(format!("Duplicate column binding: {name}."));
  }
  Ok(())
}

/// The row heading never takes part in field lookup, even if it matches a later name.
pub fn column_fields(columns: &[TableColumn]) -> impl Iterator<Item = Option<&str>> {
  columns.iter().enumerate().map(|(index, column)| (index != 0).then_some(column.name.as_str()))
}

pub fn validate_columns(columns: &[TableColumn]) -> InfuResult<()> {
  validate_column_names(columns.iter().map(|c| c.name.as_str()))
}

/// Include the first column in the input so it is consistently exempt from field uniqueness.
pub fn validate_column_names<'a>(headings: impl Iterator<Item = &'a str>) -> InfuResult<()> {
  let mut names = HashSet::new();
  for name in headings.skip(1) {
    if name.is_empty() || name.trim() != name {
      return Err("A column field name must be trimmed and nonempty.".into());
    }
    if !names.insert(name.to_ascii_lowercase()) {
      return Err(format!("Duplicate column field: {name}.").into());
    }
  }
  Ok(())
}

impl Item {
  /// JSON input is trimmed on read. Reject noncanonical values constructed in memory so the
  /// item written into the live store and the one reconstructed by replay are identical.
  pub fn validate_fields(&self) -> InfuResult<()> {
    if let Some(name) = &self.field {
      if self.relationship_to_parent != RelationshipToParent::Attachment || self.parent_id.is_none() {
        return Err("Only attachments can have a field name.".into());
      }
      if self.item_type == ItemType::Placeholder {
        return Err("A placeholder cannot have a field name.".into());
      }
      if name.is_empty() || name.trim() != name {
        return Err("An attachment field name must be trimmed and nonempty.".into());
      }
    }
    if let Some(columns) = &self.table_columns {
      validate_columns(columns)?;
    }
    Ok(())
  }
}

/// Bindings include column zero and hidden columns. Supply all placements in attachment order,
/// including unreadable ones so their slots stay occupied. Callers must check access before
/// exposing any IDs or counts, following a link, or writing to the holder.
pub fn resolve_table_row<'a>(
  row_id: &'a Uid,
  holder_id: &'a Uid,
  bindings: impl IntoIterator<Item = Option<&'a str>>,
  visible_columns: usize,
  attachments: impl IntoIterator<Item = RowAttachment<'a>>,
) -> Result<TableRow<'a>, String> {
  let mut cells = vec![RowCell::Row(row_id)];
  let mut named = HashMap::new();
  let mut positional = Vec::new();
  for (column, binding) in bindings.into_iter().enumerate() {
    if let Some(name) = field_name(binding) {
      bind_column(&mut named, column, name)?;
      cells.push(RowCell::Field(name));
    } else if column > 0 {
      positional.push(column);
      cells.push(RowCell::Append { gaps: 0 });
    }
  }

  let mut leftovers = Vec::new();
  let mut seen = HashSet::new();
  let mut positions = positional.into_iter();
  for attachment in attachments {
    let column = if let Some(name) = field_name(attachment.field) {
      if attachment.placeholder {
        return Err("A placeholder cannot have a field name.".into());
      }
      let key = name.to_ascii_lowercase();
      let column = named.get(&key).copied();
      if !seen.insert(key) {
        return Err(format!("Duplicate attachment field: {name}."));
      }
      column
    } else {
      positions.next()
    };
    if let Some(index) = column {
      cells[index] =
        if attachment.placeholder { RowCell::Replace(attachment.id) } else { RowCell::Attachment(attachment.id) };
    }
    if !attachment.placeholder && column.is_none_or(|index| index >= visible_columns) {
      leftovers.push(attachment.id);
    }
  }
  for (gaps, index) in positions.enumerate() {
    cells[index] = RowCell::Append { gaps };
  }
  Ok(TableRow { holder_id, cells, leftovers })
}

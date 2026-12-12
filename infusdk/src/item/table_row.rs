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

use super::{Item, ItemType};
use crate::util::uid::Uid;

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
  /// Stored items currently have captions only. Fill-like also supports a source past the last
  /// configured column, so callers can request additional positional columns for that operation.
  pub fn from_items(
    table: &'a Item,
    row: &'a Item,
    holder: &'a Item,
    ordered: &[&'a Item],
    min_columns: usize,
  ) -> Result<Self, String> {
    let count = table.table_columns.as_ref().map_or(0, Vec::len);
    let visible = table.number_of_visible_columns.map_or(count, |n| n.max(0) as usize);
    resolve_table_row(
      &row.id,
      &holder.id,
      std::iter::repeat_n(None, count.max(min_columns)),
      visible.min(count),
      ordered.iter().map(|item| RowAttachment {
        id: &item.id,
        field: None,
        placeholder: item.item_type == ItemType::Placeholder,
      }),
    )
  }

  pub fn attachment_id(&self, column: usize) -> Option<&'a Uid> {
    match self.cells.get(column) {
      Some(RowCell::Attachment(id)) => Some(id),
      _ => None,
    }
  }
}

fn field_name(field: Option<&str>) -> Option<&str> {
  field.map(str::trim).filter(|name| !name.is_empty())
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
    let field = field_name(binding);
    if column == 0 {
      if field.is_some() {
        return Err("The row column cannot have a field binding.".into());
      }
    } else if let Some(name) = field {
      if named.insert(name.to_ascii_lowercase(), column).is_some() {
        return Err(format!("Duplicate column binding: {name}."));
      }
      cells.push(RowCell::Field(name));
    } else {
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

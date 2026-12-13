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
  /// Empty cell. Its name is the field to create on the holder.
  Field(&'a str),
}

#[derive(Debug, PartialEq)]
pub struct TableRow<'a> {
  /// May differ from the row placement in column zero when the row is a link.
  pub holder_id: &'a Uid,
  pub cells: Vec<RowCell<'a>>,
  /// Unnamed placements in attachment order.
  pub inline: Vec<&'a Uid>,
  /// Named placements outside the visible columns, including hidden fields.
  pub overflow: Vec<&'a Uid>,
}

impl<'a> TableRow<'a> {
  pub fn from_items(table: &'a Item, row: &'a Item, holder: &'a Item, ordered: &[&'a Item]) -> Result<Self, String> {
    let columns = table.table_columns.as_deref().unwrap_or_default();
    let count = columns.len();
    let visible = table.number_of_visible_columns.map_or(count, |n| n.max(0) as usize);
    resolve_table_row(
      &row.id,
      &holder.id,
      columns,
      visible.min(count),
      ordered.iter().map(|item| RowAttachment {
        id: &item.id,
        field: item.field.as_deref(),
        placeholder: item.item_type == ItemType::Placeholder,
      }),
    )
  }

  /// All values once. Full listings include hidden fields in column order,
  /// then unnamed placements and fields with no configured column.
  pub fn ordered_attachments(&self) -> impl Iterator<Item = (Option<usize>, &'a Uid)> + '_ {
    let configured: HashSet<_> = self
      .cells
      .iter()
      .filter_map(|cell| match cell {
        RowCell::Attachment(id) => Some(*id),
        _ => None,
      })
      .collect();
    self
      .cells
      .iter()
      .enumerate()
      .filter_map(|(index, cell)| match cell {
        RowCell::Attachment(id) => Some((Some(index), *id)),
        _ => None,
      })
      .chain(self.inline.iter().copied().map(|id| (None, id)))
      .chain(self.overflow.iter().copied().filter(move |id| !configured.contains(id)).map(|id| (None, id)))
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

pub fn validate_columns(columns: &[TableColumn]) -> InfuResult<()> {
  validate_column_names(columns.iter().map(|c| c.name.as_str()))
}

/// Match generatedColumnNames in the browser. A generated suffix must never take
/// the name of a later, explicit heading.
pub fn generated_column_names(mut headings: Vec<String>) -> Vec<String> {
  let mut reserved: HashSet<_> = headings.iter().skip(1).map(|name| name.trim().to_ascii_lowercase()).collect();
  let mut seen = HashSet::new();
  for (index, heading) in headings.iter_mut().enumerate().skip(1) {
    let text = heading.trim();
    if !text.is_empty() && seen.insert(text.to_ascii_lowercase()) {
      *heading = text.to_owned();
      continue;
    }
    let base = if text.is_empty() { format!("col {index}") } else { text.to_owned() };
    let mut next = base.clone();
    let mut suffix = 2;
    while !reserved.insert(next.to_ascii_lowercase()) {
      next = format!("{base} ({suffix})");
      suffix += 1;
    }
    *heading = next;
  }
  headings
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
  /// Whether a visible attachment column in this view selects the field.
  pub fn shows_field(&self, field: &str) -> bool {
    self
      .table_columns
      .iter()
      .flatten()
      .take(self.number_of_visible_columns.map_or(usize::MAX, |count| count.max(0) as usize))
      .skip(1)
      .any(|col| col.name.eq_ignore_ascii_case(field))
  }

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

/// Map all configured fields, including hidden columns. Check access on
/// placements before exposing their IDs, counts or any linked content.
pub fn resolve_table_row<'a>(
  row_id: &'a Uid,
  holder_id: &'a Uid,
  columns: &'a [TableColumn],
  visible_columns: usize,
  attachments: impl IntoIterator<Item = RowAttachment<'a>>,
) -> Result<TableRow<'a>, String> {
  let mut cells = vec![RowCell::Row(row_id)];
  let mut named = HashMap::new();
  for (index, column) in columns.iter().enumerate().skip(1) {
    let name = column.name.trim();
    if name.is_empty() || named.insert(name.to_ascii_lowercase(), index).is_some() {
      return Err("Expected unique, nonempty column field names.".into());
    }
    cells.push(RowCell::Field(name));
  }

  let mut inline = Vec::new();
  let mut overflow = Vec::new();
  let mut seen = HashSet::new();
  for attachment in attachments {
    let Some(name) = field_name(attachment.field) else {
      if !attachment.placeholder {
        inline.push(attachment.id);
      }
      continue;
    };
    if attachment.placeholder {
      return Err("A placeholder cannot have a field name.".into());
    }
    let key = name.to_ascii_lowercase();
    let column = named.get(&key).copied();
    if !seen.insert(key) {
      return Err(format!("Duplicate attachment field: {name}."));
    }
    if let Some(index) = column {
      cells[index] = RowCell::Attachment(attachment.id);
    }
    if column.is_none_or(|index| index >= visible_columns) {
      overflow.push(attachment.id);
    }
  }
  Ok(TableRow { holder_id, cells, inline, overflow })
}

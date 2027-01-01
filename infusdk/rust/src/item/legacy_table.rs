// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Item logs through v44. A caption alone never selects an attachment in these logs.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use super::TableColumn;
use super::table_row::RowAttachment;
use crate::util::infu::InfuResult;
use crate::util::json;
use crate::util::uid::Uid;

#[derive(Clone, Debug, PartialEq)]
pub struct LegacyColumn {
  pub caption: String,
  pub field: Option<String>,
  pub width_gr: i64,
  pub align: Option<super::TableColumnAlign>,
}

pub fn read_columns(record: &Map<String, Value>) -> InfuResult<Option<Vec<LegacyColumn>>> {
  let Some(value) = record.get("tableColumns") else { return Ok(None) };
  let mut columns = Vec::new();
  let mut fields = HashSet::new();
  for value in value.as_array().ok_or("Expected a tableColumns array.")? {
    let object = value.as_object().ok_or("Expected a column object.")?;
    let TableColumn { name, width_gr, align } = json::read_column(object)?;
    let field = json::get_field_name(object)?;
    if let Some(name) = &field {
      if columns.is_empty() {
        return Err("The row column cannot have a field binding.".into());
      }
      if !fields.insert(name.to_ascii_lowercase()) {
        return Err(format!("Duplicate column binding: {name}.").into());
      }
    }
    columns.push(LegacyColumn { caption: name, field, width_gr, align });
  }
  Ok(Some(columns))
}

pub enum LegacyCell<'a> {
  Row(&'a Uid),
  Attachment(&'a Uid),
  Gap(&'a Uid),
  Empty,
}

pub struct LegacyRow<'a> {
  pub cells: Vec<LegacyCell<'a>>,
  pub leftovers: Vec<&'a Uid>,
}

/// Supply all configured columns, including hidden ones, and all placements in their old order.
pub fn resolve_row<'a>(
  row_id: &'a Uid,
  columns: &'a [LegacyColumn],
  visible_columns: usize,
  attachments: impl IntoIterator<Item = RowAttachment<'a>>,
) -> Result<LegacyRow<'a>, String> {
  let mut cells = vec![LegacyCell::Row(row_id)];
  let mut named = HashMap::new();
  let mut positional = Vec::new();
  for (column, spec) in columns.iter().enumerate().skip(1) {
    if let Some(field) = &spec.field {
      named.insert(field.to_ascii_lowercase(), column);
    } else {
      positional.push(column);
    }
    cells.push(LegacyCell::Empty);
  }
  let mut positions = positional.into_iter();
  let mut leftovers = Vec::new();
  let mut seen = HashSet::new();
  for attachment in attachments {
    let column = if let Some(field) = attachment.field {
      let key = field.to_ascii_lowercase();
      if attachment.placeholder || !seen.insert(key.clone()) {
        return Err("Invalid or duplicate legacy attachment field.".into());
      }
      named.get(&key).copied()
    } else {
      positions.next()
    };
    if let Some(index) = column {
      cells[index] =
        if attachment.placeholder { LegacyCell::Gap(attachment.id) } else { LegacyCell::Attachment(attachment.id) };
    }
    if !attachment.placeholder && column.is_none_or(|index| index >= visible_columns) {
      leftovers.push(attachment.id);
    }
  }
  Ok(LegacyRow { cells, leftovers })
}

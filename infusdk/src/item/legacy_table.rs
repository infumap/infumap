// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Item logs through v44. A caption alone never selects an attachment in these logs.

use serde_json::{Map, Value};

use super::TableColumn;
use super::table_row::{RowAttachment, TableRow, resolve_table_row};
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
  let mut fields = std::collections::HashSet::new();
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

/// Supply all configured columns, including hidden ones, and all placements in their old order.
pub fn resolve_row<'a>(
  row_id: &'a Uid,
  holder_id: &'a Uid,
  columns: &'a [LegacyColumn],
  visible_columns: usize,
  attachments: impl IntoIterator<Item = RowAttachment<'a>>,
) -> Result<TableRow<'a>, String> {
  resolve_table_row(row_id, holder_id, columns.iter().map(|c| c.field.as_deref()), visible_columns, attachments)
}

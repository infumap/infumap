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

//! Table addresses in chat calls. Keep table numbers through parsing and validation. Only an
//! attachment destination needs to translate a column to a slot.

use infusdk::item::Item;
use infusdk::util::uid::Uid;
use serde_json::Value;

use super::container_fragments::{Access, is_tabular, item_label};
use crate::storage::db::Db;

/// A column can require a large number of placeholders. Keep the same bound for column and slot writes.
pub const MAX_ATTACHMENT_INDEX: usize = 1000;

/// Relative recipe inputs require a heading on every row's table, so their errors must not
/// suggest a numeric fallback that such inputs can't store.
pub fn named_index<'a>(name: &str, names: impl Iterator<Item = &'a str>) -> Result<usize, String> {
  let mut found = names.enumerate().filter(|(_, candidate)| candidate.trim().eq_ignore_ascii_case(name.trim()));
  match (found.next(), found.next()) {
    (Some((index, _)), None) => Ok(index),
    (Some(_), Some(_)) => Err(format!("More than one column is named \"{name}\".")),
    _ => Err(format!("This table has no column \"{name}\".")),
  }
}

pub fn input_label(db: &Db, access: &Access, id: &Uid, index: i64) -> String {
  db.item
    .get(id)
    .ok()
    .filter(|table| access.can_read_contents(db, table))
    .map(|table| destination(table, index as usize))
    .unwrap_or_else(|| "unavailable column".to_owned())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Column {
  Number(usize),
  Name(String),
}

impl Column {
  pub fn parse(value: &Value) -> Result<Self, String> {
    match value {
      Value::String(name) if !name.trim().is_empty() => Ok(Self::Name(name.trim().to_owned())),
      _ => value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .map(Self::Number)
        .ok_or_else(|| "Give a nonempty column heading or a whole column number starting at 0.".to_owned()),
    }
  }

  pub fn resolve<'a>(&self, names: impl ExactSizeIterator<Item = &'a str> + Clone) -> Result<usize, String> {
    let result = match self {
      Self::Number(index) if *index < names.len() => Ok(*index),
      Self::Number(index) => Err(format!("There is no column {index}.")),
      Self::Name(name) => named_index(name, names.clone()),
    };
    result.map_err(|error| {
      let choices = names.enumerate().map(|(index, name)| address(index, name)).collect::<Vec<_>>();
      format!("{error} Its columns are {}. Copy a column number.", choices.join(", "))
    })
  }

  pub fn in_table(&self, table: &Item) -> Result<usize, String> {
    if !is_tabular(table) {
      return Err("A column needs a table or a page with the table layout.".to_owned());
    }
    self.resolve(table.table_columns.as_deref().unwrap_or_default().iter().map(|col| col.name.as_str()))
  }

  pub fn attachment_slot(&self, table: Option<&Item>) -> Result<usize, String> {
    let table = table.ok_or("Only a table row takes \"column\" with \"attachTo\".")?;
    let slot = self
      .in_table(table)?
      .checked_sub(1)
      .ok_or_else(|| "Column 0 is the row item itself. Choose an attachment column, 1 or more.".to_owned())?;
    if slot > MAX_ATTACHMENT_INDEX {
      return Err(format!("Choose a column up to {}.", MAX_ATTACHMENT_INDEX + 1));
    }
    Ok(slot)
  }
}

pub fn address(index: usize, name: &str) -> String {
  let name = name.trim();
  if name.is_empty() { format!("{index} (unnamed)") } else { format!("{index} {}", Value::from(name)) }
}

pub fn destination(table: &Item, index: usize) -> String {
  format!("{} of {}", label(table, index), item_label(table))
}

/// Include the number even for named columns so two identical headings are distinguishable in a preview.
pub fn label(table: &Item, index: usize) -> String {
  let column = table.table_columns.as_ref().and_then(|cols| cols.get(index));
  let name = column.map(|col| col.name.trim()).unwrap_or("");
  let mut label =
    if name.is_empty() { format!("column {index}") } else { format!("column {} ({index})", Value::from(name)) };
  if let Some(field) = column.and_then(|col| col.field.as_deref()) {
    label.push_str(&format!(" (field {})", Value::from(field)));
  }
  label
}

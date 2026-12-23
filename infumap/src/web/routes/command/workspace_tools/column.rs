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

//! Column addresses are for reading and sorting a view. Attachments use field names.

use infusdk::item::Item;
use serde_json::Value;

/// The first heading can also name a field. In that case use 0 (or an attached
/// input for a recipe) to request the row itself.
pub fn named_index<'a>(name: &str, mut names: impl Iterator<Item = &'a str>) -> Result<usize, String> {
  let matches = |candidate: &str| candidate.trim().eq_ignore_ascii_case(name.trim());
  let row = names.next().is_some_and(matches);
  let mut fields = names.enumerate().filter(|(_, candidate)| matches(candidate));
  match (fields.next(), fields.next()) {
    (Some((index, _)), None) => Ok(index + 1),
    (Some(_), Some(_)) => Err(format!("More than one column is named \"{name}\".")),
    _ if row => Ok(0),
    _ => Err(format!("This table has no column \"{name}\".")),
  }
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
        .ok_or_else(|| "Give a visible field name.".to_owned()),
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
      format!(
        r#"{error} Its columns are {}. Use a field name. For the first column, set "sort" to "title" or "title_desc"."#,
        choices.join(", ")
      )
    })
  }
}

pub fn address(index: usize, name: &str) -> String {
  let name = name.trim();
  if name.is_empty() { format!("{index} (unnamed)") } else { format!("{index} {}", Value::from(name)) }
}

/// Include the number even for named columns so two identical headings are distinguishable in a preview.
pub fn label(table: &Item, index: usize) -> String {
  let column = table.table_columns.as_ref().and_then(|cols| cols.get(index));
  let name = column.map(|col| col.name.trim()).unwrap_or("");
  if name.is_empty() { format!("column {index}") } else { format!("column {} ({index})", Value::from(name)) }
}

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

use std::{fmt::Write, num::ParseIntError};

pub fn decode_hex(s: &str) -> Result<Vec<u8>, ParseIntError> {
  (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16)).collect()
}

pub fn encode_hex(bytes: &[u8]) -> String {
  let mut s = String::with_capacity(bytes.len() * 2);
  for &b in bytes {
    write!(&mut s, "{:02x}", b).unwrap();
  }
  s
}

/// Split pipe-delimited Markdown cells, preserving escaped pipes as content.
pub(crate) fn split_markdown_table_row(line: &str) -> Option<Vec<String>> {
  let mut body = line.trim();
  if body.is_empty() {
    return None;
  }

  if body.starts_with('|') {
    body = &body[1..];
  }
  if body.ends_with('|') && (body.len() < 2 || !body[..body.len() - 1].ends_with('\\')) {
    body = &body[..body.len() - 1];
  }

  let mut cells = Vec::new();
  let mut cell = String::new();
  let mut saw_separator = false;
  let mut chars = body.chars().peekable();
  while let Some(ch) = chars.next() {
    if ch == '\\' && chars.peek() == Some(&'|') {
      cell.push('|');
      chars.next();
      continue;
    }
    if ch == '|' {
      cells.push(cell.trim().to_owned());
      cell.clear();
      saw_separator = true;
      continue;
    }
    cell.push(ch);
  }
  cells.push(cell.trim().to_owned());

  if !saw_separator || cells.len() < 2 {
    return None;
  }
  Some(cells)
}

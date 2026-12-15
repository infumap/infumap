// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

use std::collections::BTreeMap;

use super::PDF_FRAGMENT_HARD_LIMIT_CHARS;
use super::splitting::StructuredFragments;
use super::types::PdfFragmentBlock;
use crate::util::str::split_markdown_table_row as cells;

fn separator(line: &str) -> bool {
  line.contains('|')
    && cells(line).is_some_and(|columns| {
      columns.iter().all(|column| {
        let dashes = column.trim_matches(':');
        !dashes.is_empty() && dashes.bytes().all(|c| c == b'-')
      })
    })
}

pub(super) struct Note {
  marker: Option<String>,
  pub(super) text: String,
  pub(super) end: usize,
  pub(super) attached: bool,
}

impl Note {
  fn applies(&self, text: &str) -> bool {
    self.marker.as_ref().is_none_or(|marker| text.contains(marker))
  }

  fn referenced_by(&self, table: &[&str]) -> bool {
    // Leave definitions longer than a whole fragment at their original
    // position, even if many tables use the same marker.
    self.text.len() <= PDF_FRAGMENT_HARD_LIMIT_CHARS && table.iter().any(|line| self.applies(line))
  }
}

fn note(lines: &[&str], start: usize, marker: Option<&str>) -> Note {
  // Only indented continuations belong to the definition. A following
  // paragraph or list at the same level is separate content.
  let mut end = start + 1;
  while end < lines.len() {
    let line = lines[end];
    if line.trim().is_empty() || !(line.starts_with("  ") || line.starts_with('\t')) {
      break;
    }
    end += 1;
  }
  Note { marker: marker.map(str::to_owned), text: lines[start..end].join("\n"), end, attached: false }
}

pub(super) fn definition_at(lines: &[&str], index: usize) -> Option<Note> {
  let line = lines[index].trim();
  let (label, _) = line.strip_prefix("[^")?.split_once("]:")?;
  if label.is_empty() || label.contains([']', '[']) {
    return None;
  }
  let marker = &line[..label.len() + "[^]".len()];
  Some(note(lines, index, Some(marker)))
}

fn adjacent_note(lines: &[&str], index: usize, table: &[&str]) -> Option<Note> {
  let line = lines[index].trim();
  let first = line.split_whitespace().next()?.trim_end_matches(':');
  // A printed marker must actually occur in this table. In particular,
  // "1. ..." and "* ..." are usually the start of another list.
  let paired = (first.starts_with('[') && first.ends_with(']')) || (first.starts_with('(') && first.ends_with(')'));
  let symbol = first.chars().all(|c| "⁰¹²³⁴⁵⁶⁷⁸⁹†‡".contains(c));
  if !first.is_empty() && (paired || symbol) && table.iter().any(|row| row.contains(first)) {
    return Some(note(lines, index, Some(first)));
  }
  // Accept an adjacent caption-style label only with explicit punctuation.
  let (label, _) = line.trim_start_matches(['>', ' ']).split_once(':')?;
  let label = label.trim_matches(['*', '_', ' ']).to_ascii_lowercase();
  matches!(label.as_str(), "note" | "notes" | "source" | "sources" | "footnote" | "footnotes")
    .then(|| note(lines, index, None))
}

// Limit repetition to notes that fit beside the data they qualify. A
// very long note must not be copied into every row or every column slice.
#[derive(Default)]
struct TableNotes<'a> {
  inline: Vec<&'a Note>,
  separate: BTreeMap<usize, &'a Note>,
}

impl<'a> TableNotes<'a> {
  fn add(&mut self, note: &'a Note) {
    if note.text.len() > PDF_FRAGMENT_HARD_LIMIT_CHARS {
      self.separate.insert(note.end, note);
    } else {
      self.inline.push(note);
    }
  }

  fn suffix(&self, text: &str) -> String {
    let mut result = String::new();
    for note in &self.inline {
      if note.applies(text) {
        result.push_str(if result.is_empty() { "\n\n" } else { "\n" });
        result.push_str(&note.text);
        if result.len() > PDF_FRAGMENT_HARD_LIMIT_CHARS {
          break;
        }
      }
    }
    result
  }

  fn fits(&self, out: &StructuredFragments, text: &str) -> bool {
    out.fits(text) && out.fits(&format!("{text}{}", self.suffix(text)))
  }

  // Reserve room for the value when splitting a field. A long note that
  // doesn't fit here might still fit beside another reference to it.
  fn push_field(&mut self, out: &mut StructuredFragments, prefix: &str, value: &str) {
    let fixed = format!("{prefix}{}", &value[..value.floor_char_boundary(PDF_FRAGMENT_HARD_LIMIT_CHARS / 4)]);
    let mut suffix = String::new();
    for note in &self.inline {
      if !note.applies(prefix) && !note.applies(value) {
        continue;
      }
      let candidate = format!("{suffix}\n\n{}", note.text);
      if out.fits(&format!("{fixed}{candidate}")) {
        suffix = candidate;
      } else {
        self.separate.insert(note.end, note);
      }
    }
    out.push(prefix, value, &suffix);
  }
}

pub(super) fn table_at(
  lines: &[&str],
  start: usize,
  page_number: usize,
  headings: &[String],
  definitions: &mut BTreeMap<usize, Note>,
) -> Option<(Vec<PdfFragmentBlock>, usize)> {
  if !lines[start].contains('|') || !separator(lines.get(start + 1)?) {
    return None;
  }
  let columns = cells(lines[start])?;
  let mut end = start + 2;
  while end < lines.len() && lines[end].contains('|') && cells(lines[end]).is_some() {
    if definitions.contains_key(&end) || lines.get(end + 1).is_some_and(|line| separator(line)) {
      break;
    }
    end += 1;
  }
  let rows = &lines[start + 2..end];
  let table = &lines[start..end];
  if rows.is_empty() {
    return None;
  }
  let mut adjacent = Vec::new();
  let mut next = end;
  while next < lines.len() {
    if let Some(definition) = definitions.get(&next) {
      if !definition.referenced_by(table) {
        break;
      }
      next = definition.end;
    } else if lines[next].trim().is_empty() {
      next += 1;
    } else if lines.get(next + 1).is_some_and(|line| separator(line)) {
      break;
    } else if let Some(note) = adjacent_note(lines, next, table) {
      next = note.end;
      adjacent.push(note);
    } else {
      break;
    }
  }

  let mut notes = TableNotes::default();
  if table.iter().any(|line| line.contains("[^")) {
    for definition in definitions.values_mut() {
      if definition.referenced_by(table) {
        definition.attached = true;
        notes.add(definition);
      }
    }
  }
  for note in &adjacent {
    notes.add(note);
  }
  let header = lines[start..start + 2].join("\n");
  let mut out = StructuredFragments::new(page_number, headings);
  let mut body = header.clone();
  for row in rows {
    let candidate = format!("{body}\n{row}");
    if notes.fits(&out, &candidate) {
      body = candidate;
      continue;
    }
    if body.len() > header.len() {
      out.push("", &body, &notes.suffix(&body));
      body.clone_from(&header);
    }
    let single = format!("{header}\n{row}");
    if notes.fits(&out, &single) {
      body = single;
    } else {
      wide_row(&mut out, &columns, &cells(row)?, &mut notes);
    }
  }
  if body.len() > header.len() {
    out.push("", &body, &notes.suffix(&body));
  }
  for note in notes.separate.values() {
    out.push("", &note.text, "");
  }
  Some((out.blocks, next))
}

fn wide_row(out: &mut StructuredFragments, columns: &[String], values: &[String], notes: &mut TableNotes<'_>) {
  // A wide row must carry its first field and the relevant column labels
  // even when a value alone takes several fragments.
  let field = |i: usize| format!("{} = ", columns.get(i).map_or("", String::as_str));
  let mut key = format!("{}{}", field(0), values[0]);
  if key.len() > PDF_FRAGMENT_HARD_LIMIT_CHARS / 4 {
    notes.push_field(out, &field(0), &values[0]);
    key.truncate(key.floor_char_boundary(120));
    key.push('…');
  }
  let mut slice = key.clone();
  for i in 1..values.len().max(columns.len()) {
    let label = field(i);
    let value = values.get(i).map_or("", String::as_str);
    let candidate = format!("{slice}\n{label}{value}");
    if notes.fits(out, &candidate) {
      slice = candidate;
      continue;
    }
    if slice != key {
      out.push("", &slice, &notes.suffix(&slice));
      slice.clone_from(&key);
    }
    let prefix = format!("{key}\n{label}");
    let single = format!("{prefix}{value}");
    if notes.fits(out, &single) {
      slice = single;
    } else {
      notes.push_field(out, &prefix, value);
    }
  }
  if slice != key {
    out.push("", &slice, &notes.suffix(&slice));
  }
}

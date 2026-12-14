// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::rendering::render_pdf_fragment_text;
use super::splitting::estimate_fragment_token_count;
use super::types::PdfFragmentBlock;
use super::{PDF_FRAGMENT_HARD_LIMIT_CHARS, PDF_FRAGMENT_HARD_LIMIT_TOKENS};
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

fn note(line: &str) -> bool {
  let text = line.trim_start_matches(['#', '>', '-', ' ', '*', '_']).to_ascii_lowercase();
  let label = text.split([':', ' ', '*', '_']).next().unwrap_or("");
  matches!(label, "note" | "notes" | "source" | "sources" | "footnote" | "footnotes")
    || text.starts_with("[^")
    || text.starts_with(['¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹', '†', '‡'])
    || line.starts_with("* ")
    || line.starts_with('*') && !line.starts_with("**")
    || text
      .trim_start_matches(['(', '['])
      .split_once([')', ']', '.'])
      .is_some_and(|(n, rest)| n.parse::<u16>().is_ok() && rest.starts_with(' '))
}

pub(super) fn table_at(
  lines: &[&str],
  start: usize,
  page_number: usize,
  headings: &[String],
) -> Option<(Vec<PdfFragmentBlock>, usize)> {
  if !lines[start].contains('|') || !separator(lines.get(start + 1)?) {
    return None;
  }
  let columns = cells(lines[start])?;
  let mut end = start + 2;
  while end < lines.len() && lines[end].contains('|') && cells(lines[end]).is_some() {
    if lines.get(end + 1).is_some_and(|line| separator(line)) {
      break;
    }
    end += 1;
  }
  let rows = &lines[start + 2..end];
  let table = &lines[start..end];
  if rows.is_empty() {
    return None;
  }

  // Only take adjacent, explicitly labelled notes on this physical page.
  // Do not attach the next table's qualifiers to every earlier table.
  let mut notes = Vec::new();
  let mut continuation = false;
  while end < lines.len() {
    if lines[end].is_empty() {
      continuation = false;
    } else if !lines[end].contains('|')
      && (note(lines[end])
        || continuation && !lines[end].starts_with(['#', '*', '-'])
        || !notes.is_empty() && lines[end].starts_with("- "))
    {
      notes.push(lines[end]);
      continuation = true;
    } else {
      break;
    }
    end += 1;
  }
  // A page can collect Markdown footnotes below several panels. Include
  // only the definitions actually referenced by this table.
  if table.iter().any(|line| line.contains("[^")) {
    for line in lines {
      if let Some((marker, _)) = line.split_once("]:")
        && marker.starts_with("[^")
        && !notes.contains(line)
        && table.iter().any(|row| row.contains(&line[..marker.len() + 1]))
      {
        notes.push(*line);
      }
    }
  }
  let header = lines[start..start + 2].join("\n");
  let notes = if notes.is_empty() { String::new() } else { format!("\n\n{}", notes.join("\n")) };
  let mut out = Vec::new();
  let block = |text| PdfFragmentBlock { page_number, headings: headings.to_vec(), text, table: true };
  let fits = |text: &str| {
    if text.len() > PDF_FRAGMENT_HARD_LIMIT_CHARS {
      return false;
    }
    let rendered = render_pdf_fragment_text(page_number, page_number, &[block(text.to_owned())]);
    rendered.len() <= PDF_FRAGMENT_HARD_LIMIT_CHARS
      && estimate_fragment_token_count(&rendered) <= PDF_FRAGMENT_HARD_LIMIT_TOKENS
  };
  // A long notes section may itself need several fragments. Keep it once
  // on the same page if repeating it would crowd out the rows.
  let repeat = notes.is_empty()
    || fits(&format!("{header}\n{}{notes}", rows[0]))
    || notes.len() <= PDF_FRAGMENT_HARD_LIMIT_CHARS / 4 && fits(&notes);
  let suffix = if repeat { notes.as_str() } else { "" };
  let mut body = String::new();
  for row in rows {
    if !body.is_empty() && !fits(&format!("{header}{body}\n{row}{suffix}")) {
      out.push(block(format!("{header}{body}{suffix}")));
      body.clear();
    }
    if body.is_empty() && !fits(&format!("{header}\n{row}{suffix}")) {
      // A single wide row won't fit. Pair each value with its own column
      // and repeat the row key so a number never changes columns on split.
      let values = cells(row)?;
      let field = |i: usize| {
        format!("{} = {}", columns.get(i).map_or("", String::as_str), values.get(i).map_or("", String::as_str))
      };
      let mut key = field(0);
      if !fits(&key) {
        // A giant first cell must not be copied once per remaining column.
        out.push(block(std::mem::take(&mut key)));
      }
      let mut slice = key.clone();
      for i in 1..values.len().max(columns.len()) {
        let value = field(i);
        if slice != key && !fits(&format!("{slice}\n{value}{suffix}")) {
          out.push(block(format!("{slice}{suffix}")));
          slice.clone_from(&key);
        }
        slice.push('\n');
        slice.push_str(&value);
      }
      out.push(block(format!("{slice}{suffix}")));
    } else {
      body.push('\n');
      body.push_str(row);
    }
  }
  if !body.is_empty() {
    out.push(block(format!("{header}{body}{suffix}")));
  }
  if !repeat {
    out.push(block(notes.trim().to_owned()));
  }

  // An individual cell or footnote can exceed even the hard limit. Preserve
  // all of its text and split on UTF-8 boundaries after rendering headings.
  let mut result = Vec::new();
  for part in out {
    if fits(&part.text) {
      result.push(part);
      continue;
    }
    let text = render_pdf_fragment_text(page_number, page_number, &[part]);
    for text in super::splitting::split_pdf_block_text(&text) {
      result.push(PdfFragmentBlock { page_number, headings: vec![], text, table: true });
    }
  }
  Some((result, end))
}

// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::splitting::StructuredFragments;
use super::types::PdfFragmentBlock;

pub(super) struct Code {
  open: String,
  body: String,
  close: String,
}

impl Code {
  pub(super) fn fragments(&self, page: usize, headings: &[String]) -> Vec<PdfFragmentBlock> {
    let mut out = StructuredFragments::new(page, headings);
    out.push(&format!("{}\n", self.open), &self.body, &format!("\n{}", self.close));
    out.blocks
  }
}

fn indented(line: &str) -> bool {
  line.starts_with("    ") || line.trim_start_matches(' ').starts_with('\t')
}

pub(super) fn code_at(lines: &[&str], start: usize) -> Option<(Code, usize)> {
  let line = lines[start];
  if line.trim().is_empty() {
    return None;
  }
  if indented(line) {
    if start > 0 {
      let previous = lines[start - 1].trim();
      if !previous.is_empty() && !previous.trim_start_matches('#').starts_with(' ') {
        return None;
      }
    }
    let mut end = start + 1;
    while end < lines.len() && (lines[end].trim().is_empty() || indented(lines[end])) {
      end += 1;
    }
    while lines[end - 1].trim().is_empty() {
      end -= 1;
    }
    // Downstream storage trims fragment edges. Enclose indented examples
    // so even the first line of a continuation keeps its original spaces.
    let body = lines[start..end].join("\n");
    let longest = lines[start..end].iter().map(|s| s.trim_start().chars().take_while(|c| *c == '`').count()).max()?;
    let fence = "`".repeat(3.max(longest + 1));
    return Some((Code { open: fence.clone(), body, close: fence }, end));
  }

  let open = line.trim();
  let marker = open.chars().next()?;
  if !matches!(marker, '`' | '~') {
    return None;
  }
  let width = open.chars().take_while(|ch| *ch == marker).count();
  if width < 3 || marker == '`' && open[width..].contains('`') {
    return None;
  }
  let close = &open[..width];
  let mut end = start + 1;
  while end < lines.len() {
    let candidate = lines[end].trim();
    if !indented(lines[end]) && candidate.starts_with(close) && candidate.chars().all(|ch| ch == marker) {
      break;
    }
    end += 1;
  }
  // An unclosed fence ends at the physical page boundary.
  let code = Code { open: open.to_owned(), body: lines[start + 1..end].join("\n"), close: close.to_owned() };
  Some((code, (end + 1).min(lines.len())))
}

use std::collections::BTreeMap;

use reqwest::Url;

use super::super::normalized_text;
use super::code::code_at;
use super::tables::{definition_at, table_at};
use super::types::{PdfFragmentBlock, ResolvedPdfPage};

pub(super) fn build_pdf_text_blocks(pages: &[ResolvedPdfPage]) -> Vec<PdfFragmentBlock> {
  let mut blocks = Vec::new();
  let mut heading_stack = Vec::<String>::new();
  let mut levels = Vec::new();

  for page in pages {
    let first_block = blocks.len();
    let mut page_headings = Vec::new();
    let mut paragraph_lines = Vec::<String>::new();
    let lines = page.text.lines().collect::<Vec<_>>();
    // Definitions can follow several tables. Index them once per page,
    // excluding examples of Markdown inside code.
    let mut code = BTreeMap::new();
    let mut definitions = BTreeMap::new();
    let mut index = 0;
    while index < lines.len() {
      if let Some((example, next)) = code_at(&lines, index) {
        code.insert(index, (example, next));
        index = next;
      } else if let Some(note) = definition_at(&lines, index) {
        let next = note.end;
        definitions.insert(index, note);
        index = next;
      } else {
        index += 1;
      }
    }
    let mut index = 0;
    while index < lines.len() {
      if let Some((example, next)) = code.remove(&index) {
        flush_pdf_paragraph_block(&mut blocks, &mut paragraph_lines, page.page_number, &heading_stack);
        blocks.extend(example.fragments(page.page_number, &heading_stack));
        index = next;
        continue;
      }
      if let Some(note) = definitions.get(&index) {
        flush_pdf_paragraph_block(&mut blocks, &mut paragraph_lines, page.page_number, &heading_stack);
        if !note.attached {
          blocks.push(PdfFragmentBlock {
            page_number: page.page_number,
            headings: heading_stack.clone(),
            text: note.text.clone(),
            standalone: false,
          });
        }
        index = note.end;
        continue;
      }
      let limit = code.first_key_value().map_or(lines.len(), |(&start, _)| start);
      if let Some((table, next)) = table_at(&lines[..limit], index, page.page_number, &heading_stack, &mut definitions)
      {
        flush_pdf_paragraph_block(&mut blocks, &mut paragraph_lines, page.page_number, &heading_stack);
        blocks.extend(table);
        index = next;
        continue;
      }
      let trimmed = lines[index].trim();
      index += 1;
      if trimmed.is_empty() {
        flush_pdf_paragraph_block(&mut blocks, &mut paragraph_lines, page.page_number, &heading_stack);
        continue;
      }
      if is_markdown_rule_line(trimmed) {
        flush_pdf_paragraph_block(&mut blocks, &mut paragraph_lines, page.page_number, &heading_stack);
        continue;
      }
      if let Some((level, text)) = parse_markdown_heading(trimmed) {
        flush_pdf_paragraph_block(&mut blocks, &mut paragraph_lines, page.page_number, &heading_stack);
        // Slides often start at ## or ###. Stack depth alone would make
        // the previous slide's title a parent of the next slide's tables.
        while levels.last().is_some_and(|last| *last >= level) {
          levels.pop();
          heading_stack.pop();
        }
        page_headings.push(text.clone());
        levels.push(level);
        heading_stack.push(text);
        continue;
      }
      if let Some(list_item) = parse_markdown_list_item(trimmed) {
        flush_pdf_paragraph_block(&mut blocks, &mut paragraph_lines, page.page_number, &heading_stack);
        blocks.push(PdfFragmentBlock {
          page_number: page.page_number,
          headings: heading_stack.clone(),
          text: list_item,
          standalone: false,
        });
        continue;
      }

      let sanitized = sanitize_markdown_inline(trimmed);
      if sanitized.is_empty() {
        flush_pdf_paragraph_block(&mut blocks, &mut paragraph_lines, page.page_number, &heading_stack);
        continue;
      }
      paragraph_lines.push(sanitized);
    }
    flush_pdf_paragraph_block(&mut blocks, &mut paragraph_lines, page.page_number, &heading_stack);
    // A title slide can consist entirely of headings.
    if blocks.len() == first_block && !page_headings.is_empty() {
      blocks.push(PdfFragmentBlock {
        page_number: page.page_number,
        headings: vec![],
        text: page_headings.join("\n"),
        standalone: false,
      });
    }
  }

  blocks
}

fn flush_pdf_paragraph_block(
  blocks: &mut Vec<PdfFragmentBlock>,
  paragraph_lines: &mut Vec<String>,
  page_number: usize,
  headings: &[String],
) {
  let text = paragraph_lines.join(" ");
  paragraph_lines.clear();
  let Some(text) = normalized_multiline_text(&text) else {
    return;
  };
  blocks.push(PdfFragmentBlock { page_number, headings: headings.to_vec(), text, standalone: false });
}

fn sanitize_markdown_inline(text: &str) -> String {
  let without_breaks = text.replace("<br>", " ");
  let without_span_tags = strip_span_tags(&without_breaks);
  let without_hyphenation = join_line_break_hyphenated_words(&without_span_tags);
  let with_links = replace_markdown_links(&without_hyphenation);
  let mut out = Vec::new();
  let mut previous_domain = None::<String>;

  for token in with_links.split_whitespace() {
    let normalized = normalize_inline_token(token);
    if normalized.is_empty() {
      continue;
    }

    if is_domain_like(&normalized)
      && previous_domain.as_deref().map(|previous| previous.eq_ignore_ascii_case(&normalized)).unwrap_or(false)
    {
      continue;
    }

    previous_domain = if is_domain_like(&normalized) { Some(normalized.to_lowercase()) } else { None };
    out.push(normalized);
  }

  cleanup_spacing(&out.join(" "))
}

fn join_line_break_hyphenated_words(text: &str) -> String {
  let chars = text.chars().collect::<Vec<_>>();
  let mut out = String::with_capacity(text.len());
  let mut i = 0;

  while i < chars.len() {
    let ch = chars[i];
    if is_line_break_hyphen(ch) {
      let mut j = i + 1;
      if j < chars.len() && chars[j].is_whitespace() {
        j += 1;
      }
      if j >= chars.len() || !chars[j].is_whitespace() {
        if let Some(left_boundary) = line_break_hyphen_left_boundary(&out) {
          if j < chars.len() && chars[j].is_alphabetic() {
            out.truncate(left_boundary);
            i = j;
            continue;
          }
        }
      }
    }

    out.push(ch);
    i += 1;
  }

  out
}

fn line_break_hyphen_left_boundary(text: &str) -> Option<usize> {
  let mut chars = text.char_indices().rev();
  let (last_index, last) = chars.next()?;
  if last.is_alphabetic() {
    return Some(text.len());
  }
  if !last.is_whitespace() {
    return None;
  }

  let (_, previous) = chars.next()?;
  if previous.is_alphabetic() { Some(last_index) } else { None }
}

fn is_line_break_hyphen(ch: char) -> bool {
  ch == '\u{2010}'
}

fn strip_span_tags(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  let mut cursor = 0;

  while let Some(open_offset) = text[cursor..].find('<') {
    let open = cursor + open_offset;
    out.push_str(&text[cursor..open]);

    if let Some(tag_end) = html_tag_end(text, open) {
      if is_span_tag(&text[open + 1..tag_end - 1]) {
        cursor = tag_end;
        continue;
      }
    }

    out.push('<');
    cursor = open + 1;
  }

  out.push_str(&text[cursor..]);
  out
}

fn html_tag_end(text: &str, open: usize) -> Option<usize> {
  let mut quote = None::<char>;
  for (offset, ch) in text[open + 1..].char_indices() {
    if quote.is_some_and(|quoted| quoted == ch) {
      quote = None;
      continue;
    }
    if quote.is_none() && matches!(ch, '"' | '\'') {
      quote = Some(ch);
      continue;
    }
    if quote.is_none() && ch == '>' {
      return Some(open + 1 + offset + ch.len_utf8());
    }
  }
  None
}

fn is_span_tag(tag_inner: &str) -> bool {
  const SPAN_TAG: &str = "span";

  let tag_inner = tag_inner.trim_start();
  let tag_inner = tag_inner.strip_prefix('/').unwrap_or(tag_inner).trim_start();
  let Some(prefix) = tag_inner.get(..SPAN_TAG.len()) else {
    return false;
  };
  if !prefix.eq_ignore_ascii_case(SPAN_TAG) {
    return false;
  }

  tag_inner
    .get(SPAN_TAG.len()..)
    .and_then(|remainder| remainder.chars().next())
    .map(|ch| ch.is_whitespace() || ch == '/')
    .unwrap_or(true)
}

fn replace_markdown_links(text: &str) -> String {
  let mut out = String::new();
  let mut cursor = 0usize;

  while let Some(open_bracket_offset) = text[cursor..].find('[') {
    let open_bracket = cursor + open_bracket_offset;
    out.push_str(&text[cursor..open_bracket]);

    let label_start = open_bracket + 1;
    let Some(label_end_offset) = text[label_start..].find("](") else {
      out.push_str(&text[open_bracket..]);
      return out;
    };
    let label_end = label_start + label_end_offset;
    let url_start = label_end + 2;
    let Some(url_end_offset) = text[url_start..].find(')') else {
      out.push_str(&text[open_bracket..]);
      return out;
    };
    let url_end = url_start + url_end_offset;

    let replacement = markdown_link_replacement(&text[label_start..label_end], &text[url_start..url_end]);
    if !replacement.is_empty() {
      if !out.is_empty() && !out.chars().last().map(|ch| ch.is_whitespace()).unwrap_or(false) {
        out.push(' ');
      }
      out.push_str(&replacement);
      out.push(' ');
    }

    cursor = url_end + 1;
  }

  out.push_str(&text[cursor..]);
  out
}

fn markdown_link_replacement(label: &str, url: &str) -> String {
  let label = strip_inline_markdown(label);
  let label = normalized_text(Some(label.as_str())).filter(|label| !label.starts_with('/'));
  let host = extract_url_host(url);

  match (label, host) {
    (Some(label), Some(host)) if label.eq_ignore_ascii_case(&host) => host,
    (Some(label), Some(host)) if is_domain_like(&label) => host,
    (Some(label), _) => label,
    (None, Some(host)) => host,
    (None, None) => String::new(),
  }
}

fn normalize_inline_token(token: &str) -> String {
  let trailing = token
    .chars()
    .rev()
    .take_while(|ch| matches!(ch, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']'))
    .collect::<String>()
    .chars()
    .rev()
    .collect::<String>();
  let core = token
    .trim_matches(|ch: char| matches!(ch, '(' | '[' | '{' | '"' | '\''))
    .trim_matches(|ch: char| matches!(ch, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '"' | '\''));
  if core.is_empty() {
    return String::new();
  }

  if core.starts_with('/') {
    return trailing;
  }

  let normalized_core = extract_url_host(core).unwrap_or_else(|| strip_inline_markdown(core));
  if normalized_core.is_empty() {
    return trailing;
  }

  format!("{}{}", normalized_core, trailing)
}

fn strip_inline_markdown(text: &str) -> String {
  text.chars().filter(|ch| !matches!(ch, '*' | '_' | '`' | '~')).collect::<String>()
}

fn cleanup_spacing(text: &str) -> String {
  text
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ")
    .replace(" .", ".")
    .replace(" ,", ",")
    .replace(" ;", ";")
    .replace(" :", ":")
    .replace(" !", "!")
    .replace(" ?", "?")
}

fn extract_url_host(value: &str) -> Option<String> {
  if !(value.starts_with("http://") || value.starts_with("https://")) {
    return None;
  }
  Url::parse(value).ok()?.host_str().map(|host| host.to_owned())
}

fn is_domain_like(value: &str) -> bool {
  let trimmed = value.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.' && ch != '-');
  trimmed.contains('.') && trimmed.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-'))
}

fn parse_markdown_heading(line: &str) -> Option<(usize, String)> {
  let hashes = line.chars().take_while(|ch| *ch == '#').count();
  if hashes == 0 || hashes > 6 {
    return None;
  }
  let remainder = line[hashes..].trim_start();
  if remainder.is_empty() {
    return None;
  }
  let text = sanitize_markdown_inline(remainder);
  if text.is_empty() { None } else { Some((hashes, text)) }
}

fn parse_markdown_list_item(line: &str) -> Option<String> {
  let content = if let Some(stripped) = line.strip_prefix("- ") {
    stripped
  } else if let Some(stripped) = line.strip_prefix("* ") {
    stripped
  } else if let Some(stripped) = line.strip_prefix("+ ") {
    stripped
  } else {
    let digits = line.chars().take_while(|ch| ch.is_ascii_digit()).count();
    if digits == 0 || !line[digits..].starts_with(". ") {
      return None;
    }
    &line[(digits + 2)..]
  };

  let text = sanitize_markdown_inline(content);
  if text.is_empty() { None } else { Some(format!("- {}", text)) }
}

fn is_markdown_rule_line(line: &str) -> bool {
  line.len() >= 3 && line.chars().all(|ch| matches!(ch, '-' | '*' | '_' | '='))
}

fn normalized_multiline_text(text: &str) -> Option<String> {
  let normalized = text.replace("\r\n", "\n").replace('\r', "\n").split_whitespace().collect::<Vec<_>>().join(" ");
  let normalized = join_line_break_hyphenated_words(&normalized);
  if normalized.is_empty() { None } else { Some(normalized) }
}

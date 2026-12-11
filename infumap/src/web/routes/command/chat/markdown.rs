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

use infusdk::item::{Item, NoteFlags, NoteUrl, RelationshipToParent, TableColumnAlign};
use infusdk::util::geometry::GRID_SIZE;
use infusdk::util::geometry::Vector;
use infusdk::util::time::unix_now_secs_u64;
use infusdk::util::uid::EMPTY_UID;
use infusdk::util::uid::{Uid, new_uid};
use serde_json::Value;

use super::container_fragments::note_markdown_with_marks;
use crate::util::ordering::new_ordering_at_end;

const CHAT_RESPONSE_ITEM_WIDTH_GR: i64 = 30 * GRID_SIZE;
const CHAT_RESPONSE_TABLE_MAX_HEIGHT_BL: i64 = 12;
const CHAT_RESPONSE_TABLE_MIN_COLUMN_WIDTH_GR: i64 = 3 * GRID_SIZE;
const CHAT_RESPONSE_TABLE_TEXT_SCORE_CAP: usize = 120;
const CHAT_RESPONSE_TABLE_LONG_WORD_SCORE_CAP: usize = 40;
const NOTE_FLAG_HEADING3: i64 = 0x001;
const NOTE_FLAG_HEADING1: i64 = 0x004;
const NOTE_FLAG_HEADING2: i64 = 0x008;
const NOTE_FLAG_BULLET1: i64 = 0x010;
const NOTE_FLAG_CODE: i64 = 0x200;
const NOTE_FLAG_HEADING4: i64 = 0x1000;
const NOTE_FLAG_NUMBERED: i64 = 0x8000;
const NOTE_INDENT_LEVEL_SHIFT: u32 = 13;
const NOTE_INDENT_MAX_LEVEL: usize = 3;
// How far past a list item's marker a line must start to be inside the item. CommonMark asks for the item's body column,
// so `1. a` followed by `  - b` are two lists. That is rarely what was meant, and LLMs write it often, as they do `10. a`
// followed by `   - b`. It is costly here: numbers are computed, so the list after `b` would restart at 1 where a
// CommonMark renderer keeps the number in the source. One space isn't enough: that is more likely sloppy alignment.
// The same rules are in the client's markdown-blocks.ts, for markdown documents and paste.
const MARKDOWN_LIST_CHILD_MIN_INDENT: usize = 2;
const NOTE_INLINE_MARK_BOLD: i64 = 0x001;
const NOTE_INLINE_MARK_ITALIC: i64 = 0x002;
const TABLE_FLAG_SHOW_COL_HEADER: i64 = 0x001;
const TABLE_FLAG_HIDE_TITLE: i64 = 0x002;
const TABLE_FLAG_WRAP_ROWS: i64 = 0x004;

struct ChatMarkdownNote {
  title: String,
  flags: i64,
  inline_marks: Vec<i64>,
  urls: Vec<ChatMarkdownUrl>,
}

#[derive(Clone)]
struct ChatMarkdownInlineText {
  title: String,
  inline_marks: Vec<i64>,
  urls: Vec<ChatMarkdownUrl>,
}

#[derive(Clone)]
struct ChatMarkdownUrl {
  start: i64,
  end: i64,
  url: String,
}

struct ChatMarkdownTableRow {
  cells: Vec<ChatMarkdownInlineText>,
}

enum ChatMarkdownTableAlignment {
  Unspecified,
  Left,
  Center,
  Right,
}

struct ChatMarkdownTable {
  columns: Vec<String>,
  alignments: Vec<ChatMarkdownTableAlignment>,
  rows: Vec<ChatMarkdownTableRow>,
}

struct ChatMarkdownListContainer {
  marker_column: usize,
  body_column: usize,
}

struct ChatMarkdownListItem<'a> {
  flags: i64,
  title: &'a str,
  marker_column: usize,
  body_column: usize,
}

enum ChatMarkdownItem {
  Note(ChatMarkdownNote),
  Divider,
  Table(ChatMarkdownTable),
}

pub(super) fn chat_response_items_json(owner_id: &Uid, assistant_text: &str) -> Value {
  let now = unix_now_secs_u64().unwrap();
  let composite_id = new_uid();
  let display_text = assistant_text.trim();
  let mut parsed_items = chat_markdown_items_from_text(display_text);

  if parsed_items.is_empty() {
    push_chat_markdown_note(&mut parsed_items, display_text, 0);
  }

  let mut items = Vec::with_capacity(parsed_items.len() + 1);
  items.push(serde_json::json!({
    "itemType": "composite",
    "ownerId": owner_id,
    "id": composite_id.clone(),
    "parentId": null,
    "relationshipToParent": "child",
    "groupId": null,
    "creationDate": now,
    "lastModifiedDate": now,
    "dateTime": now,
    "ordering": [],
    "spatialPositionGr": { "x": 0, "y": 0 },
    "spatialWidthGr": CHAT_RESPONSE_ITEM_WIDTH_GR,
    "title": "Assistant",
    "flags": 0x002,
    "orderChildrenBy": "",
  }));

  let mut child_orderings: Vec<Vec<u8>> = Vec::new();
  for parsed_item in parsed_items {
    let ordering = new_ordering_at_end(child_orderings.clone());
    child_orderings.push(ordering.clone());
    match parsed_item {
      ChatMarkdownItem::Note(note) => {
        items.push(chat_response_note_json(owner_id, &composite_id, "child", now, ordering, new_uid(), note))
      }
      ChatMarkdownItem::Divider => items.push(chat_response_divider_json(owner_id, &composite_id, now, ordering)),
      ChatMarkdownItem::Table(table) => {
        items.extend(chat_response_table_json(owner_id, &composite_id, now, ordering, table))
      }
    }
  }

  serde_json::json!({ "items": items })
}

/// Markdown as the `notes` of a composite answer, read as a chat reply is read: each block a note with its style and
/// indent, its inline formatting written back as Markdown. For a work item whose model answered in prose rather than
/// through its answer tool. Dividers are left out; None if there is a table, which notes can't hold.
pub(in crate::web::routes::command) fn markdown_answer_notes(markdown: &str) -> Option<Vec<Value>> {
  let mut notes = Vec::new();
  for item in chat_markdown_items_from_text(markdown.trim()) {
    let note = match item {
      ChatMarkdownItem::Note(note) => note,
      ChatMarkdownItem::Divider => continue,
      ChatMarkdownItem::Table(_) => return None,
    };
    let is_code = note.flags & NOTE_FLAG_CODE != 0;
    let style = [
      (NOTE_FLAG_CODE, "code"),
      (NOTE_FLAG_HEADING1, "heading1"),
      (NOTE_FLAG_HEADING2, "heading2"),
      (NOTE_FLAG_HEADING3, "heading3"),
      (NOTE_FLAG_HEADING4, "heading4"),
      (NOTE_FLAG_BULLET1, "bullet"),
      (NOTE_FLAG_NUMBERED, "numbered"),
    ]
    .iter()
    .find(|(flag, _)| note.flags & flag != 0)
    .map_or("paragraph", |(_, style)| style);
    let mut item = Item::new_note(
      &EMPTY_UID.to_owned(),
      Vec::new(),
      Vector { x: 0, y: 0 },
      0,
      RelationshipToParent::Child,
      &note.title,
      NoteFlags::empty(),
      None,
    );
    item.inline_marks = (!note.inline_marks.is_empty()).then_some(note.inline_marks);
    item.urls = (!note.urls.is_empty())
      .then(|| note.urls.into_iter().map(|url| NoteUrl { start: url.start, end: url.end, url: url.url }).collect());
    let mut text = note_markdown_with_marks(&item);
    // A paragraph's lines are one line in a note; only code keeps its line breaks.
    if !is_code {
      text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    notes.push(serde_json::json!({
      "text": text,
      "style": style,
      "indent": note_indent_level_from_flags(note.flags),
    }));
  }
  Some(notes)
}

fn chat_response_note_json(
  owner_id: &Uid,
  parent_id: &Uid,
  relationship_to_parent: &str,
  now: u64,
  ordering: Vec<u8>,
  item_id: Uid,
  note: ChatMarkdownNote,
) -> Value {
  serde_json::json!({
      "itemType": "note",
      "ownerId": owner_id,
      "id": item_id,
      "parentId": parent_id,
      "relationshipToParent": relationship_to_parent,
      "groupId": null,
      "creationDate": now,
      "lastModifiedDate": now,
      "dateTime": now,
      "ordering": ordering,
      "title": note.title,
      "spatialPositionGr": { "x": 0, "y": 0 },
      "spatialWidthGr": CHAT_RESPONSE_ITEM_WIDTH_GR,
      "spatialHeightGr": 0,
      "flags": note.flags,
      "urls": note.urls.iter().map(|url| {
        serde_json::json!({
          "start": url.start,
          "end": url.end,
          "url": url.url,
        })
      }).collect::<Vec<Value>>(),
      "emoji": null,
      "iconMode": "auto",
      "inlineMarks": note.inline_marks,
  })
}

fn chat_response_divider_json(owner_id: &Uid, parent_id: &Uid, now: u64, ordering: Vec<u8>) -> Value {
  serde_json::json!({
      "itemType": "divider",
      "ownerId": owner_id,
      "id": new_uid(),
      "parentId": parent_id,
      "relationshipToParent": "child",
      "groupId": null,
      "creationDate": now,
      "lastModifiedDate": now,
      "dateTime": now,
      "ordering": ordering,
      "spatialPositionGr": { "x": 0, "y": 0 },
      "spatialWidthGr": CHAT_RESPONSE_ITEM_WIDTH_GR,
      "spatialHeightGr": GRID_SIZE,
      "dividerDirection": "horizontal",
  })
}

fn chat_response_table_json(
  owner_id: &Uid,
  parent_id: &Uid,
  now: u64,
  ordering: Vec<u8>,
  table: ChatMarkdownTable,
) -> Vec<Value> {
  let table_id = new_uid();
  let column_widths_gr = chat_response_table_column_widths_gr(CHAT_RESPONSE_ITEM_WIDTH_GR, &table);
  let row_count = table.rows.len() as i64;
  let mut items = vec![serde_json::json!({
      "itemType": "table",
      "ownerId": owner_id,
      "id": table_id.clone(),
      "parentId": parent_id,
      "relationshipToParent": "child",
      "groupId": null,
      "creationDate": now,
      "lastModifiedDate": now,
      "dateTime": now,
      "ordering": ordering,
      "title": "",
      "spatialPositionGr": { "x": 0, "y": 0 },
      "spatialWidthGr": CHAT_RESPONSE_ITEM_WIDTH_GR,
      // Provisional: the client sizes the table to its wrapped rows, since it can measure text.
      "spatialHeightGr": row_count.saturating_add(1).clamp(3, CHAT_RESPONSE_TABLE_MAX_HEIGHT_BL) * GRID_SIZE,
      "flags": TABLE_FLAG_SHOW_COL_HEADER | TABLE_FLAG_HIDE_TITLE | TABLE_FLAG_WRAP_ROWS,
      "tableColumns": table.columns.iter().enumerate().map(|(index, column)| {
        let mut column_json = serde_json::json!({
          "name": column,
          "widthGr": column_widths_gr.get(index).copied().unwrap_or(GRID_SIZE),
        });
        if let Some(align) = chat_table_column_align(&table.alignments, index) {
          column_json["align"] = Value::from(align.as_str());
        }
        column_json
      }).collect::<Vec<Value>>(),
      "numberOfVisibleColumns": table.columns.len() as i64,
      "orderChildrenBy": "",
  })];

  let mut row_orderings: Vec<Vec<u8>> = Vec::new();
  for row in table.rows {
    let row_ordering = new_ordering_at_end(row_orderings.clone());
    row_orderings.push(row_ordering.clone());

    let row_id = new_uid();
    let first_cell = row.cells.first().cloned().unwrap_or_else(empty_chat_markdown_inline_text);
    items.push(chat_response_note_json(
      owner_id,
      &table_id,
      "child",
      now,
      row_ordering,
      row_id.clone(),
      ChatMarkdownNote {
        title: first_cell.title,
        flags: 0,
        inline_marks: first_cell.inline_marks,
        urls: first_cell.urls,
      },
    ));

    let mut attachment_orderings: Vec<Vec<u8>> = Vec::new();
    let last_cell_index = last_non_empty_chat_table_attachment_cell_index(&row);
    for cell_index in 1..=last_cell_index {
      let attachment_ordering = new_ordering_at_end(attachment_orderings.clone());
      attachment_orderings.push(attachment_ordering.clone());
      let cell = row.cells.get(cell_index).cloned().unwrap_or_else(empty_chat_markdown_inline_text);
      if cell.title.trim().is_empty() {
        items.push(chat_response_placeholder_json(owner_id, &row_id, now, attachment_ordering));
      } else {
        items.push(chat_response_note_json(
          owner_id,
          &row_id,
          "attachment",
          now,
          attachment_ordering,
          new_uid(),
          ChatMarkdownNote { title: cell.title, flags: 0, inline_marks: cell.inline_marks, urls: cell.urls },
        ));
      }
    }
  }

  items
}

fn chat_table_column_align(alignments: &[ChatMarkdownTableAlignment], column_index: usize) -> Option<TableColumnAlign> {
  match alignments.get(column_index) {
    Some(ChatMarkdownTableAlignment::Center) => Some(TableColumnAlign::Center),
    Some(ChatMarkdownTableAlignment::Right) => Some(TableColumnAlign::Right),
    Some(ChatMarkdownTableAlignment::Left) | Some(ChatMarkdownTableAlignment::Unspecified) | None => None,
  }
}

fn chat_response_placeholder_json(owner_id: &Uid, parent_id: &Uid, now: u64, ordering: Vec<u8>) -> Value {
  serde_json::json!({
      "itemType": "placeholder",
      "ownerId": owner_id,
      "id": new_uid(),
      "parentId": parent_id,
      "relationshipToParent": "attachment",
      "groupId": null,
      "creationDate": now,
      "lastModifiedDate": now,
      "dateTime": now,
      "ordering": ordering,
  })
}

fn empty_chat_markdown_inline_text() -> ChatMarkdownInlineText {
  ChatMarkdownInlineText { title: "".to_owned(), inline_marks: Vec::new(), urls: Vec::new() }
}

fn last_non_empty_chat_table_attachment_cell_index(row: &ChatMarkdownTableRow) -> usize {
  for index in (1..row.cells.len()).rev() {
    if !row.cells[index].title.trim().is_empty() {
      return index;
    }
  }
  0
}

fn integer_column_widths_gr(total_width_gr: i64, column_count: usize) -> Vec<i64> {
  let safe_column_count = column_count.max(1);
  let integer_total_width_gr = total_width_gr.max(1);
  let base_width_gr = integer_total_width_gr / safe_column_count as i64;
  let remainder_gr = integer_total_width_gr - base_width_gr * safe_column_count as i64;
  (0..safe_column_count).map(|index| base_width_gr + if index < remainder_gr as usize { 1 } else { 0 }).collect()
}

fn weighted_integer_column_widths_gr(total_width_gr: i64, weights: &[f64], min_width_gr: i64) -> Vec<i64> {
  if weights.is_empty() {
    return Vec::new();
  }

  let integer_total_width_gr = total_width_gr.max(1);
  let safe_weights: Vec<f64> = weights.iter().map(|w| if w.is_finite() && *w > 0.0 { *w } else { 1.0 }).collect();
  let total_weight: f64 = safe_weights.iter().sum();
  if total_weight <= 0.0 {
    return integer_column_widths_gr(integer_total_width_gr, weights.len());
  }

  let integer_min_width_gr = min_width_gr.max(0);
  let effective_min_width_gr = integer_min_width_gr.min(integer_total_width_gr / weights.len() as i64);
  let remaining_width_gr = integer_total_width_gr - effective_min_width_gr * weights.len() as i64;
  let exact_widths_gr: Vec<f64> = safe_weights
    .iter()
    .map(|w| effective_min_width_gr as f64 + remaining_width_gr as f64 * *w / total_weight)
    .collect();
  let mut integer_widths_gr: Vec<i64> = exact_widths_gr.iter().map(|w| w.floor() as i64).collect();
  let remainder_gr = integer_total_width_gr - integer_widths_gr.iter().sum::<i64>();
  let mut fractional_order: Vec<(usize, f64)> =
    exact_widths_gr.iter().enumerate().map(|(index, width)| (index, width - width.floor())).collect();
  fractional_order.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));

  for index in 0..remainder_gr as usize {
    integer_widths_gr[fractional_order[index % fractional_order.len()].0] += 1;
  }

  integer_widths_gr
}

fn chat_table_cell_text_width_score(text: &str) -> f64 {
  let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
  if normalized.is_empty() {
    return 0.0;
  }

  let longest_word_length = normalized.split_whitespace().map(|word| word.encode_utf16().count()).max().unwrap_or(0);
  let capped_text_length = normalized.encode_utf16().count().min(CHAT_RESPONSE_TABLE_TEXT_SCORE_CAP);
  let capped_longest_word_length = longest_word_length.min(CHAT_RESPONSE_TABLE_LONG_WORD_SCORE_CAP);
  capped_text_length as f64 * 0.7 + capped_longest_word_length as f64 * 1.3
}

fn chat_table_column_text_weight(table: &ChatMarkdownTable, column_index: usize) -> f64 {
  let mut scores =
    vec![chat_table_cell_text_width_score(table.columns.get(column_index).map(String::as_str).unwrap_or(""))];
  for row in &table.rows {
    scores.push(chat_table_cell_text_width_score(
      row.cells.get(column_index).map(|cell| cell.title.as_str()).unwrap_or(""),
    ));
  }

  let non_empty_scores: Vec<f64> = scores.into_iter().filter(|score| *score > 0.0).collect();
  if non_empty_scores.is_empty() {
    return 1.0;
  }

  let max_score = non_empty_scores.iter().copied().fold(0.0, f64::max);
  let average_score = non_empty_scores.iter().sum::<f64>() / non_empty_scores.len() as f64;
  (max_score * 0.75 + average_score * 0.25).powf(0.8)
}

fn chat_response_table_column_widths_gr(total_width_gr: i64, table: &ChatMarkdownTable) -> Vec<i64> {
  let weights: Vec<f64> =
    table.columns.iter().enumerate().map(|(index, _)| chat_table_column_text_weight(table, index)).collect();
  weighted_integer_column_widths_gr(total_width_gr, &weights, CHAT_RESPONSE_TABLE_MIN_COLUMN_WIDTH_GR)
}

fn chat_markdown_items_from_text(markdown: &str) -> Vec<ChatMarkdownItem> {
  let mut items = Vec::new();
  let mut paragraph_lines: Vec<String> = Vec::new();
  let lines: Vec<&str> = markdown.lines().collect();
  let mut list_stack: Vec<ChatMarkdownListContainer> = Vec::new();
  let mut line_index = 0;

  while line_index < lines.len() {
    let line = lines[line_index];

    if line.trim().is_empty() {
      flush_chat_markdown_paragraph(&mut items, &mut paragraph_lines);
      line_index += 1;
      continue;
    }

    if let Some(fence_marker) = markdown_code_fence_marker(line) {
      flush_chat_markdown_paragraph(&mut items, &mut paragraph_lines);
      let fence_column = markdown_leading_whitespace(line).1;
      let list_level = markdown_list_level_containing(fence_column, &list_stack);
      line_index += 1;
      let mut code_lines = Vec::new();
      while line_index < lines.len() {
        let code_line = lines[line_index];
        if code_line.trim_start().starts_with(fence_marker) {
          break;
        }
        code_lines.push(markdown_code_line(code_line, fence_column).to_owned());
        line_index += 1;
      }
      if line_index < lines.len() {
        line_index += 1;
      }
      list_stack.truncate(list_level.map_or(0, |level| level + 1));
      let flags = note_flags_with_indent_level(NOTE_FLAG_CODE, list_level.map_or(0, |level| level + 1));
      push_chat_markdown_note(&mut items, &code_lines.join("\n"), flags);
      continue;
    }

    if let Some((table, next_line_index)) = markdown_table_at(&lines, line_index) {
      flush_chat_markdown_paragraph(&mut items, &mut paragraph_lines);
      list_stack.clear();
      items.push(ChatMarkdownItem::Table(table));
      line_index = next_line_index;
      continue;
    }

    if markdown_divider_line(line) {
      flush_chat_markdown_paragraph(&mut items, &mut paragraph_lines);
      list_stack.clear();
      items.push(ChatMarkdownItem::Divider);
      line_index += 1;
      continue;
    }

    if let Some((flags, title)) = markdown_heading(line) {
      flush_chat_markdown_paragraph(&mut items, &mut paragraph_lines);
      list_stack.clear();
      push_chat_markdown_note(&mut items, title, flags);
      line_index += 1;
      continue;
    }

    if let Some(list_item) = markdown_list_item(line) {
      flush_chat_markdown_paragraph(&mut items, &mut paragraph_lines);
      let level = markdown_list_indent_level(list_item.marker_column, &list_stack);
      push_chat_markdown_note(&mut items, list_item.title, note_flags_with_indent_level(list_item.flags, level));
      list_stack.truncate(level);
      list_stack
        .push(ChatMarkdownListContainer { marker_column: list_item.marker_column, body_column: list_item.body_column });
      line_index += 1;
      continue;
    }

    if let Some(level) = markdown_list_continuation_level(line, &list_stack) {
      let after_blank_line = lines[line_index - 1].trim().is_empty();
      let note_to_join = match items.last_mut() {
        Some(ChatMarkdownItem::Note(note)) if chat_markdown_note_takes_list_text(note, level, after_blank_line) => {
          Some(note)
        }
        _ => None,
      };
      match note_to_join {
        Some(note) => append_chat_markdown_note_text(note, line.trim()),
        // Text after a code block or a child list. Its level keeps the list going: the client numbers list items, and
        // only a note at level 0 ends a list.
        None => push_chat_markdown_note(&mut items, line, note_flags_with_indent_level(0, level + 1)),
      }
      list_stack.truncate(level + 1);
      line_index += 1;
      continue;
    }

    list_stack.clear();

    if markdown_standalone_inline_heading(line) {
      flush_chat_markdown_paragraph(&mut items, &mut paragraph_lines);
      push_chat_markdown_note(&mut items, line, 0);
      line_index += 1;
      continue;
    }

    paragraph_lines.push(line.to_owned());
    line_index += 1;
  }

  flush_chat_markdown_paragraph(&mut items, &mut paragraph_lines);
  items
}

fn flush_chat_markdown_paragraph(items: &mut Vec<ChatMarkdownItem>, paragraph_lines: &mut Vec<String>) {
  if paragraph_lines.is_empty() {
    return;
  }
  let paragraph = paragraph_lines.join("\n");
  paragraph_lines.clear();
  push_chat_markdown_note(items, &paragraph, 0);
}

fn push_chat_markdown_note(items: &mut Vec<ChatMarkdownItem>, raw_title: &str, flags: i64) {
  let title =
    if flags & NOTE_FLAG_CODE != 0 { raw_title.trim_matches('\n').to_owned() } else { raw_title.trim().to_owned() };
  if title.is_empty() {
    return;
  }

  let inline_text = if flags & NOTE_FLAG_CODE != 0 {
    ChatMarkdownInlineText { title, inline_marks: Vec::new(), urls: Vec::new() }
  } else {
    parse_markdown_inline(&title)
  };
  if inline_text.title.trim().is_empty() {
    return;
  }

  items.push(ChatMarkdownItem::Note(ChatMarkdownNote {
    title: inline_text.title,
    flags,
    inline_marks: inline_text.inline_marks,
    urls: inline_text.urls,
  }));
}

fn note_flags_with_indent_level(flags: i64, level: usize) -> i64 {
  flags | ((level.min(NOTE_INDENT_MAX_LEVEL) as i64) << NOTE_INDENT_LEVEL_SHIFT)
}

fn note_indent_level_from_flags(flags: i64) -> usize {
  ((flags >> NOTE_INDENT_LEVEL_SHIFT) & NOTE_INDENT_MAX_LEVEL as i64) as usize
}

fn markdown_column_after_text(text: &str, column: usize) -> usize {
  text.chars().fold(column, |column, c| if c == '\t' { column + 4 - column % 4 } else { column + 1 })
}

/// The length in bytes of the whitespace a line starts with, and the column after it.
fn markdown_leading_whitespace(line: &str) -> (usize, usize) {
  let leading = &line[..line.len() - line.trim_start().len()];
  (leading.len(), markdown_column_after_text(leading, 0))
}

fn markdown_list_level_containing(column: usize, list_stack: &[ChatMarkdownListContainer]) -> Option<usize> {
  list_stack.iter().rposition(|container| column >= container.marker_column + MARKDOWN_LIST_CHILD_MIN_INDENT)
}

fn markdown_list_indent_level(marker_column: usize, list_stack: &[ChatMarkdownListContainer]) -> usize {
  for (level, container) in list_stack.iter().enumerate().rev() {
    if marker_column >= container.marker_column + MARKDOWN_LIST_CHILD_MIN_INDENT {
      return (level + 1).min(NOTE_INDENT_MAX_LEVEL);
    }
    if marker_column >= container.marker_column {
      return level;
    }
  }
  0
}

fn markdown_list_continuation_level(line: &str, list_stack: &[ChatMarkdownListContainer]) -> Option<usize> {
  let column = markdown_leading_whitespace(line).1;
  list_stack.iter().rposition(|container| column >= container.body_column)
}

/// Whether a line of text inside the list item at list_level joins this note, rather than being a note of its own.
fn chat_markdown_note_takes_list_text(note: &ChatMarkdownNote, list_level: usize, after_blank_line: bool) -> bool {
  if note.flags & (NOTE_FLAG_BULLET1 | NOTE_FLAG_NUMBERED) != 0 {
    return note_indent_level_from_flags(note.flags) == list_level;
  }
  !after_blank_line && note.flags == note_flags_with_indent_level(0, list_level + 1)
}

fn append_chat_markdown_note_text(note: &mut ChatMarkdownNote, raw_text: &str) {
  let inline_text = parse_markdown_inline(raw_text);
  note.title.push(' ');
  let offset = note.title.encode_utf16().count() as i64;
  note.title.push_str(&inline_text.title);
  append_shifted_chat_inline_marks(&mut note.inline_marks, &inline_text.inline_marks, offset);
  for url in inline_text.urls {
    push_chat_url(&mut note.urls, url.start + offset, url.end + offset, url.url);
  }
}

/// A line of a code block without the indent of its fence, or as much of that as it has.
fn markdown_code_line(line: &str, fence_column: usize) -> &str {
  let mut column = 0;
  for (index, c) in line.char_indices() {
    if column >= fence_column || (c != ' ' && c != '\t') {
      return &line[index..];
    }
    column = markdown_column_after_text(&line[index..index + c.len_utf8()], column);
  }
  ""
}

fn markdown_code_fence_marker(line: &str) -> Option<&'static str> {
  let trimmed = line.trim_start();
  if trimmed.starts_with("```") {
    Some("```")
  } else if trimmed.starts_with("~~~") {
    Some("~~~")
  } else {
    None
  }
}

fn markdown_table_at(lines: &[&str], index: usize) -> Option<(ChatMarkdownTable, usize)> {
  if index + 1 >= lines.len() {
    return None;
  }

  let header_cells = split_markdown_table_row(lines[index])?;
  let separator_cells = split_markdown_table_row(lines[index + 1])?;
  if separator_cells.len() < header_cells.len() {
    return None;
  }
  let mut alignments = markdown_table_separator_alignments(&separator_cells)?;

  let column_count = header_cells.len();
  alignments.truncate(column_count);
  let mut rows = Vec::new();
  let mut row_index = index + 2;
  while row_index < lines.len() {
    let Some(row_cells) = split_markdown_table_row(lines[row_index]) else {
      break;
    };
    if markdown_table_separator_row(&row_cells) {
      break;
    }
    rows.push(ChatMarkdownTableRow { cells: normalize_markdown_table_inline_cells(&row_cells, column_count) });
    row_index += 1;
  }

  Some((
    ChatMarkdownTable {
      columns: normalize_markdown_table_cells(&header_cells, column_count)
        .iter()
        .map(|cell| parse_markdown_inline(cell).title)
        .collect(),
      alignments,
      rows,
    },
    row_index,
  ))
}

fn split_markdown_table_row(line: &str) -> Option<Vec<String>> {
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

fn markdown_table_separator_cell_alignment(cell: &str) -> Option<ChatMarkdownTableAlignment> {
  let trimmed = cell.trim();
  let leading = trimmed.starts_with(':');
  let body = trimmed.strip_prefix(':').unwrap_or(trimmed);
  let trailing = body.ends_with(':');
  let body = body.strip_suffix(':').unwrap_or(body);
  if body.is_empty() || !body.chars().all(|ch| ch == '-') {
    return None;
  }
  Some(match (leading, trailing) {
    (true, true) => ChatMarkdownTableAlignment::Center,
    (true, false) => ChatMarkdownTableAlignment::Left,
    (false, true) => ChatMarkdownTableAlignment::Right,
    (false, false) => ChatMarkdownTableAlignment::Unspecified,
  })
}

fn markdown_table_separator_alignments(cells: &[String]) -> Option<Vec<ChatMarkdownTableAlignment>> {
  if cells.len() < 2 {
    return None;
  }
  cells.iter().map(|cell| markdown_table_separator_cell_alignment(cell)).collect()
}

fn markdown_table_separator_row(cells: &[String]) -> bool {
  markdown_table_separator_alignments(cells).is_some()
}

fn normalize_markdown_table_cells(cells: &[String], column_count: usize) -> Vec<String> {
  let mut result = cells.iter().take(column_count).cloned().collect::<Vec<_>>();
  while result.len() < column_count {
    result.push("".to_owned());
  }
  result
}

fn normalize_markdown_table_inline_cells(cells: &[String], column_count: usize) -> Vec<ChatMarkdownInlineText> {
  normalize_markdown_table_cells(cells, column_count).iter().map(|cell| parse_markdown_inline(cell)).collect()
}

fn markdown_divider_line(line: &str) -> bool {
  let chars: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
  if chars.len() < 3 {
    return false;
  }
  let divider_char = chars[0];
  matches!(divider_char, '-' | '_' | '*') && chars.iter().all(|c| *c == divider_char)
}

fn markdown_heading(line: &str) -> Option<(i64, &str)> {
  let trimmed = line.trim_start();
  let heading_level = trimmed.chars().take_while(|c| *c == '#').count();
  if heading_level == 0 || heading_level > 6 {
    return None;
  }
  let title = &trimmed[heading_level..];
  if !title.chars().next().map(|c| c.is_whitespace()).unwrap_or(false) {
    return None;
  }
  let title = title.trim();
  if title.is_empty() {
    return None;
  }
  Some((
    match heading_level {
      1 => NOTE_FLAG_HEADING1,
      2 => NOTE_FLAG_HEADING2,
      3 => NOTE_FLAG_HEADING3,
      _ => NOTE_FLAG_HEADING4,
    },
    title,
  ))
}

fn markdown_list_item(line: &str) -> Option<ChatMarkdownListItem<'_>> {
  let (leading_len, marker_column) = markdown_leading_whitespace(line);
  let trimmed = &line[leading_len..];

  let (flags, marker_len) = if trimmed.starts_with(['-', '*', '+']) {
    (NOTE_FLAG_BULLET1, 1)
  } else {
    let digit_end = trimmed.find(|c: char| !c.is_ascii_digit()).unwrap_or(trimmed.len());
    if digit_end == 0 || !trimmed[digit_end..].starts_with(['.', ')']) {
      return None;
    }
    (NOTE_FLAG_NUMBERED, digit_end + 1)
  };

  let after_marker = &trimmed[marker_len..];
  if !after_marker.chars().next().map(|c| c.is_whitespace()).unwrap_or(false) {
    return None;
  }
  let title = after_marker.trim_start();
  let padding = &after_marker[..after_marker.len() - title.len()];
  let body_column = markdown_column_after_text(padding, marker_column + marker_len);
  Some(ChatMarkdownListItem { flags, title, marker_column, body_column })
}

fn markdown_standalone_inline_heading(line: &str) -> bool {
  let trimmed = line.trim();
  for marker in ["***", "___", "**", "__"] {
    if trimmed.len() > marker.len() * 2 && trimmed.starts_with(marker) && trimmed.ends_with(marker) {
      return true;
    }
  }
  false
}

/// One block of text with inline Markdown, as a note keeps it: the text without the marks, its bold and italic spans
/// as inline marks (start, end, flags, in UTF-16 units), and its links as URL spans.
pub(super) fn note_inline_text(input: &str) -> (String, Vec<i64>, Vec<NoteUrl>) {
  let text = parse_markdown_inline(input);
  let urls = text.urls.into_iter().map(|url| NoteUrl { start: url.start, end: url.end, url: url.url }).collect();
  (text.title, text.inline_marks, urls)
}

fn parse_markdown_inline(input: &str) -> ChatMarkdownInlineText {
  let mut output = String::new();
  let mut inline_marks = Vec::new();
  let mut urls = Vec::new();
  let mut index = 0;

  while index < input.len() {
    if let Some((escaped, len)) = markdown_escaped_ascii_punctuation(&input[index..]) {
      output.push(escaped);
      index += len;
      continue;
    }

    if input[index..].starts_with("`") {
      let content_start = index + 1;
      if let Some(content_end) = input[content_start..].find('`').map(|offset| content_start + offset) {
        output.push_str(&input[content_start..content_end]);
        index = content_end + 1;
        continue;
      }
    }

    if let Some((label, url, len)) = markdown_link_at(&input[index..]) {
      append_chat_linked_inline_text(&mut output, &mut inline_marks, &mut urls, label, url);
      index += len;
      continue;
    }

    let ch = input[index..].chars().next().unwrap();
    let (literal_end, emphasis) = match ch {
      '_' => {
        let content_start = index + markdown_underscore_run_len(&input[index..]);
        let emphasis =
          markdown_underscore_emphasis_end(input, index, content_start).map(|content_end| (content_start, content_end));
        (content_start, emphasis)
      }
      '*' => {
        let marker_len = input[index..].bytes().take(3).take_while(|&byte| byte == b'*').count();
        let content_start = index + marker_len;
        let emphasis = input[content_start..]
          .find(&input[index..content_start])
          .filter(|&offset| offset > 0)
          .map(|offset| (content_start, content_start + offset));
        (index + 1, emphasis)
      }
      _ => (index + ch.len_utf8(), None),
    };
    if let Some((content_start, content_end)) = emphasis {
      let marker_len = content_start - index;
      let flags = match marker_len {
        1 => NOTE_INLINE_MARK_ITALIC,
        2 => NOTE_INLINE_MARK_BOLD,
        _ => NOTE_INLINE_MARK_BOLD | NOTE_INLINE_MARK_ITALIC,
      };
      append_chat_marked_inline_text(&mut output, &mut inline_marks, &input[content_start..content_end], flags);
      index = content_end + marker_len;
      continue;
    }

    output.push_str(&input[index..literal_end]);
    index = literal_end;
  }

  ChatMarkdownInlineText { title: output, inline_marks, urls }
}

fn markdown_link_at(slice: &str) -> Option<(&str, String, usize)> {
  if !slice.starts_with('[') {
    return None;
  }

  let label_end = slice[1..].find("](").map(|offset| offset + 1)?;
  let label = &slice[1..label_end];
  if label.trim().is_empty() {
    return None;
  }

  let destination_start = label_end + 2;
  let destination_end = markdown_link_destination_end(&slice[destination_start..])?;
  let destination = markdown_link_destination(&slice[destination_start..destination_start + destination_end])?;
  Some((label, destination, destination_start + destination_end + 1))
}

fn markdown_link_destination_end(slice: &str) -> Option<usize> {
  let mut escaped = false;
  for (index, ch) in slice.char_indices() {
    if escaped {
      escaped = false;
      continue;
    }
    if ch == '\\' {
      escaped = true;
      continue;
    }
    if ch == ')' {
      return Some(index);
    }
  }
  None
}

fn markdown_link_destination(raw_destination: &str) -> Option<String> {
  let trimmed = raw_destination.trim();
  if trimmed.is_empty() {
    return None;
  }

  let destination = if let Some(body) = trimmed.strip_prefix('<') {
    let end = body.find('>')?;
    &body[..end]
  } else {
    trimmed.split_whitespace().next().unwrap_or("")
  };
  let destination = destination.trim();
  if destination.is_empty() { None } else { Some(destination.to_owned()) }
}

fn markdown_escaped_ascii_punctuation(slice: &str) -> Option<(char, usize)> {
  let mut chars = slice.chars();
  if chars.next()? != '\\' {
    return None;
  }

  let escaped = chars.next()?;
  if !escaped.is_ascii_punctuation() {
    return None;
  }

  Some((escaped, '\\'.len_utf8() + escaped.len_utf8()))
}

fn markdown_underscore_run_len(slice: &str) -> usize {
  slice.bytes().take_while(|&byte| byte == b'_').count()
}

fn markdown_underscore_emphasis_end(input: &str, start: usize, content_start: usize) -> Option<usize> {
  let marker_len = content_start - start;
  // Check both emphasis boundaries so the underscores inside a filename stay literal,
  // even when the filename appears next to emphasized text.
  if marker_len > 3
    || input[..start].ends_with(char::is_alphanumeric)
    || input[content_start..].starts_with(char::is_whitespace)
  {
    return None;
  }

  let mut index = content_start;
  while index < input.len() {
    let slice = &input[index..];
    if let Some((_, len)) = markdown_escaped_ascii_punctuation(slice) {
      index += len;
    } else if slice.starts_with('_') {
      let run_len = markdown_underscore_run_len(slice);
      if run_len == marker_len
        && !input[..index].ends_with(char::is_whitespace)
        && !slice[run_len..].starts_with(char::is_alphanumeric)
      {
        return Some(index);
      }
      index += run_len;
    } else {
      index += slice.chars().next().unwrap().len_utf8();
    }
  }
  None
}

fn append_chat_marked_inline_text(output: &mut String, inline_marks: &mut Vec<i64>, text: &str, flags: i64) {
  let start = output.encode_utf16().count() as i64;
  append_chat_markdown_unescaped_text(output, text);
  let end = output.encode_utf16().count() as i64;
  push_chat_inline_mark(inline_marks, start, end, flags);
}

fn append_chat_linked_inline_text(
  output: &mut String,
  inline_marks: &mut Vec<i64>,
  urls: &mut Vec<ChatMarkdownUrl>,
  label: &str,
  url: String,
) {
  let start = output.encode_utf16().count() as i64;
  let parsed_label = parse_markdown_inline(label);
  output.push_str(&parsed_label.title);
  append_shifted_chat_inline_marks(inline_marks, &parsed_label.inline_marks, start);
  let end = output.encode_utf16().count() as i64;
  push_chat_url(urls, start, end, url);
}

fn append_shifted_chat_inline_marks(inline_marks: &mut Vec<i64>, shifted_marks: &[i64], offset: i64) {
  for chunk in shifted_marks.chunks_exact(3) {
    push_chat_inline_mark(inline_marks, chunk[0] + offset, chunk[1] + offset, chunk[2]);
  }
}

fn append_chat_markdown_unescaped_text(output: &mut String, text: &str) {
  let mut index = 0;
  while index < text.len() {
    if let Some((escaped, len)) = markdown_escaped_ascii_punctuation(&text[index..]) {
      output.push(escaped);
      index += len;
      continue;
    }

    let ch = text[index..].chars().next().unwrap();
    output.push(ch);
    index += ch.len_utf8();
  }
}

fn push_chat_inline_mark(inline_marks: &mut Vec<i64>, start: i64, end: i64, flags: i64) {
  if start >= end || flags == 0 {
    return;
  }
  if inline_marks.len() >= 3 {
    let last_start_index = inline_marks.len() - 3;
    let last_end = inline_marks[last_start_index + 1];
    let last_flags = inline_marks[last_start_index + 2];
    if start < last_end {
      return;
    }
    if start == last_end && flags == last_flags {
      inline_marks[last_start_index + 1] = end;
      return;
    }
  }

  inline_marks.extend([start, end, flags]);
}

fn push_chat_url(urls: &mut Vec<ChatMarkdownUrl>, start: i64, end: i64, url: String) {
  let url = url.trim().to_owned();
  if start >= end || url.is_empty() {
    return;
  }
  if let Some(last) = urls.last_mut() {
    if start < last.end {
      return;
    }
    if start == last.end && last.url == url {
      last.end = end;
      return;
    }
  }

  urls.push(ChatMarkdownUrl { start, end, url });
}

#[cfg(test)]
mod tests {
  use super::*;

  const BULLET: i64 = NOTE_FLAG_BULLET1;
  const NUMBERED: i64 = NOTE_FLAG_NUMBERED;
  const CODE: i64 = NOTE_FLAG_CODE;

  fn level(flags: i64, level: usize) -> i64 {
    note_flags_with_indent_level(flags, level)
  }

  fn notes(markdown: &str) -> Vec<(i64, String)> {
    chat_markdown_items_from_text(markdown)
      .into_iter()
      .map(|item| match item {
        ChatMarkdownItem::Note(note) => (note.flags, note.title),
        ChatMarkdownItem::Divider => (-1, "divider".to_owned()),
        ChatMarkdownItem::Table(_) => (-1, "table".to_owned()),
      })
      .collect()
  }

  fn expected(notes: &[(i64, &str)]) -> Vec<(i64, String)> {
    notes.iter().map(|(flags, title)| (*flags, (*title).to_owned())).collect()
  }

  #[test]
  fn nested_lists_get_indent_levels() {
    let want =
      expected(&[(level(BULLET, 0), "a"), (level(BULLET, 1), "b"), (level(BULLET, 2), "c"), (level(BULLET, 0), "d")]);
    assert_eq!(notes("- a\n  - b\n    - c\n- d"), want);
    assert_eq!(notes("- a\n    - b\n        - c\n- d"), want);
    assert_eq!(notes("- a\n\t- b\n\t\t- c\n- d"), want);
    assert_eq!(notes("- a\n\n  - b\n\n    - c\n\n- d"), want);
  }

  #[test]
  fn numbered_and_bullet_lists_nest_in_each_other() {
    assert_eq!(
      notes("1. a\n   - x\n2) b\n   1. y\n- c\n  1. z"),
      expected(&[
        (level(NUMBERED, 0), "a"),
        (level(BULLET, 1), "x"),
        (level(NUMBERED, 0), "b"),
        (level(NUMBERED, 1), "y"),
        (level(BULLET, 0), "c"),
        (level(NUMBERED, 1), "z"),
      ])
    );
  }

  #[test]
  fn a_marker_indented_past_its_parents_marker_is_a_child() {
    assert_eq!(
      notes("1. a\n  - x\n2. b"),
      expected(&[(level(NUMBERED, 0), "a"), (level(BULLET, 1), "x"), (level(NUMBERED, 0), "b")])
    );
    assert_eq!(
      notes("9. i\n   - x\n10. j\n   - y\n11. k"),
      expected(&[
        (level(NUMBERED, 0), "i"),
        (level(BULLET, 1), "x"),
        (level(NUMBERED, 0), "j"),
        (level(BULLET, 1), "y"),
        (level(NUMBERED, 0), "k"),
      ])
    );
    assert_eq!(notes("- a\n        - b"), expected(&[(level(BULLET, 0), "a"), (level(BULLET, 1), "b")]));
  }

  #[test]
  fn a_marker_indented_one_space_is_a_sibling() {
    assert_eq!(notes("- a\n - b"), expected(&[(level(BULLET, 0), "a"), (level(BULLET, 0), "b")]));
  }

  #[test]
  fn levels_stop_at_the_deepest_a_note_can_have() {
    assert_eq!(
      notes("- 0\n  - 1\n    - 2\n      - 3\n        - 4\n      - 3b\n- 0b"),
      expected(&[
        (level(BULLET, 0), "0"),
        (level(BULLET, 1), "1"),
        (level(BULLET, 2), "2"),
        (level(BULLET, 3), "3"),
        (level(BULLET, 3), "4"),
        (level(BULLET, 3), "3b"),
        (level(BULLET, 0), "0b"),
      ])
    );
  }

  #[test]
  fn an_indented_line_joins_its_list_item() {
    assert_eq!(
      notes("1. a\n   wrapped\n2. *b*\n   **wrapped** [link](https://example.com)"),
      expected(&[(level(NUMBERED, 0), "a wrapped"), (level(NUMBERED, 0), "b wrapped link")])
    );
    let items = chat_markdown_items_from_text("- *b*\n  **wrapped** [link](https://example.com)");
    let ChatMarkdownItem::Note(note) = &items[0] else { panic!() };
    assert_eq!(note.inline_marks, vec![0, 1, NOTE_INLINE_MARK_ITALIC, 2, 9, NOTE_INLINE_MARK_BOLD]);
    assert_eq!((note.urls[0].start, note.urls[0].end), (10, 14));
  }

  #[test]
  fn a_code_block_in_a_list_item_keeps_the_list_going() {
    assert_eq!(
      notes("1. a\n   ```\n   code\n     more\n   ```\n   - child\n2. b"),
      expected(&[
        (level(NUMBERED, 0), "a"),
        (level(CODE, 1), "code\n  more"),
        (level(BULLET, 1), "child"),
        (level(NUMBERED, 0), "b"),
      ])
    );
    assert_eq!(
      notes("- a\n  - b\n    ```\n    code\n    ```\n  - c"),
      expected(&[(level(BULLET, 0), "a"), (level(BULLET, 1), "b"), (level(CODE, 2), "code"), (level(BULLET, 1), "c")])
    );
  }

  #[test]
  fn an_unindented_code_block_ends_the_list() {
    assert_eq!(
      notes("- a\n```\ncode\n```\n  - b"),
      expected(&[(level(BULLET, 0), "a"), (CODE, "code"), (level(BULLET, 0), "b")])
    );
  }

  #[test]
  fn text_after_a_code_block_or_child_stays_in_the_list() {
    assert_eq!(
      notes("1. a\n   ```\n   code\n   ```\n   then\n   more\n\n   apart\n2. b"),
      expected(&[
        (level(NUMBERED, 0), "a"),
        (level(CODE, 1), "code"),
        (level(0, 1), "then more"),
        (level(0, 1), "apart"),
        (level(NUMBERED, 0), "b"),
      ])
    );
    assert_eq!(
      notes("- a\n  - b\n  more of a\n  - c"),
      expected(&[
        (level(BULLET, 0), "a"),
        (level(BULLET, 1), "b"),
        (level(0, 1), "more of a"),
        (level(BULLET, 1), "c")
      ])
    );
  }

  #[test]
  fn unindented_text_ends_the_list() {
    assert_eq!(
      notes("- a\n  - b\n\ntext\n\n  - c"),
      expected(&[(level(BULLET, 0), "a"), (level(BULLET, 1), "b"), (0, "text"), (level(BULLET, 0), "c")])
    );
  }
}

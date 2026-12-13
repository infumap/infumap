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

//! An item's fields as `infumap_update` takes them, read from what is stored: the reverse of applying a change. The
//! undo of a change is made of these values, and a read with `"fields": true` gives all of them as a change, so what
//! the model reads is what it can send back.

use std::collections::HashSet;

use infusdk::item::{
  ArrangeAlgorithm, DividerDirection, Item, ItemType, NoteFlags, PinnedTo, RatingType, RelationshipToParent,
  TableColumn,
};
use infusdk::util::geometry::GRID_SIZE;
use infusdk::util::uid::Uid;
use infusdk::web::WebApiJsonSerializable;
use serde_json::{Map, Value, json};
use time::{Date, OffsetDateTime};

use crate::web::routes::command::chat::add::visible_columns;
use crate::web::routes::command::chat::container_fragments::note_markdown_with_marks;
use crate::web::routes::command::chat::fields::{
  ALIGN_FLAGS, ALIGNS, ColumnSpec, LAYOUTS, NOTE_INDENT_FLAGS, NOTE_INDENT_SHIFT, NoteStyle, RATING_DISPLAYS, SETTINGS,
  Setting, Sort, has_pinned_bands, layout_without_sort,
};
use crate::web::routes::command::chat::markdown::note_inline_text;

pub const PINS: &[(&str, Option<PinnedTo>)] =
  &[("top", Some(PinnedTo::Top)), ("bottom", Some(PinnedTo::Bottom)), ("none", None)];

/// Whether a change can be made to an item of this type: not to passwords, which the tools can't read, nor to
/// placeholders, queries or anything else the UI edits in its own way.
pub fn changeable(item_type: ItemType) -> bool {
  matches!(
    item_type,
    ItemType::Note
      | ItemType::Page
      | ItemType::Table
      | ItemType::Composite
      | ItemType::Rating
      | ItemType::Link
      | ItemType::Divider
      | ItemType::File
      | ItemType::Image
      | ItemType::Text
  )
}

/// What holds an item, which decides the fields of its place it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Holder {
  Spatial,
  Calendar,
  /// A document, list, grid, catalog or justified page.
  Ordered,
  Composite,
  TableRows,
  Attachment,
  /// A page with no parent: the home page.
  Root,
}

impl Holder {
  pub fn of(item: &Item, parent: Option<&Item>) -> Holder {
    let Some(parent) = parent else { return Holder::Root };
    match (&item.relationship_to_parent, parent.item_type) {
      (RelationshipToParent::Attachment, _) => Holder::Attachment,
      (_, ItemType::Composite) => Holder::Composite,
      (_, ItemType::Table) => Holder::TableRows,
      (_, ItemType::Page) => match parent.arrange_algorithm {
        Some(ArrangeAlgorithm::SpatialStretch) => Holder::Spatial,
        Some(ArrangeAlgorithm::Calendar) => Holder::Calendar,
        Some(ArrangeAlgorithm::Table) => Holder::TableRows,
        _ => Holder::Ordered,
      },
      _ => Holder::Root,
    }
  }
}

/// A field's value as `set` takes it, or None where the item has none, which `clear` gives. Toolbar options are read
/// by `restorable`.
pub fn current(item: &Item, name: &str) -> Option<Value> {
  let blocks = |gr: i64| Value::from(gr as f64 / GRID_SIZE as f64);
  let flags = NoteFlags::from_bits_truncate(item.flags.unwrap_or(0));
  match name {
    "title" => match item.item_type {
      // A composite's title shows only with "showTitle", and is often empty.
      ItemType::Composite => item.title.clone().filter(|title| !title.is_empty()).map(Value::from),
      _ => Some(Value::from(item.title.clone().unwrap_or_default())),
    },
    "text" => Some(Value::from(note_parts(item).0)),
    "style" => Some(Value::from(NoteStyle::of(flags).name())),
    "indent" => Some(Value::from((flags.bits() & NOTE_INDENT_FLAGS.bits()) >> NOTE_INDENT_SHIFT)),
    "url" => note_parts(item).1.map(Value::from),
    "layout" => item.arrange_algorithm.map(|layout| Value::from(layout_name(layout))),
    "sort" => Sort::of(item.order_children_by.as_deref().unwrap_or("")).map(Sort::to_json),
    "value" => item.rating.map(Value::from),
    "display" => Some(Value::from(rating_display(item.rating_type.clone()))),
    "target" => item.link_to.as_ref().map(|id| Value::from(format!("infumap://{id}"))),
    "x" => item.spatial_position_gr.as_ref().map(|position| blocks(position.x)),
    "y" => item.spatial_position_gr.as_ref().map(|position| blocks(position.y)),
    "w" => item.spatial_width_gr.map(blocks),
    // A note's height is its own only with the toolbar's "Fixed height".
    "h" if item.item_type == ItemType::Note => {
      item.spatial_height_gr.filter(|_| flags.contains(NoteFlags::ExplicitHeight)).map(blocks)
    }
    "h" => item.spatial_height_gr.map(blocks),
    "date" => Some(Value::from(calendar_date(item.datetime).to_string())),
    "endDate" => item.end_datetime.map(|end| Value::from(calendar_date(end).to_string())),
    "pinned" => Some(Value::from(pin_name(item.pinned_to.clone()))),
    // The columns shown, each by its number: sent back, no cell moves.
    "columns" => item.table_columns.as_ref().map(|columns| {
      let shown = visible_columns(item);
      Value::Array(
        columns.iter().take(shown).enumerate().map(|(from, column)| column_json(Some(from), column)).collect(),
      )
    }),
    _ => None,
  }
}

/// A toolbar option's value, where setting it would store just what is stored. Not where the item stores nothing and
/// the client shows its default, nor where the value read is inherited: a note in a table cell with no alignment of
/// its own follows its column, and setting it "left" would stop that.
pub fn restorable(setting: &Setting, item: &Item) -> Option<Value> {
  let value = (setting.current)(item)?;
  let mut applied = item.clone();
  (setting.apply)(&mut applied, &value);
  let stored = |item: &Item| item.to_api_json().ok();
  (stored(&applied) == stored(item)).then(|| value.to_json())
}

/// The toolbar options an item takes, as `fields::settings` reads them: per name, the first setting for its type, and
/// for a page only if its layout shows it.
fn settings_for(item: &Item) -> Vec<&'static Setting> {
  let mut names = HashSet::new();
  SETTINGS
    .iter()
    .filter(|setting| setting.types.contains(&item.item_type))
    .filter(|setting| names.insert(setting.name))
    .filter(|setting| match (item.item_type, item.arrange_algorithm) {
      (ItemType::Page, Some(layout)) => setting.layouts.is_empty() || setting.layouts.contains(&layout),
      _ => true,
    })
    .collect()
}

/// Every field a change can set on an item, with its current value, as a change: `{"item": …, "set": {…}}`. Sending it
/// back unchanged changes nothing. `parent` is what the item is in or attached to.
pub fn item_fields(item: &Item, parent: Option<&Item>, dock_page_id: &Uid) -> Value {
  let holder = Holder::of(item, parent);
  let flags = NoteFlags::from_bits_truncate(item.flags.unwrap_or(0));
  let mut names = match item.item_type {
    ItemType::Note => {
      let mut names = vec!["text", "style"];
      // Indent nests list items, and is refused on other notes.
      if NoteStyle::of(NoteFlags::from_bits_truncate(flags.bits())).is_list() {
        names.push("indent");
      }
      names.push("url");
      names
    }
    ItemType::Page => {
      let layout = item.arrange_algorithm.unwrap_or(ArrangeAlgorithm::SpatialStretch);
      match layout {
        ArrangeAlgorithm::Table => vec!["title", "layout", "columns", "sort"],
        _ if layout_without_sort(layout).is_none() => vec!["title", "layout", "sort"],
        _ => vec!["title", "layout"],
      }
    }
    ItemType::Table => vec!["title", "columns", "sort"],
    ItemType::Composite => vec!["title"],
    ItemType::Rating => vec!["value", "display"],
    ItemType::Link => vec!["target"],
    ItemType::File | ItemType::Image | ItemType::Text => vec!["title"],
    _ => Vec::new(),
  };
  let mut set = Map::new();
  for name in names.drain(..) {
    if let Some(value) = current(item, name) {
      set.insert(name.to_owned(), value);
    }
  }
  for setting in settings_for(item) {
    if let Some(value) = restorable(setting, item) {
      set.insert(setting.name.to_owned(), value);
    }
  }
  // A row's note with no alignment of its own shows its column's, so "left" would misstate it. Setting "left" stores
  // nothing there, so the undo of an alignment change, which restores what is stored, still gives it.
  if holder == Holder::TableRows && ALIGN_FLAGS.iter().all(|(_, bit)| flags.bits() & bit == 0) {
    set.remove("align");
  }
  let vertical = item.divider_direction == Some(DividerDirection::Vertical);
  let place: &[&str] = match holder {
    Holder::Spatial => match item.item_type {
      ItemType::Rating => &["x", "y"],
      ItemType::Divider if vertical => &["x", "y", "h"],
      ItemType::Divider => &["x", "y", "w"],
      ItemType::Note | ItemType::Table => &["x", "y", "w", "h"],
      _ => &["x", "y", "w"],
    },
    Holder::Calendar => &["date", "endDate"],
    Holder::Ordered if parent.is_some_and(|parent| has_pinned_bands(parent, dock_page_id)) => &["pinned"],
    _ => &[],
  };
  for name in place {
    if let Some(value) = current(item, name) {
      set.insert((*name).to_owned(), value);
    }
  }
  json!({ "item": format!("infumap://{}", item.id), "set": set })
}

/// A note's text as Markdown and the link over the whole note, as a change gives them, and whether the Markdown reads
/// back as the same text. A link that covers all of the text is the note's "url", as add stores one: the two can't be
/// told apart.
///
/// Reads give a note's text as Markdown without escaping it, so a literal `*` or `[` reads back as formatting. Here,
/// where the text is a value to send back, a note with no marks or links of its own has those characters escaped. One
/// with both is left as reads give it, and said not to be exact.
pub fn note_parts(note: &Item) -> (String, Option<String>, bool) {
  let text = note.title.clone().unwrap_or_default();
  let urls = note.urls.as_deref().unwrap_or(&[]);
  let whole = match urls {
    [url] if url.start == 0 && url.end == text.encode_utf16().count() as i64 && !text.is_empty() => {
      Some(url.url.clone())
    }
    _ => None,
  };
  let flags = NoteFlags::from_bits_truncate(note.flags.unwrap_or(0));
  if flags.contains(NoteFlags::Code) {
    return (text, whole, true);
  }
  let inline_urls = if whole.is_some() { 0 } else { urls.len() };
  let reads_back = |markdown: &str| {
    let (plain, _, read_urls) = note_inline_text(markdown);
    plain == text && read_urls.len() == inline_urls
  };
  let markdown = match whole {
    Some(_) => note_markdown_with_marks(&Item { urls: Some(Vec::new()), ..note.clone() }),
    None => note_markdown_with_marks(note),
  };
  if reads_back(&markdown) {
    return (markdown, whole, true);
  }
  if note.inline_marks.as_deref().unwrap_or(&[]).is_empty() && inline_urls == 0 {
    let escaped = text
      .chars()
      .flat_map(|ch| if "\\*_[]`~<>!".contains(ch) { vec!['\\', ch] } else { vec![ch] })
      .collect::<String>();
    if reads_back(&escaped) {
      return (escaped, whole, true);
    }
  }
  (markdown, whole, false)
}

/// A column as reads and `set` give it: by its number `from`, unless it is to be a new one.
pub fn column_json(from: Option<usize>, column: &TableColumn) -> Value {
  let mut entry = json!({ "name": column.name, "w": column.width_gr as f64 / GRID_SIZE as f64 });
  if let Some(field) = &column.field {
    entry["field"] = Value::from(field.clone());
  }
  if let Some(from) = from {
    entry["from"] = Value::from(from);
  }
  if let Some((name, _)) = ALIGNS.iter().find(|(_, align)| align.is_some() && *align == column.align) {
    entry["align"] = Value::from(*name);
  }
  entry
}

/// A table's columns, or a table-layout page's, for a sort by column.
pub fn column_specs(item: &Item) -> Vec<ColumnSpec> {
  item
    .table_columns
    .iter()
    .flatten()
    .map(|column| ColumnSpec {
      name: column.name.clone(),
      field: column.field.clone(),
      align: column.align.clone(),
      w: None,
    })
    .collect()
}

/// The day a calendar item is on, as reads give it: in UTC.
pub fn calendar_date(datetime: i64) -> Date {
  OffsetDateTime::from_unix_timestamp(datetime).map_or(OffsetDateTime::UNIX_EPOCH.date(), |datetime| datetime.date())
}

fn layout_name(layout: ArrangeAlgorithm) -> &'static str {
  LAYOUTS.iter().find(|(_, known)| *known == layout).map_or("spatial", |(name, _)| *name)
}

fn rating_display(display: Option<RatingType>) -> &'static str {
  let display = display.unwrap_or(RatingType::Star);
  RATING_DISPLAYS.iter().find(|(_, known)| *known == display).map_or("stars", |(name, _)| *name)
}

fn pin_name(pinned: Option<PinnedTo>) -> &'static str {
  PINS.iter().find(|(_, known)| *known == pinned).map_or("none", |(name, _)| *name)
}

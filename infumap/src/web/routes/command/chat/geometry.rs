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

//! The heights of items on spatial pages, in blocks, as the chat tools give them.
//!
//! Some heights follow from stored fields: a page's from its width and aspect, a table's from its own height. Where
//! text sets the height, as for notes, files and composites, the web client measures it in the browser, in the
//! user's own font (`measureLineCount` in web/src/layout/text.ts). The font stack starts with ui-sans-serif, so each
//! system draws it differently, and the server can only estimate. The estimate is one model for everyone.
//!
//! Measured in headless Chrome, a line of 16 px body text holds 9.3, 15.7, 29.1, 49.5 and 74.2 characters at widths
//! of 4, 6, 10, 16 and 24 blocks in Liberation Sans (Arial's metrics, close to Helvetica, Segoe UI and San
//! Francisco), and 8.1, 12.8, 24.0, 42.9 and 68.0 in DejaVu Sans, common on Linux desktops without those fonts. The
//! model, 8 px a character less 1.75 characters a line lost to wrapping at word boundaries, gives 9, 15, 27, 45 and
//! 69: between the two at every width, and nearer the wider font. A height estimated too tall costs some unused
//! space; one too short makes items overlap.

use infusdk::item::{ArrangeAlgorithm, CompositeFlags, Item, ItemIconMode, ItemType, NoteFlags};
use infusdk::util::geometry::GRID_SIZE;

/// LINE_HEIGHT_PX: a block is one line of body text high and this many pixels square at natural size.
const BLOCK_PX: f64 = 24.0;
/// NOTE_PADDING_PX, on each side, unless the note hides its border.
const NOTE_INSET_PX: f64 = 5.0;
/// NOTE_BULLET_TEXT_INSET_PX, NOTE_NUMBERED_TEXT_INSET_PX and NOTE_LIST_INDENT_WIDTH_PX.
const BULLET_TEXT_INSET_PX: f64 = 18.0;
const NUMBERED_TEXT_INSET_PX: f64 = 30.0;
const LIST_INDENT_PX: f64 = 18.0;
/// The model's average width of a character of 16 px body text (see the module comment).
const BODY_CHAR_PX: f64 = 8.0;
/// Monospace at 16 px: 0.6 em.
const CODE_CHAR_PX: f64 = 9.6;
/// Bold text is a little wider.
const BOLD_WIDTH: f64 = 1.05;
/// Characters of a line's width left unused, on average, by wrapping at word boundaries.
const WRAP_LOSS_CHARS: f64 = 1.75;
/// COMPOSITE_ITEM_GAP_BL.
const COMPOSITE_ITEM_GAP_BL: f64 = 0.15;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Height {
  /// Follows from stored fields, as the client works it out.
  Known(f64),
  /// Set by text, which the user's font lays out: an estimate.
  Estimated(f64),
  Unknown,
}

/// The height, in blocks, of an item on a spatial page. `placement` is the child of the page and `content` what it
/// shows: the same item, or a link's target, or None for a link that can't be followed. `members` are the contents
/// of a composite's members in order, None for one that can't be read; they are ignored for other items.
pub(super) fn spatial_height_bl(placement: &Item, content: Option<&Item>, members: &[Option<&Item>]) -> Height {
  let width = blocks(placement.spatial_width_gr.unwrap_or(0));
  let Some(content) = content else {
    // An unavailable link is drawn as a one-line placeholder.
    return Height::Known(1.0);
  };
  match content.item_type {
    // A link to such a note has a height of its own, as the link's size stands in for the note's.
    ItemType::Note if has_explicit_height(content) && placement.spatial_height_gr.is_some_and(|height| height > 0) => {
      Height::Known(blocks(placement.spatial_height_gr.unwrap_or(0)))
    }
    ItemType::Table => placement.spatial_height_gr.map_or(Height::Unknown, |height| Height::Known(blocks(height))),
    ItemType::Divider => Height::Known(blocks(placement.spatial_height_gr.unwrap_or(0)).max(1.0)),
    ItemType::Composite => composite_height_bl(content, width, members),
    _ => fixed_or_text_height_bl(content, width),
  }
}

/// The height of a note's text laid out `width_bl` wide, as the client draws a note on a spatial page.
pub(super) fn note_text_height_bl(note: &Item, width_bl: f64) -> f64 {
  let flags = NoteFlags::from_bits_truncate(note.flags.unwrap_or(0));
  let icon = note_shows_icon(note, &flags);
  text_height_bl(note.title.as_deref().unwrap_or(""), width_bl, flags, icon)
}

/// The height of an item whose height follows from its width and type alone: everything but tables, dividers and
/// composites, whose heights come from elsewhere.
fn fixed_or_text_height_bl(content: &Item, width_bl: f64) -> Height {
  // The client rounds derived heights to half blocks, with half a block the least.
  let half_blocks = |bl: f64| ((bl * 2.0).round() / 2.0).max(0.5);
  match content.item_type {
    ItemType::Note => Height::Estimated(note_text_height_bl(content, width_bl)),
    ItemType::Page => content
      .natural_aspect
      .filter(|aspect| *aspect > 0.0)
      .map_or(Height::Unknown, |aspect| Height::Known(half_blocks(width_bl / aspect))),
    ItemType::Image => content
      .image_size_px
      .as_ref()
      .filter(|size| size.w > 0)
      .map_or(Height::Unknown, |size| Height::Known(half_blocks(width_bl * size.h as f64 / size.w as f64))),
    // A file or text item shows its title, wrapped as a note's text is, after its icon.
    ItemType::File | ItemType::Text => Height::Estimated(text_height_bl(
      content.title.as_deref().unwrap_or(""),
      width_bl,
      NoteFlags::None,
      content.icon_mode != Some(ItemIconMode::None),
    )),
    ItemType::Rating | ItemType::Password | ItemType::Search => Height::Known(1.0),
    _ => Height::Unknown,
  }
}

/// A composite's height, as the client's `CompositeFns.calcSpatialDimensionsBl` works it out: its title line if it
/// shows one, then its members at its width with a small gap between them, rounded up to half a block. A member that
/// can't be read leaves it unknown.
fn composite_height_bl(composite: &Item, width_bl: f64, members: &[Option<&Item>]) -> Height {
  let shows_title =
    CompositeFlags::from_bits_truncate(composite.flags.unwrap_or(0)).contains(CompositeFlags::ShowTitle);
  let mut total = if shows_title { 1.0 } else { 0.0 };
  let mut estimated = false;
  for (index, member) in members.iter().enumerate() {
    if index > 0 || shows_title {
      total += COMPOSITE_ITEM_GAP_BL;
    }
    let Some(member) = member else {
      return Height::Unknown;
    };
    // Pages and images keep their own width up to the composite's; everything else takes the composite's.
    let member_width = match member.item_type {
      ItemType::Page | ItemType::Image => blocks(member.spatial_width_gr.unwrap_or(0)).min(width_bl),
      _ => width_bl,
    };
    let height = match member.item_type {
      // A composite draws its notes with their border, and at their measured height, whatever height they were given.
      ItemType::Note => {
        let flags = NoteFlags::from_bits_truncate(member.flags.unwrap_or(0)) - NoteFlags::HideBorder;
        let icon = note_shows_icon(member, &flags);
        Height::Estimated(text_height_bl(member.title.as_deref().unwrap_or(""), member_width, flags, icon))
      }
      ItemType::Table => member.spatial_height_gr.map_or(Height::Unknown, |height| Height::Known(blocks(height))),
      ItemType::Divider => Height::Known(blocks(member.spatial_height_gr.unwrap_or(0)).max(1.0)),
      _ => fixed_or_text_height_bl(member, member_width),
    };
    match height {
      Height::Known(height) => total += height,
      Height::Estimated(height) => {
        total += height;
        estimated = true;
      }
      Height::Unknown => return Height::Unknown,
    }
  }
  let total = round_up_to_half_block(total);
  if estimated { Height::Estimated(total) } else { Height::Known(total) }
}

/// The height of text laid out `width_bl` wide in a note box with `flags`: lines at the model's characters per line
/// (see the module comment), each paragraph at least one, times the style's line height, rounded up to half a block
/// as `measureLineCount` rounds, and at least one block. `icon` is an icon before the first line, which takes about a
/// block of it.
fn text_height_bl(text: &str, width_bl: f64, flags: NoteFlags, icon: bool) -> f64 {
  let (font_scale, bold) = if flags.contains(NoteFlags::Heading1) {
    (1.9, true)
  } else if flags.contains(NoteFlags::Heading2) {
    (1.45, true)
  } else if flags.contains(NoteFlags::Heading3) {
    (1.2, true)
  } else if flags.contains(NoteFlags::Heading4) {
    (1.0, true)
  } else {
    (1.0, false)
  };
  let char_px = if flags.contains(NoteFlags::Code) { CODE_CHAR_PX } else { BODY_CHAR_PX }
    * font_scale
    * if bold { BOLD_WIDTH } else { 1.0 };
  let inset_px = if flags.contains(NoteFlags::HideBorder) { 0.0 } else { NOTE_INSET_PX };
  let indent_level = if flags.contains(NoteFlags::Indent2) {
    2.0
  } else if flags.contains(NoteFlags::Indent1) {
    1.0
  } else {
    0.0
  };
  // As noteTextBlockPaddingLeftPx: a list item's text starts after its marker and its indent.
  let list_px = if flags.contains(NoteFlags::Bullet1) {
    BULLET_TEXT_INSET_PX + indent_level * LIST_INDENT_PX
  } else if flags.contains(NoteFlags::Numbered) {
    NUMBERED_TEXT_INSET_PX + indent_level * LIST_INDENT_PX
  } else {
    0.0
  };
  let text_px = (width_bl * BLOCK_PX - 2.0 * inset_px - list_px).max(char_px);
  let chars_per_line = (text_px / char_px - WRAP_LOSS_CHARS).max(1.0);
  let icon_chars = if icon { BLOCK_PX * font_scale / char_px } else { 0.0 };
  let lines: f64 = text
    .split('\n')
    .enumerate()
    .map(|(index, paragraph)| {
      let chars = paragraph.chars().count() as f64 + if index == 0 { icon_chars } else { 0.0 };
      (chars / chars_per_line).ceil().max(1.0)
    })
    .sum();
  round_up_to_half_block(lines * font_scale).max(1.0)
}

/// Whether the client draws an icon before a note's text (`noteIconKind`): an emoji or symbol it was given, or a
/// favicon for a link at the start of its text, though not on a list item, where it would land before the marker.
fn note_shows_icon(note: &Item, flags: &NoteFlags) -> bool {
  let starts_with_link = note.urls.as_ref().is_some_and(|urls| urls.iter().any(|url| url.start == 0));
  match note.icon_mode {
    Some(ItemIconMode::Symbol) => true,
    Some(ItemIconMode::Favicon) => starts_with_link,
    Some(ItemIconMode::Auto) | None => starts_with_link && !flags.intersects(NoteFlags::Bullet1 | NoteFlags::Numbered),
    Some(ItemIconMode::None) => false,
  }
}

fn has_explicit_height(note: &Item) -> bool {
  NoteFlags::from_bits_truncate(note.flags.unwrap_or(0)).contains(NoteFlags::ExplicitHeight)
}

fn blocks(gr: i64) -> f64 {
  gr as f64 / GRID_SIZE as f64
}

fn round_up_to_half_block(bl: f64) -> f64 {
  // Text measured at a whole number of lines can come out a hair over, from floating point.
  (bl * 2.0 - 1e-9).ceil() / 2.0
}

/// An item's box on a spatial page, in blocks, where its height is known or estimated.
pub struct Rect {
  pub x: f64,
  pub y: f64,
  pub w: f64,
  pub h: f64,
  pub estimated: bool,
}

impl Rect {
  pub fn of(placement: &Item, content: Option<&Item>, members: &[Option<&Item>]) -> Option<Rect> {
    let position = placement.spatial_position_gr.as_ref()?;
    // A rating is drawn a block square, whatever width it was given.
    let w = match content {
      Some(content) if content.item_type == ItemType::Rating => 1.0,
      _ => blocks(placement.spatial_width_gr.unwrap_or(0)),
    };
    let (h, estimated) = match spatial_height_bl(placement, content, members) {
      Height::Known(h) => (h, false),
      Height::Estimated(h) => (h, true),
      Height::Unknown => return None,
    };
    Some(Rect { x: blocks(position.x), y: blocks(position.y), w, h, estimated })
  }

  pub fn overlaps(&self, other: &Rect) -> bool {
    self.x < other.x + other.w && other.x < self.x + self.w && self.y < other.y + other.h && other.y < self.y + self.h
  }
}

pub fn is_spatial_page(item: &Item) -> bool {
  item.item_type == ItemType::Page && item.arrange_algorithm == Some(ArrangeAlgorithm::SpatialStretch)
}

/// Blocks to grid units.
pub fn gr(blocks: f64) -> i64 {
  (blocks * GRID_SIZE as f64).round() as i64
}

#[cfg(test)]
mod tests {
  use super::*;

  fn chars_per_line(width_bl: f64) -> f64 {
    (width_bl * BLOCK_PX - 2.0 * NOTE_INSET_PX) / BODY_CHAR_PX - WRAP_LOSS_CHARS
  }

  #[test]
  fn the_model_lies_between_the_measured_fonts() {
    let liberation_sans = [(4.0, 9.3), (6.0, 15.7), (10.0, 29.1), (16.0, 49.5), (24.0, 74.2)];
    let dejavu_sans = [8.1, 12.8, 24.0, 42.9, 68.0];
    for ((width, wide), narrow) in liberation_sans.into_iter().zip(dejavu_sans) {
      let model = chars_per_line(width);
      assert!(narrow <= model && model <= wide, "{width} blocks: {model} is not between {narrow} and {wide}");
    }
  }

  #[test]
  fn text_takes_a_block_a_line_and_headings_their_line_height() {
    // 27 characters a line at 10 blocks wide.
    assert_eq!(text_height_bl("", 10.0, NoteFlags::None, false), 1.0);
    assert_eq!(text_height_bl(&"x".repeat(27), 10.0, NoteFlags::None, false), 1.0);
    assert_eq!(text_height_bl(&"x".repeat(28), 10.0, NoteFlags::None, false), 2.0);
    assert_eq!(text_height_bl("a\nb\n\nc", 10.0, NoteFlags::None, false), 4.0, "each paragraph starts a line");
    assert_eq!(text_height_bl("Title", 10.0, NoteFlags::Heading1, false), 2.0, "1.9 lines, rounded up");
    assert_eq!(text_height_bl("Title", 10.0, NoteFlags::Heading2, false), 1.5);
    let long_heading = "x".repeat(20);
    assert_eq!(text_height_bl(&long_heading, 10.0, NoteFlags::Heading1, false), 4.0, "two lines of 1.9");
  }

  #[test]
  fn list_markers_indents_and_icons_take_room() {
    let text = "x".repeat(26);
    assert_eq!(text_height_bl(&text, 10.0, NoteFlags::None, false), 1.0);
    assert_eq!(text_height_bl(&text, 10.0, NoteFlags::Bullet1, false), 2.0);
    assert_eq!(text_height_bl(&text, 10.0, NoteFlags::None, true), 2.0);
    let short = "x".repeat(22);
    assert_eq!(text_height_bl(&short, 10.0, NoteFlags::Bullet1, false), 1.0);
    assert_eq!(text_height_bl(&short, 10.0, NoteFlags::Bullet1 | NoteFlags::Indent2, false), 2.0);
  }

  fn item(item_type: ItemType, configure: impl FnOnce(&mut Item)) -> Item {
    let mut item = Item::new_note(
      &"0".repeat(32),
      vec![128],
      infusdk::util::geometry::Vector { x: 0, y: 0 },
      10 * GRID_SIZE,
      infusdk::item::RelationshipToParent::Child,
      "",
      NoteFlags::None,
      None,
    );
    item.item_type = item_type;
    configure(&mut item);
    item
  }

  #[test]
  fn a_composite_adds_up_its_members() {
    let composite = item(ItemType::Composite, |item| {
      item.spatial_width_gr = Some(10 * GRID_SIZE);
      item.flags = Some(0);
    });
    let heading = item(ItemType::Note, |item| {
      item.title = Some("Kyoto".to_owned());
      item.flags = Some(NoteFlags::Heading2.bits());
    });
    let body = item(ItemType::Note, |item| item.title = Some("x".repeat(40)));
    let rating = item(ItemType::Rating, |_| {});
    // 1.5 + 0.15 + 2 + 0.15 + 1, rounded up.
    assert_eq!(
      spatial_height_bl(&composite, Some(&composite), &[Some(&heading), Some(&body), Some(&rating)]),
      Height::Estimated(5.0)
    );
    assert_eq!(spatial_height_bl(&composite, Some(&composite), &[Some(&rating), None]), Height::Unknown);
    assert_eq!(spatial_height_bl(&composite, Some(&composite), &[Some(&rating)]), Height::Known(1.0));
  }
}

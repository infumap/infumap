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

//! Items built from specs: the part of adding that doesn't depend on who adds them or where. Chat add builds a call's
//! items with it, and work items build their answers with it, so an answer is the same item a chat would make from the
//! same spec.

use infusdk::item::{
  ArrangeAlgorithm, DividerDirection, Item, NoteFlags, NoteUrl, PinnedTo, RelationshipToParent, TableColumn, TableFlags,
};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::uid::Uid;
use serde_json::Value;

use super::spec::{ColumnSpec, Spec, SpecKind};
use crate::util::ordering::new_ordering_within;
use crate::web::routes::command::chat::fields::midday;
use crate::web::routes::command::chat::geometry::gr;
use crate::web::routes::command::chat::markdown::note_inline_text;

// The client's defaults for new items (the `create` functions in web/src/items), in blocks. A composite takes a note's
// width: the UI only makes one by wrapping an item, and gives it that item's width. The bare constructor's 4 is never
// what a user sees.
pub(super) const NOTE_WIDTH_BL: i64 = 10;
pub(super) const PAGE_WIDTH_BL: i64 = 4;
pub(super) const LINK_WIDTH_BL: i64 = 4;
pub(super) const LINK_HEIGHT_BL: i64 = 4;
pub(super) const TABLE_WIDTH_BL: i64 = 11;
pub(super) const TABLE_HEIGHT_BL: i64 = 6;
pub(super) const DIVIDER_WIDTH_BL: i64 = 4;
pub(super) const TEXT_WIDTH_BL: i64 = 8;
pub(super) const WORK_WIDTH_BL: i64 = 8;
pub(super) const COMPOSITE_WIDTH_BL: i64 = NOTE_WIDTH_BL;
pub(super) const PAGE_INNER_WIDTH_BL: i64 = 60;
pub(super) const PAGE_COLUMN_WIDTH_BL: i64 = 8;
pub(super) const PAGE_GRID_COLUMNS: i64 = 6;
pub(super) const PAGE_GRID_CELL_ASPECT: f64 = 1.5;
pub(super) const PAGE_DOCUMENT_WIDTH_BL: i64 = 30;
pub(super) const PAGE_JUSTIFIED_ROW_ASPECT: f64 = 7.0;
pub(super) const PAGE_CALENDAR_DAY_ROW_HEIGHT_BL: f64 = 1.0;
/// The client sorts a new page's children by title, and keeps a new table's in the order given.
pub(super) const PAGE_DEFAULT_ORDER: &str = "value[ASC]";

/// What holds an item, which decides how it is placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::web::routes::command) enum Holder {
  Spatial,
  Calendar,
  /// A document, list, grid, catalog or justified page.
  Ordered,
  Composite,
  TableRows,
  Attachment,
}

impl Holder {
  pub fn of_layout(layout: ArrangeAlgorithm) -> Holder {
    match layout {
      ArrangeAlgorithm::SpatialStretch => Holder::Spatial,
      ArrangeAlgorithm::Calendar => Holder::Calendar,
      ArrangeAlgorithm::Table => Holder::TableRows,
      _ => Holder::Ordered,
    }
  }
}

/// Where an item goes.
pub(in crate::web::routes::command) struct At {
  pub parent_id: Uid,
  pub relationship: RelationshipToParent,
  pub ordering: Vec<u8>,
  pub holder: Holder,
  /// The width of the composite an item is in, which its members take.
  pub composite_width_gr: Option<i64>,
  pub pinned_to: Option<PinnedTo>,
  /// Whether the parent is a list page with pinned bands, which a spec's "pinned" can put the item in.
  pub pins: bool,
}

/// An item's width: a composite's members take the composite's, but for pages, which keep their own up to the
/// composite's; otherwise the spec's, or the default for its type.
pub(in crate::web::routes::command) fn width_gr(spec: &Spec, at: &At, default_bl: i64) -> i64 {
  match at.composite_width_gr {
    Some(width) if !matches!(spec.kind, SpecKind::Page(_)) => width,
    Some(width) => (default_bl * GRID_SIZE).min(width),
    None => spec.w.map_or(default_bl * GRID_SIZE, gr),
  }
}

/// Builds items from specs. The builder decides who owns them, where they go once built, and how problems are
/// reported; the items themselves are built here, the same for every builder.
pub(in crate::web::routes::command) trait Build {
  /// The user the items are for.
  fn owner_id(&self) -> Uid;
  /// The natural aspect of new pages.
  fn natural_aspect(&self) -> f64;
  fn push_item(&mut self, item: Item);
  /// Called for each item built from a spec (not for placeholders), before it is pushed.
  fn record_created(&mut self, _spec: &Spec, _item: &Item) {}
  fn report_invalid(&mut self, path: &str, message: &str);
  fn push_warning(&mut self, message: String);
  /// Whether to leave a spec out, with everything in it and attached to it.
  fn skip(&mut self, _spec: &Spec) -> bool {
    false
  }
  /// Builds links, text, downloaded files and work items for a chat.
  /// None leaves the spec out, with the problems reported.
  fn chat_item(&mut self, _spec: &Spec, _at: &At, _position: Vector<i64>) -> Option<Item> {
    None
  }

  /// Builds the item a spec describes, with what is in it and attached to it, at `at`.
  fn build(&mut self, spec: &Spec, at: At) {
    if self.skip(spec) {
      return;
    }
    let row = at.holder == Holder::TableRows;
    let position = match at.holder {
      Holder::Spatial => Vector { x: gr(spec.x.unwrap_or(0.0)), y: gr(spec.y.unwrap_or(0.0)) },
      _ => Vector { x: 0, y: 0 },
    };
    let width = |default_bl: i64| width_gr(spec, &at, default_bl);
    let parent_id = &at.parent_id;
    let relationship = at.relationship.clone();
    let ordering = at.ordering.clone();
    let mut item = match &spec.kind {
      SpecKind::Note(note) => {
        // A code note's text is code, so * and [ are kept as they are.
        let (text, marks, mut urls) = match note.flags().contains(NoteFlags::Code) {
          true => (note.text.clone(), Vec::new(), Vec::new()),
          false => note_inline_text(&note.text),
        };
        if let Some(url) = &note.url {
          if !urls.is_empty() {
            self.report_invalid(
              &format!("{}.url", spec.path),
              "\"url\" links the whole note, so its text can't have links of its own. Leave out the [text](…) \
               links, or the \"url\".",
            );
          }
          urls = vec![NoteUrl { start: 0, end: text.encode_utf16().count() as i64, url: url.clone() }];
        }
        let mut item =
          Item::new_note(parent_id, ordering, position, width(NOTE_WIDTH_BL), relationship, &text, note.flags(), None);
        item.inline_marks = Some(marks);
        item.urls = Some(urls);
        item
      }
      SpecKind::Page(page) => {
        let columns = match &page.columns {
          Some(columns) => table_columns(columns, None),
          None => {
            vec![TableColumn {
              width_gr: PAGE_COLUMN_WIDTH_BL * GRID_SIZE,
              name: "Title".to_owned(),
              field: None,
              align: None,
            }]
          }
        };
        let column_count = columns.len() as i64;
        let order = page.sort.map_or_else(|| PAGE_DEFAULT_ORDER.to_owned(), |sort| sort.order_children_by());
        let mut item = Item::new_page(
          Some(parent_id),
          ordering,
          position,
          width(PAGE_WIDTH_BL),
          relationship,
          &page.title,
          &order,
          0,
          0,
          0,
          self.natural_aspect(),
          PAGE_INNER_WIDTH_BL * GRID_SIZE,
          page.layout,
          PAGE_GRID_COLUMNS,
          PAGE_GRID_CELL_ASPECT,
          PAGE_DOCUMENT_WIDTH_BL,
          PAGE_JUSTIFIED_ROW_ASPECT,
          PAGE_CALENDAR_DAY_ROW_HEIGHT_BL,
          columns,
          column_count,
        );
        set_default_popup(&mut item);
        item
      }
      SpecKind::Composite { title, .. } => {
        let mut item = Item::new_composite(parent_id, ordering, position, width(COMPOSITE_WIDTH_BL), relationship);
        if let Some(title) = title {
          item.title = Some(title.clone());
        }
        item
      }
      SpecKind::Table(table) => {
        let width_gr = width(TABLE_WIDTH_BL);
        let columns = table_columns(&table.columns, Some(width_gr));
        let column_count = columns.len() as i64;
        // Column names are given, so the header shows them. Rows wrap, as tables made from chat Markdown do.
        Item::new_table(
          parent_id,
          ordering,
          position,
          width_gr,
          spec.h.map_or(TABLE_HEIGHT_BL * GRID_SIZE, gr),
          relationship,
          &table.title,
          TableFlags::ShowColHeader | TableFlags::WrapRows,
          columns,
          column_count,
          &table.sort.map(|sort| sort.order_children_by()).unwrap_or_default(),
        )
      }
      SpecKind::Rating { value, display } => {
        Item::new_rating(parent_id, ordering, position, relationship, *value, *display)
      }
      // Made horizontal, with its length as its width; the direction setting turns it, swapping the two.
      SpecKind::Divider => Item::new_divider(
        parent_id,
        ordering,
        position,
        if spec.vertical() { spec.h.map_or(DIVIDER_WIDTH_BL * GRID_SIZE, gr) } else { width(DIVIDER_WIDTH_BL) },
        GRID_SIZE,
        relationship,
        DividerDirection::Horizontal,
      ),
      SpecKind::Link { .. } | SpecKind::Text(_) | SpecKind::File(_) | SpecKind::Work(_) => {
        match self.chat_item(spec, &at, position) {
          Some(item) => item,
          None => return,
        }
      }
    };
    for (setting, value) in &spec.settings {
      (setting.apply)(&mut item, value);
    }
    if let (SpecKind::Note(_), Some(h)) = (&spec.kind, spec.h) {
      // The toolbar's "Fixed height".
      item.flags = Some(item.flags.unwrap_or(0) | NoteFlags::ExplicitHeight.bits());
      item.spatial_height_gr = Some(gr(h));
    }
    item.owner_id = self.owner_id();
    item.pinned_to = at.pinned_to;
    if let Some(pinned) = spec.pinned {
      match at.pins {
        true => item.pinned_to = pinned,
        // Only a page made in this call gets here: one that exists was checked with its place.
        false if at.holder == Holder::Ordered => self.report_invalid(
          &format!("{}.pinned", spec.path),
          "\"pinned\" is for items in a list page, and this page isn't one.",
        ),
        false => {}
      }
    }
    if at.holder == Holder::Calendar
      && let Some(date) = spec.date
    {
      item.datetime = midday(date);
      item.end_datetime = spec.end_date.filter(|end_date| *end_date > date).map(midday);
    }
    let id = item.id.clone();
    let composite_width_gr = item.spatial_width_gr;
    self.record_created(spec, &item);
    self.push_item(item);

    match &spec.kind {
      SpecKind::Page(page) => {
        self.build_children(
          &page.items,
          &id,
          Holder::of_layout(page.layout),
          None,
          page.layout == ArrangeAlgorithm::List,
        );
        if let Some(columns) = &page.columns {
          self.warn_hidden_new_cells(&page.items, columns.len(), &page.title);
        }
      }
      SpecKind::Composite { items, .. } => {
        self.build_children(items, &id, Holder::Composite, composite_width_gr, false)
      }
      SpecKind::Table(table) => {
        self.build_children(&table.items, &id, Holder::TableRows, None, false);
        self.warn_hidden_new_cells(&table.items, table.columns.len(), &table.title);
      }
      _ => {}
    }
    let mut ordering: Option<Vec<u8>> = None;
    for (index, attachment) in spec.attachments.iter().enumerate() {
      let next = new_ordering_within(ordering.as_ref(), None);
      ordering = Some(next.clone());
      match attachment {
        // A failed cell of a row is left empty, so the cells after it stay in their columns. With none after it,
        // there is nothing to keep in place, and an empty cell at the end would only show as a hatched box.
        Some(attachment) if row && self.skip(attachment) => {
          let later = spec.attachments[index + 1..]
            .iter()
            .any(|later| later.as_ref().is_none_or(|later| later.failed_download().is_none()));
          if later {
            let mut placeholder = Item::new_placeholder(&id, next);
            placeholder.owner_id = self.owner_id();
            self.push_item(placeholder);
          }
        }
        Some(attachment) => self.build(
          attachment,
          At {
            parent_id: id.clone(),
            relationship: RelationshipToParent::Attachment,
            ordering: next,
            holder: Holder::Attachment,
            composite_width_gr: None,
            pinned_to: None,
            pins: false,
          },
        ),
        None => {
          let mut placeholder = Item::new_placeholder(&id, next);
          placeholder.owner_id = self.owner_id();
          self.push_item(placeholder);
        }
      }
    }
  }

  fn build_children(
    &mut self,
    specs: &[Spec],
    parent_id: &Uid,
    holder: Holder,
    composite_width_gr: Option<i64>,
    pins: bool,
  ) {
    let mut ordering: Option<Vec<u8>> = None;
    for spec in specs {
      let next = new_ordering_within(ordering.as_ref(), None);
      ordering = Some(next.clone());
      self.build(
        spec,
        At {
          parent_id: parent_id.clone(),
          relationship: RelationshipToParent::Child,
          ordering: next,
          holder,
          composite_width_gr,
          pinned_to: None,
          pins,
        },
      );
    }
  }

  fn warn_hidden_new_cells(&mut self, rows: &[Spec], columns: usize, title: &str) {
    for row in rows.iter().filter(|row| row.attachments.len() + 1 > columns) {
      self.push_warning(format!(
        "{}: {} has {columns} columns, so this row's attachments after the first {} are hidden.",
        row.path,
        Value::String(title.to_owned()),
        columns.saturating_sub(1)
      ));
    }
  }
}

/// Columns as stored. Widths not given share what the given ones leave of `total_gr`, a table's width, or are a new
/// page's column width when there is no total.
pub(super) fn table_columns(columns: &[ColumnSpec], total_gr: Option<i64>) -> Vec<TableColumn> {
  let given = columns.iter().filter_map(|column| column.w).map(gr).sum::<i64>();
  let open = columns.iter().filter(|column| column.w.is_none()).count() as i64;
  let shared = match total_gr {
    Some(total) if open > 0 => ((total - given) / open).max(GRID_SIZE),
    _ => PAGE_COLUMN_WIDTH_BL * GRID_SIZE,
  };
  columns
    .iter()
    .map(|column| TableColumn {
      width_gr: column.w.map_or(shared, gr),
      name: column.name.clone(),
      field: None,
      align: column.align,
    })
    .collect()
}

/// The default popup of a new page, as the client sets it once it knows the page's shape
/// (applyAutoPageAspectToNewPage), and the default popup of a table cell.
pub(super) fn set_default_popup(page: &mut Item) {
  let inner_width_gr = page.inner_spatial_width_gr.unwrap_or(PAGE_INNER_WIDTH_BL * GRID_SIZE) as f64;
  let aspect = page.natural_aspect.unwrap_or(2.0);
  let grid = GRID_SIZE as f64;
  page.default_popup_position_gr = Some(Vector {
    x: ((inner_width_gr / 2.0) / grid).round() as i64 * GRID_SIZE,
    y: ((inner_width_gr / aspect) * 0.4 / grid).round() as i64 * GRID_SIZE,
  });
  let width_candidate = ((inner_width_gr / 2.0) / grid).floor() * grid;
  let height_candidate = (((inner_width_gr / aspect) / 2.0) / grid).floor() * grid;
  let width_candidate_2 = (height_candidate * aspect / grid).floor() * grid;
  page.default_popup_width_gr = Some(width_candidate.min(width_candidate_2) as i64);
  page.default_cell_popup_position_norm = Some(Vector { x: 0.5, y: 0.5 });
  page.default_cell_popup_width_norm = Some(0.6);
}

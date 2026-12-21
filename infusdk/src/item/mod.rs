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

pub mod legacy_table;
pub mod sort_order;
pub mod table_row;
pub mod work;

use crate::util::geometry::{Dimensions, GRID_SIZE, Vector};
use crate::util::hash::{combine_hashes, hash_f64_to_uid, hash_i64_to_uid, hash_string_to_uid, hash_u8_vec_to_uid};
use crate::util::infu::{InfuError, InfuResult};
use crate::util::json;
use crate::util::time::unix_now_secs_i64;
use crate::util::uid::{EMPTY_UID, Uid, is_uid, new_uid};
use crate::web::WebApiJsonSerializable;
use bitflags::bitflags;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use work::WorkFields;

use crate::db::kv_store::JsonLogSerializable;

bitflags! {
  pub struct  NoteFlags: i64 {
    const None =           0x000;
    const Heading3 =       0x001;
    const ShowCopyIcon =   0x002;
    const Heading1 =       0x004;
    const Heading2 =       0x008;
    const Bullet1 =        0x010;
    const AlignCenter =    0x020;
    const AlignRight =     0x040;
    const AlignJustify =   0x080;
    const HideBorder =     0x100;
    const Code       =     0x200;
    const ExplicitHeight = 0x400;
    const Unused =      0x800;
    const Heading4 =       0x1000;
    const Indent1 =        0x2000;
    const Indent2 =        0x4000;
    const Numbered =       0x8000;
    const AlignLeft =      0x10000;
  }
}

bitflags! {
  pub struct TableFlags: i64 {
    const None =           0x000;
    const ShowColHeader =  0x001;
    const HideTitle =      0x002;
    const WrapRows =       0x004;
  }
}

bitflags! {
  pub struct CompositeFlags: i64 {
    const None =           0x000;
    const HideBorder =     0x001;
    const ShowTitle =      0x002;
  }
}

pub const PAGE_HIDE_DOCUMENT_TITLE_FLAG: i64 = 0x002;
pub const PAGE_DISABLE_LINE_ITEM_EXPAND_FLAG: i64 = 0x100;
pub const PAGE_DISABLE_MANUAL_CHILD_ADD_FLAG: i64 = 0x200;
pub const PAGE_SHOW_TABLE_COL_HEADER_FLAG: i64 = 0x400;
pub const PAGE_TABLE_WRAP_ROWS_FLAG: i64 = 0x800;
/// The page is a collection: its direct link children are members. 0x004–0x020 are free in the current code but were
/// IsDraft and CalendarIndependentRows, and may still be set in stored pages, so they are not reused.
pub const PAGE_COLLECTION_FLAG: i64 = 0x1000;
pub const IMAGE_NO_CROP_FLAG: i64 = 0x002;

/// Page and table flags with the same meaning, translated on page/table conversion.
pub const PAGE_TABLE_FLAG_PAIRS: [(i64, TableFlags); 2] = [
  (PAGE_SHOW_TABLE_COL_HEADER_FLAG, TableFlags::ShowColHeader),
  (PAGE_TABLE_WRAP_ROWS_FLAG, TableFlags::WrapRows),
];

bitflags! {
  pub struct FileFlags: i64 {
    const None =                 0x000;
    const Unused =             0x001;
  }
}

bitflags! {
  pub struct PasswordFlags: i64 {
    const None =                 0x000;
    const Unused =             0x001;
  }
}

#[derive(Debug, PartialEq)]
pub enum PermissionFlags {
  #[allow(dead_code)]
  None = 0x000,
  Public = 0x001,
}

#[derive(Debug, PartialEq)]
pub enum RelationshipToParent {
  NoParent,
  Child,
  Attachment,
}

impl RelationshipToParent {
  pub fn as_str(&self) -> &'static str {
    match self {
      RelationshipToParent::Attachment => "attachment",
      RelationshipToParent::Child => "child",
      RelationshipToParent::NoParent => "no-parent",
    }
  }

  pub fn from_str(s: &str) -> InfuResult<RelationshipToParent> {
    match s {
      "attachment" => Ok(RelationshipToParent::Attachment),
      "child" => Ok(RelationshipToParent::Child),
      "no-parent" => Ok(RelationshipToParent::NoParent),
      other => Err(format!("Invalid RelationshipToParent value: '{}'.", other).into()),
    }
  }
}

impl Clone for RelationshipToParent {
  fn clone(&self) -> Self {
    match self {
      Self::NoParent => Self::NoParent,
      Self::Child => Self::Child,
      Self::Attachment => Self::Attachment,
    }
  }
}

/// The edge of its parent a child is pinned to, out of the parent's ordered or sorted children. Like groupId (and
/// unlike flags, whose bits mean different things for each item type), this places the child in its parent, so it
/// applies to every item type and is only valid for children.
#[derive(Debug, PartialEq, Copy, Clone)]
pub enum PinnedTo {
  Top,
  Bottom,
}

impl PinnedTo {
  pub fn as_str(&self) -> &'static str {
    match self {
      PinnedTo::Top => "top",
      PinnedTo::Bottom => "bottom",
    }
  }

  pub fn from_str(s: &str) -> InfuResult<PinnedTo> {
    match s {
      "top" => Ok(PinnedTo::Top),
      "bottom" => Ok(PinnedTo::Bottom),
      other => Err(format!("Invalid PinnedTo value: '{}'.", other).into()),
    }
  }
}

#[derive(Debug, PartialEq, Copy, Clone)]
pub enum ArrangeAlgorithm {
  SpatialStretch,
  Grid,
  Catalog,
  Justified,
  List,
  Table,
  Document,
  SingleCell,
  // Gallery,
  Calendar,
}

impl ArrangeAlgorithm {
  pub fn as_str(&self) -> &'static str {
    match self {
      ArrangeAlgorithm::SpatialStretch => "spatial-stretch",
      ArrangeAlgorithm::Grid => "grid",
      ArrangeAlgorithm::Catalog => "catalog",
      ArrangeAlgorithm::Justified => "justified",
      ArrangeAlgorithm::List => "list",
      ArrangeAlgorithm::Table => "table",
      ArrangeAlgorithm::Document => "document",
      ArrangeAlgorithm::SingleCell => "single-cell",
      // ArrangeAlgorithm::Gallery => "gallery",
      ArrangeAlgorithm::Calendar => "calendar",
    }
  }

  pub fn from_str(s: &str) -> InfuResult<ArrangeAlgorithm> {
    match s {
      "spatial-stretch" => Ok(ArrangeAlgorithm::SpatialStretch),
      "grid" => Ok(ArrangeAlgorithm::Grid),
      "catalog" => Ok(ArrangeAlgorithm::Catalog),
      "justified" => Ok(ArrangeAlgorithm::Justified),
      "list" => Ok(ArrangeAlgorithm::List),
      "table" => Ok(ArrangeAlgorithm::Table),
      "document" => Ok(ArrangeAlgorithm::Document),
      "single-cell" => Ok(ArrangeAlgorithm::SingleCell),
      // "gallery" => Ok(ArrangeAlgorithm::Gallery),
      "calendar" => Ok(ArrangeAlgorithm::Calendar),
      other => Err(format!("Invalid ArrangeAlgorithm value: '{}'.", other).into()),
    }
  }
}

#[derive(Debug, PartialEq, Copy, Clone)]
pub enum ItemIconMode {
  Auto,
  None,
  Symbol,
  Favicon,
}

impl ItemIconMode {
  pub fn as_str(&self) -> &'static str {
    match self {
      ItemIconMode::Auto => "auto",
      ItemIconMode::None => "none",
      ItemIconMode::Symbol => "symbol",
      ItemIconMode::Favicon => "favicon",
    }
  }

  pub fn from_str(s: &str) -> InfuResult<ItemIconMode> {
    match s {
      "auto" => Ok(ItemIconMode::Auto),
      "none" => Ok(ItemIconMode::None),
      "symbol" => Ok(ItemIconMode::Symbol),
      "favicon" => Ok(ItemIconMode::Favicon),
      other => Err(format!("Invalid ItemIconMode value: '{}'.", other).into()),
    }
  }
}

fn validate_item_icon_mode(item_type: ItemType, icon_mode: ItemIconMode, item_id: &str) -> InfuResult<ItemIconMode> {
  if icon_mode == ItemIconMode::Favicon && item_type != ItemType::Note {
    return Err(
      format!("'favicon' iconMode is not applicable to item type '{}' for item '{}'.", item_type, item_id).into(),
    );
  }
  Ok(icon_mode)
}

/// Default alignment of cells in a table column. Left is implicit via absence.
#[derive(Serialize, Deserialize, Debug, PartialEq, Copy, Clone)]
#[serde(rename_all = "lowercase")]
pub enum TableColumnAlign {
  Center,
  Right,
}

impl TableColumnAlign {
  pub fn as_str(&self) -> &'static str {
    match self {
      TableColumnAlign::Center => "center",
      TableColumnAlign::Right => "right",
    }
  }

  pub fn from_str(s: &str) -> InfuResult<TableColumnAlign> {
    match s {
      "center" => Ok(TableColumnAlign::Center),
      "right" => Ok(TableColumnAlign::Right),
      other => Err(format!("Invalid TableColumnAlign value: '{}'.", other).into()),
    }
  }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TableColumn {
  #[serde(rename = "widthGr")]
  pub width_gr: i64,
  /// The row heading at index zero, otherwise the attachment's field name.
  pub name: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub align: Option<TableColumnAlign>,
}

/// Page-only values retained while a Table-arranged page is represented as a table item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedPageSettings {
  pub spatial_width_gr: i64,
  pub flags: i64,
  pub permission_flags: i64,
  pub natural_aspect: f64,
  pub background_color_index: i64,
  pub inner_spatial_width_gr: i64,
  pub list_width_gr: Option<i64>,
  pub default_popup_position_gr: Vector<i64>,
  pub default_popup_width_gr: i64,
  pub popup_position_gr: Option<Vector<i64>>,
  pub popup_width_gr: Option<i64>,
  pub default_cell_popup_position_norm: Option<Vector<f64>>,
  pub default_cell_popup_width_norm: Option<f64>,
  pub cell_popup_position_norm: Option<Vector<f64>>,
  pub cell_popup_width_norm: Option<f64>,
  pub grid_number_of_columns: i64,
  pub grid_cell_aspect: f64,
  pub doc_width_bl: i64,
  pub justified_row_aspect: f64,
  pub calendar_day_row_height_bl: Option<f64>,
}

/// Table-only values retained while a table item is represented as a page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedTableSettings {
  pub spatial_width_gr: i64,
  pub spatial_height_gr: i64,
  pub flags: i64,
}

impl SavedPageSettings {
  pub fn from_page(page: &Item) -> InfuResult<Self> {
    if page.item_type != ItemType::Page {
      return Err("Cannot save page settings from a non-page item.".into());
    }
    Ok(Self {
      spatial_width_gr: page.spatial_width_gr.ok_or("Page has no spatialWidthGr.")?,
      flags: page.flags.ok_or("Page has no flags.")?,
      permission_flags: page.permission_flags.ok_or("Page has no permissionFlags.")?,
      natural_aspect: page.natural_aspect.ok_or("Page has no naturalAspect.")?,
      background_color_index: page.background_color_index.ok_or("Page has no backgroundColorIndex.")?,
      inner_spatial_width_gr: page.inner_spatial_width_gr.ok_or("Page has no innerSpatialWidthGr.")?,
      list_width_gr: page.list_width_gr,
      default_popup_position_gr: page.default_popup_position_gr.clone().ok_or("Page has no defaultPopupPositionGr.")?,
      default_popup_width_gr: page.default_popup_width_gr.ok_or("Page has no defaultPopupWidthGr.")?,
      popup_position_gr: page.popup_position_gr.clone(),
      popup_width_gr: page.popup_width_gr,
      default_cell_popup_position_norm: page.default_cell_popup_position_norm.clone(),
      default_cell_popup_width_norm: page.default_cell_popup_width_norm,
      cell_popup_position_norm: page.cell_popup_position_norm.clone(),
      cell_popup_width_norm: page.cell_popup_width_norm,
      grid_number_of_columns: page.grid_number_of_columns.ok_or("Page has no gridNumberOfColumns.")?,
      grid_cell_aspect: page.grid_cell_aspect.ok_or("Page has no gridCellAspect.")?,
      doc_width_bl: page.doc_width_bl.ok_or("Page has no docWidthBl.")?,
      justified_row_aspect: page.justified_row_aspect.ok_or("Page has no justifiedRowAspect.")?,
      calendar_day_row_height_bl: page.calendar_day_row_height_bl,
    })
  }
}

impl SavedTableSettings {
  pub fn from_table(table: &Item) -> InfuResult<Self> {
    if table.item_type != ItemType::Table {
      return Err("Cannot save table settings from a non-table item.".into());
    }
    Ok(Self {
      spatial_width_gr: table.spatial_width_gr.ok_or("Table has no spatialWidthGr.")?,
      spatial_height_gr: table.spatial_height_gr.ok_or("Table has no spatialHeightGr.")?,
      flags: table.flags.ok_or("Table has no flags.")?,
    })
  }
}

/// Initial item size for a Table-arranged page. Restored table dimensions take priority.
pub fn embedded_table_size_from_page(page: &Item, parent: &Item) -> InfuResult<Dimensions<i64>> {
  if page.item_type != ItemType::Page || parent.item_type != ItemType::Page {
    return Err("An embedded table requires a page and a parent page.".into());
  }
  if let Some(saved) = &page.saved_table_settings {
    return Ok(Dimensions { w: saved.spatial_width_gr, h: saved.spatial_height_gr });
  }

  let columns = page.table_columns.as_ref().ok_or("Page has no tableColumns.")?;
  let visible_count = page.number_of_visible_columns.ok_or("Page has no numberOfVisibleColumns.")?.max(0) as usize;
  let columns_width_gr = columns.iter().take(visible_count).fold(0_i64, |width, col| width.saturating_add(col.width_gr));
  let minimum_width_gr = 8 * GRID_SIZE;
  let parent_width_gr = parent.inner_spatial_width_gr.unwrap_or(minimum_width_gr).max(minimum_width_gr);
  Ok(Dimensions {
    w: columns_width_gr.max(minimum_width_gr).min(parent_width_gr),
    h: 6 * GRID_SIZE,
  })
}

pub fn page_width_from_table(table: &Item) -> InfuResult<i64> {
  if table.item_type != ItemType::Table {
    return Err("Cannot select a page width from a non-table item.".into());
  }
  Ok(table.saved_page_settings.as_ref().map(|saved| saved.spatial_width_gr).unwrap_or(4 * GRID_SIZE))
}

#[derive(Debug, Clone, PartialEq)]
pub struct NoteUrl {
  pub start: i64,
  pub end: i64,
  pub url: String,
}

#[derive(Debug, PartialEq, Copy, Clone)]
pub enum RatingType {
  Number,
  Star,
  HorizontalBar,
  VerticalBar,
}

impl RatingType {
  pub fn as_str(&self) -> &'static str {
    match self {
      RatingType::Number => "Number",
      RatingType::Star => "Star",
      RatingType::HorizontalBar => "HorizontalBar",
      RatingType::VerticalBar => "VerticalBar",
    }
  }

  pub fn from_str(s: &str) -> InfuResult<RatingType> {
    match s {
      "Number" => Ok(RatingType::Number),
      "Star" => Ok(RatingType::Star),
      "HorizontalBar" => Ok(RatingType::HorizontalBar),
      "VerticalBar" => Ok(RatingType::VerticalBar),
      other => Err(format!("Invalid RatingType value: '{}'.", other).into()),
    }
  }
}

#[derive(Debug, PartialEq, Copy, Clone)]
pub enum DividerDirection {
  Horizontal,
  Vertical,
}

impl DividerDirection {
  pub fn as_str(&self) -> &'static str {
    match self {
      DividerDirection::Horizontal => "horizontal",
      DividerDirection::Vertical => "vertical",
    }
  }

  pub fn from_str(s: &str) -> InfuResult<DividerDirection> {
    match s {
      "horizontal" => Ok(DividerDirection::Horizontal),
      "vertical" => Ok(DividerDirection::Vertical),
      other => Err(format!("Invalid DividerDirection value: '{}'.", other).into()),
    }
  }
}

#[derive(Debug, PartialEq, Copy, Clone)]
pub enum ItemType {
  Page,
  Table,
  Composite,
  Note,
  File,
  Text,
  Password,
  Image,
  Rating,
  Link,
  Search,
  Divider,
  Placeholder,
  Work,
}

impl ItemType {
  pub fn as_str(&self) -> &'static str {
    match self {
      ItemType::Page => "page",
      ItemType::Table => "table",
      ItemType::Composite => "composite",
      ItemType::Note => "note",
      ItemType::File => "file",
      ItemType::Text => "text",
      ItemType::Password => "password",
      ItemType::Image => "image",
      ItemType::Rating => "rating",
      ItemType::Link => "link",
      ItemType::Search => "query",
      ItemType::Divider => "divider",
      ItemType::Placeholder => "placeholder",
      ItemType::Work => "work",
    }
  }

  pub fn from_str(s: &str) -> InfuResult<ItemType> {
    match s {
      "page" => Ok(ItemType::Page),
      "table" => Ok(ItemType::Table),
      "composite" => Ok(ItemType::Composite),
      "note" => Ok(ItemType::Note),
      "file" => Ok(ItemType::File),
      "text" => Ok(ItemType::Text),
      "password" => Ok(ItemType::Password),
      "image" => Ok(ItemType::Image),
      "rating" => Ok(ItemType::Rating),
      "link" => Ok(ItemType::Link),
      "query" | "search" => Ok(ItemType::Search),
      "divider" => Ok(ItemType::Divider),
      "placeholder" => Ok(ItemType::Placeholder),
      "work" => Ok(ItemType::Work),
      other => Err(format!("Invalid ItemType value: '{}'.", other).into()),
    }
  }
}

impl std::fmt::Display for ItemType {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(self.as_str())
  }
}

pub fn is_positionable_type(item_type: ItemType) -> bool {
  item_type != ItemType::Placeholder
}

pub fn is_attachments_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::File
    || item_type == ItemType::Text
    || item_type == ItemType::Note
    || item_type == ItemType::Page
    || item_type == ItemType::Table
    || item_type == ItemType::Image
    || item_type == ItemType::Password
}

/// A container the user puts items in: a page, table or composite. A work item holds its answer as a child, but isn't
/// one of these: nothing can be put in it, nor is it listed, read, filled or searched as a container. Code about where
/// items may be stored and how changes to them are synced uses `holds_children_item_type`.
pub fn is_container_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::Page || item_type == ItemType::Table || item_type == ItemType::Composite
}

/// Whether items of the type may have children: containers, and work items, whose one child is their answer.
pub fn holds_children_item_type(item_type: ItemType) -> bool {
  is_container_item_type(item_type) || item_type == ItemType::Work
}

pub fn is_data_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::File || item_type == ItemType::Text || item_type == ItemType::Image
}

pub fn is_x_sizeable_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::File
    || item_type == ItemType::Text
    || item_type == ItemType::Note
    || item_type == ItemType::Page
    || item_type == ItemType::Table
    || item_type == ItemType::Image
    || item_type == ItemType::Password
    || item_type == ItemType::Search
    || item_type == ItemType::Divider
    || item_type == ItemType::Composite
    || item_type == ItemType::Work
}

pub fn is_y_sizeable_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::Table || item_type == ItemType::Divider
}

/// Types whose height is stored only sometimes. A note's, when it has an explicit height. A work item's, as a link's
/// is, for the answer it shows in its place: a table answer is drawn at the work item's height. Unset, the answer's
/// own height is used.
pub fn optional_height_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::Note || item_type == ItemType::Work
}

pub fn is_titled_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::File
    || item_type == ItemType::Text
    || item_type == ItemType::Note
    || item_type == ItemType::Page
    || item_type == ItemType::Table
    || item_type == ItemType::Composite
    || item_type == ItemType::Image
    || item_type == ItemType::Search
    || item_type == ItemType::Work
}

pub fn is_tabular_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::Table || item_type == ItemType::Page
}

pub fn is_colorable_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::Page
}

pub fn is_aspect_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::Page
}

pub fn is_image_item(item: &Item) -> bool {
  item.item_type == ItemType::Image
}

pub fn is_page_item(item: &Item) -> bool {
  item.item_type == ItemType::Page
}

pub fn is_table_item(item: &Item) -> bool {
  item.item_type == ItemType::Table
}

pub fn is_composite_item(item: &Item) -> bool {
  item.item_type == ItemType::Composite
}

pub fn is_link_item(item: &Item) -> bool {
  item.item_type == ItemType::Link
}

pub fn is_flags_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::Table
    || item_type == ItemType::Note
    || item_type == ItemType::File
    || item_type == ItemType::Text
    || item_type == ItemType::Password
    || item_type == ItemType::Composite
    || item_type == ItemType::Page
    || item_type == ItemType::Image
    || item_type == ItemType::Search
}

pub fn is_icon_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::Note
    || item_type == ItemType::File
    || item_type == ItemType::Text
    || item_type == ItemType::Password
}

pub fn is_permission_flags_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::Page
}

pub fn is_popup_positionable_item_type(item_type: ItemType) -> bool {
  item_type == ItemType::Page || item_type == ItemType::Image
}

pub const OBJECT_VERSION_ID_FIELD: &str = "objectVersionId";

const ALL_JSON_FIELDS: [&'static str; 71] = [
  "__recordType",
  "itemType",
  "ownerId",
  OBJECT_VERSION_ID_FIELD,
  "id",
  "parentId",
  "relationshipToParent",
  "field",
  "groupId",
  "pinnedTo",
  "creationDate",
  "lastModifiedDate",
  "dateTime",
  "endDateTime",
  "ordering",
  "title",
  "spatialPositionGr",
  "spatialWidthGr",
  "innerSpatialWidthGr",
  "listWidthGr",
  "naturalAspect",
  "backgroundColorIndex",
  "defaultPopupPositionGr",
  "defaultPopupWidthGr",
  "popupPositionGr",
  "popupWidthGr",
  "defaultCellPopupPositionNorm",
  "defaultCellPopupWidthNorm",
  "cellPopupPositionNorm",
  "cellPopupWidthNorm",
  "arrangeAlgorithm",
  "url",
  "urls",
  "emoji",
  "iconMode",
  "originalCreationDate",
  "spatialHeightGr",
  "imageSizePx",
  "thumbnail",
  "mimeType",
  "fileSizeBytes",
  "rating",
  "ratingType",
  "dividerDirection",
  "tableColumns",
  "linkTo",
  "gridNumberOfColumns",
  "orderChildrenBy",
  "text",
  "flags",
  "permissionFlags",
  "inlineMarks",
  "documentWidthBl",
  "documentShowTitle",
  "docWidthBl",
  "gridCellAspect",
  "justifiedRowAspect",
  "calendarDayRowHeightBl",
  "numberOfVisibleColumns",
  "savedPageSettings",
  "savedTableSettings",
  work::ARCHETYPE_ID_FIELD,
  work::INSTRUCTION_FIELD,
  work::WORK_ANSWER_FIELD,
  work::WORK_INPUTS_FIELD,
  work::WORK_MODEL_FIELD,
  work::WORK_TOOLS_FIELD,
  work::WORK_RUN_FIELD,
  work::WORK_SOURCES_CHANGED_FIELD,
  work::WORK_EXECUTION_FIELD,
  work::WORK_RECIPE_FIELD,
];

/// All-encompassing Item type and corresponding serialization / validation logic.
/// The implementation is largely hand-rolled - e.g. doesn't leverage the default Rust
/// serde Serialize/Deserialize attributes or JSON Schema for validation. This is
/// because the requirements are quite specialized:
///  - Different serialized data for web apis vs db log use.
///  - Handling of updates, where only a subset of fields are present.
///  - Custom validation logic (e.g. related to item type classes).
///  - A flat (straightforward) serialized structure of a more complex object model.
/// It may make sense to do something more general at some point, but for now I
/// think the naive long-winded approach is just fine.
#[derive(Debug)]
pub struct Item {
  pub item_type: ItemType,
  pub owner_id: Uid,
  pub id: Uid,
  /// Current published transcript of a query. Only the server's item log carries this reference.
  pub object_version_id: Option<u32>,
  pub parent_id: Option<Uid>,
  pub relationship_to_parent: RelationshipToParent,
  /// Name on the attachment relationship, independent of the item's title.
  pub field: Option<String>,
  pub group_id: Option<Uid>,
  pub pinned_to: Option<PinnedTo>,
  pub creation_date: i64,
  pub last_modified_date: i64,
  pub datetime: i64,
  pub end_datetime: Option<i64>,
  pub ordering: Vec<u8>,

  // container
  pub order_children_by: Option<String>, // see sort_order.

  // positionable (everything but placeholder).
  pub spatial_position_gr: Option<Vector<i64>>,

  // x-sizeable
  pub spatial_width_gr: Option<i64>,

  // y-sizeable
  pub spatial_height_gr: Option<i64>,

  // titled
  pub title: Option<String>,

  // data
  pub original_creation_date: Option<i64>,
  pub mime_type: Option<String>,
  pub file_size_bytes: Option<i64>,

  // text document view
  pub document_width_bl: Option<i64>,
  pub document_show_title: Option<bool>,

  // tabular
  pub table_columns: Option<Vec<TableColumn>>,
  pub number_of_visible_columns: Option<i64>,

  // flags
  pub flags: Option<i64>,

  // permission flags
  pub permission_flags: Option<i64>,

  // colorable
  pub background_color_index: Option<i64>,

  // aspect
  pub natural_aspect: Option<f64>,

  // page
  pub inner_spatial_width_gr: Option<i64>,
  pub list_width_gr: Option<i64>,
  pub arrange_algorithm: Option<ArrangeAlgorithm>,
  pub default_popup_position_gr: Option<Vector<i64>>,
  pub default_popup_width_gr: Option<i64>,
  pub popup_position_gr: Option<Vector<i64>>,
  pub popup_width_gr: Option<i64>,
  pub default_cell_popup_position_norm: Option<Vector<f64>>,
  pub default_cell_popup_width_norm: Option<f64>,
  pub cell_popup_position_norm: Option<Vector<f64>>,
  pub cell_popup_width_norm: Option<f64>,
  pub grid_number_of_columns: Option<i64>,
  pub grid_cell_aspect: Option<f64>,
  pub doc_width_bl: Option<i64>,
  pub justified_row_aspect: Option<f64>,
  pub calendar_day_row_height_bl: Option<f64>,

  // Inactive presentation settings for page/table conversion.
  pub saved_page_settings: Option<SavedPageSettings>,
  pub saved_table_settings: Option<SavedTableSettings>,

  // note
  // `url` is retained as a legacy input field only. New note data uses `urls`.
  pub url: Option<String>,
  pub urls: Option<Vec<NoteUrl>>,
  pub emoji: Option<String>,
  pub icon_mode: Option<ItemIconMode>,
  pub inline_marks: Option<Vec<i64>>,

  // file

  // password
  pub text: Option<String>,

  // table

  // image
  pub image_size_px: Option<Dimensions<i64>>,
  pub thumbnail: Option<String>,

  // rating
  pub rating: Option<i64>,
  pub rating_type: Option<RatingType>,

  // divider
  pub divider_direction: Option<DividerDirection>,

  // link
  pub link_to: Option<Uid>,
  // composite

  // work: `Some` exactly for a work item.
  pub work: Option<WorkFields>,
  // Separate from WorkFields so copying a definition or serializing a work item for a client never copies grants.
  pub work_execution: Option<Box<work::WorkExecution>>,
}

impl Clone for Item {
  fn clone(&self) -> Self {
    Self {
      item_type: self.item_type.clone(),
      owner_id: self.owner_id.clone(),
      id: self.id.clone(),
      object_version_id: self.object_version_id,
      parent_id: self.parent_id.clone(),
      relationship_to_parent: self.relationship_to_parent.clone(),
      field: self.field.clone(),
      group_id: self.group_id.clone(),
      pinned_to: self.pinned_to.clone(),
      creation_date: self.creation_date.clone(),
      last_modified_date: self.last_modified_date.clone(),
      datetime: self.datetime.clone(),
      end_datetime: self.end_datetime.clone(),
      ordering: self.ordering.clone(),
      order_children_by: self.order_children_by.clone(),
      spatial_position_gr: self.spatial_position_gr.clone(),
      spatial_width_gr: self.spatial_width_gr.clone(),
      spatial_height_gr: self.spatial_height_gr.clone(),
      title: self.title.clone(),
      original_creation_date: self.original_creation_date.clone(),
      mime_type: self.mime_type.clone(),
      file_size_bytes: self.file_size_bytes.clone(),
      document_width_bl: self.document_width_bl.clone(),
      document_show_title: self.document_show_title.clone(),
      flags: self.flags.clone(),
      permission_flags: self.permission_flags.clone(),
      inner_spatial_width_gr: self.inner_spatial_width_gr.clone(),
      list_width_gr: self.list_width_gr.clone(),
      natural_aspect: self.natural_aspect.clone(),
      background_color_index: self.background_color_index.clone(),
      arrange_algorithm: self.arrange_algorithm.clone(),
      default_popup_position_gr: self.default_popup_position_gr.clone(),
      default_popup_width_gr: self.default_popup_width_gr.clone(),
      popup_position_gr: self.popup_position_gr.clone(),
      popup_width_gr: self.popup_width_gr.clone(),
      default_cell_popup_position_norm: self.default_cell_popup_position_norm.clone(),
      default_cell_popup_width_norm: self.default_cell_popup_width_norm.clone(),
      cell_popup_position_norm: self.cell_popup_position_norm.clone(),
      cell_popup_width_norm: self.cell_popup_width_norm.clone(),
      grid_number_of_columns: self.grid_number_of_columns.clone(),
      grid_cell_aspect: self.grid_cell_aspect.clone(),
      doc_width_bl: self.doc_width_bl.clone(),
      justified_row_aspect: self.justified_row_aspect.clone(),
      calendar_day_row_height_bl: self.calendar_day_row_height_bl.clone(),
      saved_page_settings: self.saved_page_settings.clone(),
      saved_table_settings: self.saved_table_settings.clone(),
      url: self.url.clone(),
      urls: self.urls.clone(),
      emoji: self.emoji.clone(),
      icon_mode: self.icon_mode.clone(),
      inline_marks: self.inline_marks.clone(),
      table_columns: self.table_columns.clone(),
      number_of_visible_columns: self.number_of_visible_columns.clone(),
      image_size_px: self.image_size_px.clone(),
      thumbnail: self.thumbnail.clone(),
      rating: self.rating.clone(),
      rating_type: self.rating_type.clone(),
      divider_direction: self.divider_direction.clone(),
      link_to: self.link_to.clone(),
      text: self.text.clone(),
      work: self.work.clone(),
      work_execution: self.work_execution.clone(),
    }
  }
}

const NOTE_INLINE_MARK_ALLOWED_FLAGS: i64 = 0x003;

fn get_note_inline_marks_field(
  map: &serde_json::Map<String, serde_json::Value>,
  field: &str,
) -> InfuResult<Option<Vec<i64>>> {
  let Some(value) = map.get(field) else {
    return Ok(None);
  };
  let values = value.as_array().ok_or(format!("'{}' field was not of type 'array'.", field))?;
  let mut result = Vec::with_capacity(values.len());
  for value in values {
    let value = value.as_i64().ok_or(format!("'{}' field contained a non-integer value.", field))?;
    result.push(value);
  }
  Ok(Some(result))
}

fn validate_note_inline_marks(inline_marks: &[i64], title: &str, item_id: &str) -> InfuResult<()> {
  if inline_marks.len() % 3 != 0 {
    return Err(
      format!("'inlineMarks' field for note '{}' must contain triples of start, end, flags.", item_id).into(),
    );
  }

  let title_len_utf16 = title.encode_utf16().count() as i64;
  let mut previous_end = 0i64;
  let mut previous_flags = None::<i64>;

  for (index, mark) in inline_marks.chunks_exact(3).enumerate() {
    let start = mark[0];
    let end = mark[1];
    let flags = mark[2];
    if start < 0 || end < 0 || flags < 0 {
      return Err(format!("'inlineMarks' field for note '{}' contains a negative value.", item_id).into());
    }
    if start >= end {
      return Err(format!("'inlineMarks' field for note '{}' contains an empty or reversed range.", item_id).into());
    }
    if end > title_len_utf16 {
      return Err(format!("'inlineMarks' field for note '{}' contains a range past the note title.", item_id).into());
    }
    if flags == 0 || (flags & !NOTE_INLINE_MARK_ALLOWED_FLAGS) != 0 {
      return Err(
        format!("'inlineMarks' field for note '{}' contains invalid mark flags '{}'.", item_id, flags).into(),
      );
    }
    if index > 0 && start < previous_end {
      return Err(
        format!("'inlineMarks' field for note '{}' contains overlapping or unsorted ranges.", item_id).into(),
      );
    }
    if index > 0 && start == previous_end && previous_flags == Some(flags) {
      return Err(
        format!("'inlineMarks' field for note '{}' contains adjacent ranges with identical flags.", item_id).into(),
      );
    }
    previous_end = end;
    previous_flags = Some(flags);
  }

  Ok(())
}

fn note_inline_marks_to_array(inline_marks: &[i64]) -> Value {
  Value::Array(inline_marks.iter().map(|value| Value::Number((*value).into())).collect::<Vec<_>>())
}

fn get_note_urls_field(
  map: &serde_json::Map<String, serde_json::Value>,
  field: &str,
) -> InfuResult<Option<Vec<NoteUrl>>> {
  let Some(value) = map.get(field) else {
    return Ok(None);
  };
  let values = value.as_array().ok_or(format!("'{}' field was not of type 'array'.", field))?;
  let mut result = Vec::with_capacity(values.len());
  for value in values {
    let object = value.as_object().ok_or(format!("'{}' field contained a non-object value.", field))?;
    result.push(NoteUrl {
      start: json::get_integer_field(object, "start")?.ok_or(format!("'{}' entry was missing 'start'.", field))?,
      end: json::get_integer_field(object, "end")?.ok_or(format!("'{}' entry was missing 'end'.", field))?,
      url: json::get_string_field(object, "url")?.ok_or(format!("'{}' entry was missing 'url'.", field))?,
    });
  }
  Ok(Some(result))
}

fn validate_note_urls(urls: &[NoteUrl], title: &str, item_id: &str) -> InfuResult<()> {
  let title_len_utf16 = title.encode_utf16().count() as i64;
  let mut previous_end = 0i64;

  for (index, url) in urls.iter().enumerate() {
    if url.start < 0 || url.end < 0 {
      return Err(format!("'urls' field for note '{}' contains a negative range value.", item_id).into());
    }
    if url.start >= url.end {
      return Err(format!("'urls' field for note '{}' contains an empty or reversed range.", item_id).into());
    }
    if url.end > title_len_utf16 {
      return Err(format!("'urls' field for note '{}' contains a range past the note title.", item_id).into());
    }
    if url.url.trim().is_empty() {
      return Err(format!("'urls' field for note '{}' contains an empty URL.", item_id).into());
    }
    if index > 0 && url.start < previous_end {
      return Err(format!("'urls' field for note '{}' contains overlapping or unsorted ranges.", item_id).into());
    }
    previous_end = url.end;
  }

  Ok(())
}

fn note_urls_to_array(urls: &[NoteUrl]) -> Value {
  Value::Array(
    urls
      .iter()
      .map(|url| {
        let mut result = Map::new();
        result.insert(String::from("start"), Value::Number(url.start.into()));
        result.insert(String::from("end"), Value::Number(url.end.into()));
        result.insert(String::from("url"), Value::String(url.url.clone()));
        Value::Object(result)
      })
      .collect::<Vec<_>>(),
  )
}

fn note_urls_from_legacy_url(title: &str, url: &str) -> Vec<NoteUrl> {
  if title.is_empty() || url.trim().is_empty() {
    return vec![];
  }
  vec![NoteUrl { start: 0, end: title.encode_utf16().count() as i64, url: url.to_owned() }]
}

pub fn note_favicon_url(item: &Item) -> Option<&str> {
  if item.item_type != ItemType::Note {
    return None;
  }
  item
    .urls
    .as_ref()
    .and_then(|urls| urls.first())
    .filter(|url| url.start == 0 && !url.url.trim().is_empty())
    .map(|url| url.url.as_str())
}

fn validate_datetime_range(
  item_type: ItemType,
  datetime: i64,
  end_datetime: Option<i64>,
  item_id: &str,
) -> InfuResult<()> {
  if let Some(end_datetime) = end_datetime {
    if item_type == ItemType::Link {
      return Err(
        format!("Link item '{}' cannot have endDateTime set; the range belongs to its linked-to item.", item_id).into(),
      );
    }
    if end_datetime <= datetime {
      return Err(
        format!(
          "Item '{}' has endDateTime '{}', which must be later than dateTime '{}'.",
          item_id, end_datetime, datetime
        )
        .into(),
      );
    }
  }
  Ok(())
}

fn validate_object_version(item_type: ItemType, previous: Option<u32>, version: u32) -> InfuResult<()> {
  if item_type != ItemType::Search {
    return Err("Only a query can have an objectVersionId.".into());
  }
  if version <= previous.unwrap_or(0) {
    return Err("objectVersionId must be positive and increase on replacement.".into());
  }
  Ok(())
}

fn read_object_version(item_type: ItemType, previous: Option<u32>, value: &Value) -> InfuResult<u32> {
  let version = u32::deserialize(value).map_err(|_| "objectVersionId must be a positive 32-bit integer.")?;
  validate_object_version(item_type, previous, version)?;
  Ok(version)
}

impl WebApiJsonSerializable<Item> for Item {
  fn to_api_json(&self) -> InfuResult<Map<String, Value>> {
    let mut result = to_json(self)?;
    // Clients receive computed staleness. Only the owner's work dialog
    // needs to know why a migrated answer was invalidated.
    if self.work.is_some() {
      result.remove(work::WORK_SOURCES_CHANGED_FIELD);
    }
    Ok(result)
  }

  fn from_api_json(map: &Map<String, Value>) -> InfuResult<Item> {
    if map.contains_key(OBJECT_VERSION_ID_FIELD) {
      return Err("Only the server may set objectVersionId.".into());
    }
    if map.contains_key(work::WORK_EXECUTION_FIELD) {
      return Err("Only the server may set work execution access.".into());
    }
    let item = from_json(map)?;
    if let Some(work) = &item.work {
      work.validate_definition()?;
    }
    Ok(item)
  }
}

impl JsonLogSerializable<Item> for Item {
  fn value_type_identifier() -> &'static str {
    "item"
  }

  fn get_id(&self) -> &Uid {
    &self.id
  }

  fn to_json(&self) -> InfuResult<serde_json::Map<String, serde_json::Value>> {
    let mut result = to_json(self)?;
    if let Some(version) = self.object_version_id {
      validate_object_version(self.item_type, None, version)?;
      result.insert(OBJECT_VERSION_ID_FIELD.to_owned(), version.into());
    }
    if let Some(execution) = &self.work_execution {
      result.insert(work::WORK_EXECUTION_FIELD.to_owned(), serde_json::to_value(execution)?);
    }
    result.insert(String::from("__recordType"), Value::String(String::from("entry")));
    Ok(result)
  }

  fn from_json(map: &serde_json::Map<String, serde_json::Value>) -> InfuResult<Item> {
    // Chat used to omit the title on unnamed work items. Repair only full log
    // records on replay, so later title updates still win and API validation stays strict.
    if !map.contains_key("title") && map.get("itemType").and_then(Value::as_str) == Some(ItemType::Work.as_str()) {
      let mut entry = map.clone();
      entry.insert("title".to_owned(), Value::String(String::new()));
      return from_json(&entry);
    }
    from_json(map)
  }

  fn create_json_update(old: &Item, new: &Item) -> InfuResult<serde_json::Map<String, serde_json::Value>> {
    fn nan_err(field_name: &str, item_id: &str) -> String {
      format!(
        "Could not serialize the '{}' field of item '{}' to an update record because it is not a number.",
        field_name, item_id
      )
    }
    fn cannot_modify_err(field_name: &str, item_id: &str) -> InfuResult<()> {
      Err(format!("An attempt was made to create an item update that modifies the field '{}' of item '{}', but this is not allowed.", field_name, item_id).into())
    }

    if old.id != new.id {
      return Err("An attempt was made to create an item update from instances with non-matching ids.".into());
    }
    if old.owner_id != new.owner_id {
      return Err("An attempt was made to create an item update from instances with non-matching owner_ids.".into());
    }
    if old.item_type != new.item_type {
      cannot_modify_err("itemType", &old.id)?;
    }
    if old.saved_page_settings != new.saved_page_settings {
      cannot_modify_err("savedPageSettings", &old.id)?;
    }
    if old.saved_table_settings != new.saved_table_settings {
      cannot_modify_err("savedTableSettings", &old.id)?;
    }
    new.validate_fields()?;
    validate_datetime_range(new.item_type, new.datetime, new.end_datetime, &new.id)?;

    let mut result = Map::new();
    result.insert(String::from("__recordType"), Value::String(String::from("update")));
    result.insert(String::from("id"), Value::String(new.id.clone()));
    if old.object_version_id != new.object_version_id {
      let version = new.object_version_id.ok_or("Cannot clear a published objectVersionId.")?;
      validate_object_version(new.item_type, old.object_version_id, version)?;
      result.insert(OBJECT_VERSION_ID_FIELD.to_owned(), version.into());
    }

    if old.parent_id.is_none() && new.parent_id.is_some() {
      return Err(format!("An attempt was made to create an item update that adds the field '{}' (value '{}') to item '{}', but this is not allowed.", "parentId", new.parent_id.as_ref().unwrap(), old.id).into());
    }
    if old.parent_id.is_some() && new.parent_id.is_none() {
      return Err(format!("An attempt was made to create an item update that removes the field '{}' (value '{}') from item '{}', but this is not allowed.", "parentId", old.parent_id.as_ref().unwrap(), old.id).into());
    }

    if let Some(parent_id) = &new.parent_id {
      if old.parent_id.as_ref().unwrap() != parent_id {
        result.insert(String::from("parentId"), Value::String(String::from(parent_id)));
      }
    }

    if old.relationship_to_parent != new.relationship_to_parent {
      result
        .insert(String::from("relationshipToParent"), Value::String(String::from(new.relationship_to_parent.as_str())));
    }
    if old.field != new.field {
      result.insert("field".to_owned(), new.field.clone().map_or(Value::Null, Value::String));
    }
    match (&old.group_id, &new.group_id) {
      (Some(_), None) => {
        result.insert(String::from("groupId"), Value::Null);
      }
      (old_group_id, Some(new_group_id)) if old_group_id.as_ref() != Some(new_group_id) => {
        result.insert(String::from("groupId"), Value::String(new_group_id.clone()));
      }
      _ => {}
    }
    if old.pinned_to != new.pinned_to {
      result.insert(
        String::from("pinnedTo"),
        new.pinned_to.map(|p| Value::String(p.as_str().to_owned())).unwrap_or(Value::Null),
      );
    }
    if old.creation_date != new.creation_date {
      cannot_modify_err("creationDate", &old.id)?;
    }
    if old.last_modified_date != new.last_modified_date {
      result.insert(String::from("lastModifiedDate"), Value::Number(new.last_modified_date.into()));
    }
    if old.datetime != new.datetime {
      result.insert(String::from("dateTime"), Value::Number(new.datetime.into()));
    }
    match (old.end_datetime, new.end_datetime) {
      (Some(_), None) => {
        result.insert(String::from("endDateTime"), Value::Null);
      }
      (old_end_datetime, Some(new_end_datetime)) if old_end_datetime != Some(new_end_datetime) => {
        result.insert(String::from("endDateTime"), Value::Number(new_end_datetime.into()));
      }
      _ => {}
    }
    if old.ordering != new.ordering {
      result.insert(
        String::from("ordering"),
        Value::Array(new.ordering.iter().map(|v| Value::Number((*v).into())).collect::<Vec<_>>()),
      );
    }

    // container
    if let Some(new_order_children_by) = &new.order_children_by {
      if match &old.order_children_by {
        Some(o) => o != new_order_children_by,
        None => true,
      } {
        if !is_container_item_type(old.item_type) {
          cannot_modify_err("orderChildrenBy", &old.id)?;
        }
        result.insert(String::from("orderChildrenBy"), Value::String(new_order_children_by.clone()));
      }
    }

    // positionable
    if let Some(new_spatial_position_gr) = &new.spatial_position_gr {
      if match &old.spatial_position_gr {
        Some(o) => o.x != new_spatial_position_gr.x || o.y != new_spatial_position_gr.y,
        None => true,
      } {
        if !is_positionable_type(old.item_type) {
          cannot_modify_err("spatialPositionGr", &old.id)?;
        }
        result.insert(String::from("spatialPositionGr"), json::vector_to_object(&new_spatial_position_gr));
      }
    }

    // x-sizable
    if let Some(new_spatial_width_gr) = new.spatial_width_gr {
      if match old.spatial_width_gr {
        Some(o) => o != new_spatial_width_gr,
        None => true,
      } {
        if !is_x_sizeable_item_type(old.item_type) && !is_link_item(old) {
          cannot_modify_err("spatialWidthGr", &old.id)?;
        }
        result.insert(String::from("spatialWidthGr"), Value::Number(new_spatial_width_gr.into()));
      }
    }

    // y-sizable
    if let Some(new_spatial_height_gr) = new.spatial_height_gr {
      if match old.spatial_height_gr {
        Some(o) => o != new_spatial_height_gr,
        None => true,
      } {
        if !is_y_sizeable_item_type(old.item_type) && !optional_height_item_type(old.item_type) && !is_link_item(old) {
          cannot_modify_err("spatialHeightGr", &old.id)?;
        }
        result.insert(String::from("spatialHeightGr"), Value::Number(new_spatial_height_gr.into()));
      }
    }

    // titled
    if let Some(new_title) = &new.title {
      if match &old.title {
        Some(o) => o != new_title,
        None => true,
      } {
        if !is_titled_item_type(old.item_type) {
          cannot_modify_err("title", &old.id)?;
        }
        result.insert(String::from("title"), Value::String(new_title.clone()));
      }
    }

    // data
    // Like the data file, all these fields are immutable.
    if let Some(new_original_creation_date) = new.original_creation_date {
      if match old.original_creation_date {
        Some(o) => o != new_original_creation_date,
        None => true,
      } {
        cannot_modify_err("originalCreationDate", &old.id)?;
      }
    }
    if let Some(new_mime_type) = &new.mime_type {
      if match &old.mime_type {
        Some(o) => o != new_mime_type,
        None => true,
      } {
        cannot_modify_err("mimeType", &old.id)?;
      }
    }
    if let Some(new_file_size_bytes) = &new.file_size_bytes {
      if match &old.file_size_bytes {
        Some(o) => o != new_file_size_bytes,
        None => true,
      } {
        cannot_modify_err("fileSizeBytes", &old.id)?;
      }
    }

    // text document view
    if let Some(new_document_width_bl) = new.document_width_bl {
      if match old.document_width_bl {
        Some(o) => o != new_document_width_bl,
        None => true,
      } {
        if old.item_type != ItemType::Text {
          cannot_modify_err("documentWidthBl", &old.id)?;
        }
        result.insert(String::from("documentWidthBl"), Value::Number(new_document_width_bl.into()));
      }
    }
    if let Some(new_document_show_title) = new.document_show_title {
      if match old.document_show_title {
        Some(o) => o != new_document_show_title,
        None => true,
      } {
        if old.item_type != ItemType::Text {
          cannot_modify_err("documentShowTitle", &old.id)?;
        }
        result.insert(String::from("documentShowTitle"), Value::Bool(new_document_show_title));
      }
    }

    // tabular
    if let Some(new_table_columns) = &new.table_columns {
      if match &old.table_columns {
        Some(o) => o != new_table_columns,
        None => true,
      } {
        if !is_tabular_item_type(old.item_type) {
          cannot_modify_err("tableColumns", &old.id)?;
        }
        result.insert(String::from("tableColumns"), json::table_columns_to_array(&new_table_columns));
      }
    }
    if let Some(new_number_of_visible_columns) = new.number_of_visible_columns {
      if match old.number_of_visible_columns {
        Some(o) => o != new_number_of_visible_columns,
        None => true,
      } {
        if !is_tabular_item_type(old.item_type) {
          cannot_modify_err("numberOfVisibleColumns", &old.id)?;
        }
        result.insert(String::from("numberOfVisibleColumns"), Value::Number(new_number_of_visible_columns.into()));
      }
    }

    // flags
    if let Some(new_flags) = new.flags {
      if match old.flags {
        Some(o) => o != new_flags,
        None => true,
      } {
        if !is_flags_item_type(old.item_type) {
          cannot_modify_err("flags", &old.id)?;
        }
        result.insert(String::from("flags"), Value::Number(new_flags.into()));
      }
    }

    // permission flags
    if let Some(new_permission_flags) = new.permission_flags {
      if match old.permission_flags {
        Some(o) => o != new_permission_flags,
        None => true,
      } {
        if !is_permission_flags_item_type(old.item_type) {
          cannot_modify_err("permissionFlags", &old.id)?;
        }
        result.insert(String::from("permissionFlags"), Value::Number(new_permission_flags.into()));
      }
    }

    // colorable
    if let Some(new_background_color_index) = new.background_color_index {
      if match old.background_color_index {
        Some(o) => o != new_background_color_index,
        None => true,
      } {
        if !is_colorable_item_type(old.item_type) {
          cannot_modify_err("backgroundColorIndex", &old.id)?;
        }
        result.insert(String::from("backgroundColorIndex"), Value::Number(new_background_color_index.into()));
      }
    }

    // aspect
    if let Some(new_natural_aspect) = new.natural_aspect {
      if match old.natural_aspect {
        Some(o) => o != new_natural_aspect,
        None => true,
      } {
        if !is_aspect_item_type(old.item_type) {
          cannot_modify_err("naturalAspect", &old.id)?;
        }
        result.insert(
          String::from("naturalAspect"),
          Value::Number(Number::from_f64(new_natural_aspect).ok_or(nan_err("naturalAspect", &old.id))?),
        );
      }
    }

    // page
    if let Some(new_inner_spatial_width_gr) = new.inner_spatial_width_gr {
      if match old.inner_spatial_width_gr {
        Some(o) => o != new_inner_spatial_width_gr,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("innerSpatialWidthGr", &old.id)?;
        }
        result.insert(String::from("innerSpatialWidthGr"), Value::Number(new_inner_spatial_width_gr.into()));
      }
    }
    if let Some(new_list_width_gr) = new.list_width_gr {
      if old.list_width_gr != Some(new_list_width_gr) {
        if old.item_type != ItemType::Page {
          cannot_modify_err("listWidthGr", &old.id)?;
        }
        result.insert(String::from("listWidthGr"), Value::Number(new_list_width_gr.into()));
      }
    }
    if let Some(new_arrange_algorithm) = &new.arrange_algorithm {
      if match &old.arrange_algorithm {
        Some(o) => o != new_arrange_algorithm,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("arrangeAlgorithm", &old.id)?;
        }
        result.insert(String::from("arrangeAlgorithm"), Value::String(String::from(new_arrange_algorithm.as_str())));
      }
    }
    if let Some(new_default_popup_position_gr) = &new.default_popup_position_gr {
      if match &old.default_popup_position_gr {
        Some(o) => o != new_default_popup_position_gr,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("defaultPopupPositionGr", &old.id)?;
        }
        result.insert(String::from("defaultPopupPositionGr"), json::vector_to_object(&new_default_popup_position_gr));
      }
    }
    if let Some(new_default_popup_width_gr) = new.default_popup_width_gr {
      if match old.default_popup_width_gr {
        Some(o) => o != new_default_popup_width_gr,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("defaultPopupWidthGr", &old.id)?;
        }
        result.insert(String::from("defaultPopupWidthGr"), Value::Number(new_default_popup_width_gr.into()));
      }
    }
    match (&old.popup_position_gr, &new.popup_position_gr) {
      (Some(_), None) => {
        if !is_popup_positionable_item_type(old.item_type) {
          cannot_modify_err("popupPositionGr", &old.id)?;
        }
        result.insert(String::from("popupPositionGr"), Value::Null);
      }
      (o, n @ Some(_)) if o != n => {
        if !is_popup_positionable_item_type(old.item_type) {
          cannot_modify_err("popupPositionGr", &old.id)?;
        }
        result.insert(String::from("popupPositionGr"), json::vector_to_object(n.as_ref().unwrap()));
      }
      _ => {}
    }
    match (old.popup_width_gr, new.popup_width_gr) {
      (Some(_), None) => {
        if !is_popup_positionable_item_type(old.item_type) {
          cannot_modify_err("popupWidthGr", &old.id)?;
        }
        result.insert(String::from("popupWidthGr"), Value::Null);
      }
      (o, n @ Some(_)) if o != n => {
        if !is_popup_positionable_item_type(old.item_type) {
          cannot_modify_err("popupWidthGr", &old.id)?;
        }
        result.insert(String::from("popupWidthGr"), Value::Number(n.unwrap().into()));
      }
      _ => {}
    }
    if let Some(new_default_cell_popup_position_norm) = &new.default_cell_popup_position_norm {
      if match &old.default_cell_popup_position_norm {
        Some(o) => o != new_default_cell_popup_position_norm,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("defaultCellPopupPositionNorm", &old.id)?;
        }
        result.insert(
          String::from("defaultCellPopupPositionNorm"),
          json::float_vector_to_object(&new_default_cell_popup_position_norm),
        );
      }
    }
    if let Some(new_default_cell_popup_width_norm) = new.default_cell_popup_width_norm {
      if match old.default_cell_popup_width_norm {
        Some(o) => o != new_default_cell_popup_width_norm,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("defaultCellPopupWidthNorm", &old.id)?;
        }
        result.insert(
          String::from("defaultCellPopupWidthNorm"),
          Value::Number(
            Number::from_f64(new_default_cell_popup_width_norm).ok_or(nan_err("defaultCellPopupWidthNorm", &old.id))?,
          ),
        );
      }
    }
    match (&old.cell_popup_position_norm, &new.cell_popup_position_norm) {
      (Some(_), None) => {
        if !is_popup_positionable_item_type(old.item_type) {
          cannot_modify_err("cellPopupPositionNorm", &old.id)?;
        }
        result.insert(String::from("cellPopupPositionNorm"), Value::Null);
      }
      (o, n @ Some(_)) if o != n => {
        if !is_popup_positionable_item_type(old.item_type) {
          cannot_modify_err("cellPopupPositionNorm", &old.id)?;
        }
        result.insert(String::from("cellPopupPositionNorm"), json::float_vector_to_object(n.as_ref().unwrap()));
      }
      _ => {}
    }
    match (old.cell_popup_width_norm, new.cell_popup_width_norm) {
      (Some(_), None) => {
        if !is_popup_positionable_item_type(old.item_type) {
          cannot_modify_err("cellPopupWidthNorm", &old.id)?;
        }
        result.insert(String::from("cellPopupWidthNorm"), Value::Null);
      }
      (o, n @ Some(_)) if o != n => {
        if !is_popup_positionable_item_type(old.item_type) {
          cannot_modify_err("cellPopupWidthNorm", &old.id)?;
        }
        result.insert(
          String::from("cellPopupWidthNorm"),
          Value::Number(Number::from_f64(n.unwrap()).ok_or(nan_err("cellPopupWidthNorm", &old.id))?),
        );
      }
      _ => {}
    }
    if let Some(grid_number_of_columns) = new.grid_number_of_columns {
      if match old.grid_number_of_columns {
        Some(o) => o != grid_number_of_columns,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("gridNumberOfColumns", &old.id)?;
        }
        result.insert(String::from("gridNumberOfColumns"), Value::Number(grid_number_of_columns.into()));
      }
    }
    if let Some(new_grid_cell_aspect) = new.grid_cell_aspect {
      if match old.grid_cell_aspect {
        Some(o) => o != new_grid_cell_aspect,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("gridCellAspect", &old.id)?;
        }
        result.insert(
          String::from("gridCellAspect"),
          Value::Number(Number::from_f64(new_grid_cell_aspect).ok_or(nan_err("gridCellAspect", &old.id))?),
        );
      }
    }
    if let Some(doc_width_bl) = new.doc_width_bl {
      if match old.doc_width_bl {
        Some(o) => o != doc_width_bl,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("docWidthBl", &old.id)?;
        }
        result.insert(String::from("docWidthBl"), Value::Number(doc_width_bl.into()));
      }
    }
    if let Some(new_justified_row_aspect) = new.justified_row_aspect {
      if match old.justified_row_aspect {
        Some(o) => o != new_justified_row_aspect,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("justifiedRowAspect", &old.id)?;
        }
        result.insert(
          String::from("justifiedRowAspect"),
          Value::Number(Number::from_f64(new_justified_row_aspect).ok_or(nan_err("justifiedRowAspect", &old.id))?),
        );
      }
    }
    if let Some(new_calendar_day_row_height_bl) = new.calendar_day_row_height_bl {
      if match old.calendar_day_row_height_bl {
        Some(o) => o != new_calendar_day_row_height_bl,
        None => true,
      } {
        if old.item_type != ItemType::Page {
          cannot_modify_err("calendarDayRowHeightBl", &old.id)?;
        }
        result.insert(
          String::from("calendarDayRowHeightBl"),
          Value::Number(
            Number::from_f64(new_calendar_day_row_height_bl).ok_or(nan_err("calendarDayRowHeightBl", &old.id))?,
          ),
        );
      }
    }

    // note
    if let Some(new_urls) = &new.urls {
      if match &old.urls {
        Some(o) => o != new_urls,
        None => true,
      } {
        if old.item_type != ItemType::Note {
          cannot_modify_err("urls", &old.id)?;
        }
        validate_note_urls(new_urls, new.title.as_deref().unwrap_or(""), &old.id)?;
        result.insert(String::from("urls"), note_urls_to_array(new_urls));
      }
    }
    match (&old.emoji, &new.emoji) {
      (Some(_), None) => {
        if old.item_type != ItemType::Note
          && old.item_type != ItemType::File
          && old.item_type != ItemType::Text
          && old.item_type != ItemType::Password
        {
          cannot_modify_err("emoji", &old.id)?;
        }
        result.insert(String::from("emoji"), Value::Null);
      }
      (o, n @ Some(_)) if o != n => {
        if old.item_type != ItemType::Note
          && old.item_type != ItemType::File
          && old.item_type != ItemType::Text
          && old.item_type != ItemType::Password
        {
          cannot_modify_err("emoji", &old.id)?;
        }
        result.insert(String::from("emoji"), Value::String(n.as_ref().unwrap().clone()));
      }
      _ => {}
    }
    match (&old.icon_mode, &new.icon_mode) {
      (Some(_), None) => {
        if !is_icon_item_type(old.item_type) {
          cannot_modify_err("iconMode", &old.id)?;
        }
        result.insert(String::from("iconMode"), Value::Null);
      }
      (o, n @ Some(_)) if o != n => {
        if !is_icon_item_type(old.item_type) {
          cannot_modify_err("iconMode", &old.id)?;
        }
        let icon_mode = validate_item_icon_mode(old.item_type, *n.as_ref().unwrap(), &old.id)?;
        result.insert(String::from("iconMode"), Value::String(icon_mode.as_str().to_owned()));
      }
      _ => {}
    }
    if let Some(new_inline_marks) = &new.inline_marks {
      if match &old.inline_marks {
        Some(o) => o != new_inline_marks,
        None => true,
      } {
        if old.item_type != ItemType::Note {
          cannot_modify_err("inlineMarks", &old.id)?;
        }
        validate_note_inline_marks(new_inline_marks, new.title.as_deref().unwrap_or(""), &old.id)?;
        result.insert(String::from("inlineMarks"), note_inline_marks_to_array(new_inline_marks));
      }
    }

    // file

    // password
    if let Some(new_text) = &new.text {
      if match &old.text {
        Some(o) => o != new_text,
        None => true,
      } {
        if old.item_type != ItemType::Password {
          cannot_modify_err("text", &old.id)?;
        }
        result.insert(String::from("text"), Value::String(new_text.clone()));
      }
    }

    // table

    // image
    if let Some(new_image_size_px) = &new.image_size_px {
      if match &old.image_size_px {
        Some(o) => o != new_image_size_px,
        None => true,
      } {
        if old.item_type != ItemType::Image {
          cannot_modify_err("imageSizePx", &old.id)?;
        }
        result.insert(String::from("imageSizePx"), json::dimensions_to_object(&new_image_size_px));
      }
    }
    if let Some(new_thumbnail) = &new.thumbnail {
      if match &old.thumbnail {
        Some(o) => o != new_thumbnail,
        None => true,
      } {
        if old.item_type != ItemType::Image {
          cannot_modify_err("thumbnail", &old.id)?;
        }
        result.insert(String::from("thumbnail"), Value::String(new_thumbnail.clone()));
      }
    }

    // rating
    if let Some(new_rating) = new.rating {
      if match old.rating {
        Some(o) => o != new_rating,
        None => true,
      } {
        if old.item_type != ItemType::Rating {
          cannot_modify_err("rating", &old.id)?;
        }
        result.insert(String::from("rating"), Value::Number(new_rating.into()));
      }
    }
    if let Some(new_rating_type) = &new.rating_type {
      if match &old.rating_type {
        Some(o) => o != new_rating_type,
        None => true,
      } {
        if old.item_type != ItemType::Rating {
          cannot_modify_err("ratingType", &old.id)?;
        }
        result.insert(String::from("ratingType"), Value::String(String::from(new_rating_type.as_str())));
      }
    }

    // divider
    if let Some(new_divider_direction) = &new.divider_direction {
      if match &old.divider_direction {
        Some(o) => o != new_divider_direction,
        None => true,
      } {
        if old.item_type != ItemType::Divider {
          cannot_modify_err("dividerDirection", &old.id)?;
        }
        result.insert(String::from("dividerDirection"), Value::String(String::from(new_divider_direction.as_str())));
      }
    }

    // link
    if let Some(new_link_to) = &new.link_to {
      if match &old.link_to {
        Some(o) => o != new_link_to,
        None => true,
      } {
        if old.item_type != ItemType::Link {
          cannot_modify_err("linkTo", &old.id)?;
        }
        result.insert(String::from("linkTo"), Value::String(String::from(new_link_to)));
      }
    }
    // composite

    // work
    work::insert_work_fields_update(&old.work, &new.work, &mut result)?;
    if old.work_execution != new.work_execution {
      result.insert(work::WORK_EXECUTION_FIELD.to_owned(), serde_json::to_value(&new.work_execution)?);
    }
    Ok(result)
  }

  fn apply_json_update(&mut self, map: &serde_json::Map<String, serde_json::Value>) -> InfuResult<()> {
    fn cannot_update_err(field_name: &str, item_id: &str) -> InfuResult<()> {
      Err(
        format!(
          "An attempt was made to apply an update to the '{}' field of item '{}', but this is not allowed.",
          field_name, item_id
        )
        .into(),
      )
    }
    fn not_applicable_err(field_name: &str, item_type: ItemType, item_id: &str) -> InfuResult<()> {
      Err(
        format!(
          "'{}' field is not valid for item type '{}' - cannot update item '{}'.",
          field_name, item_type, item_id
        )
        .into(),
      )
    }

    json::validate_map_fields(map, &ALL_JSON_FIELDS)?;

    if let Some(value) = map.get(OBJECT_VERSION_ID_FIELD) {
      self.object_version_id = Some(read_object_version(self.item_type, self.object_version_id, value)?);
    }
    if json::get_string_field(map, "itemType")?.is_some() {
      cannot_update_err("itemType", &self.id)?;
    }
    if map.contains_key("savedPageSettings") {
      cannot_update_err("savedPageSettings", &self.id)?;
    }
    if map.contains_key("savedTableSettings") {
      cannot_update_err("savedTableSettings", &self.id)?;
    }
    if json::get_string_field(map, "ownerId")?.is_some() {
      cannot_update_err("ownerId", &self.id)?;
    }

    let parent_id_maybe = json::get_string_field(map, "parentId")?;
    if let Some(parent_id) = &parent_id_maybe {
      if !is_uid(&parent_id) {
        return Err(
          format!(
            "An attempt was made to apply an update with invalid parent_id '{}' to item '{}'.",
            parent_id, &self.id
          )
          .into(),
        );
      }
    }
    if self.parent_id.is_none() && parent_id_maybe.is_some() {
      return Err(format!("An attempt was made to apply an update to item '{}' that sets the 'parentId' field, where this was not previously set, but this is not allowed.", self.id).into());
    }
    let map_value_is_null = match map.get("parentId") {
      Some(v) => v.is_null(),
      None => false,
    }; // get_string_field doesn't differentiate between null and unset.
    if self.parent_id.is_some() && map_value_is_null {
      return Err(format!("An attempt was made to apply an update to item '{}' that unsets the 'parentId' field where this was previously set, but this is not allowed.", self.id).into());
    }
    if parent_id_maybe.is_some() {
      self.parent_id = parent_id_maybe;
    }

    if let Some(u) = json::get_string_field(map, "relationshipToParent")? {
      self.relationship_to_parent = RelationshipToParent::from_str(&u)?;
    }
    if map.contains_key("field") {
      self.field = json::get_field_name(map)?;
    }
    if map.contains_key("groupId") {
      let group_id_maybe = json::get_string_field(map, "groupId")?;
      if let Some(group_id) = &group_id_maybe {
        if !is_uid(group_id) {
          return Err(
            format!(
              "An attempt was made to apply an update with invalid groupId '{}' to item '{}'.",
              group_id, &self.id
            )
            .into(),
          );
        }
      }
      self.group_id = group_id_maybe;
    }
    if self.group_id.is_some() && self.relationship_to_parent != RelationshipToParent::Child {
      return Err(format!("Item '{}' has groupId set, but its relationshipToParent is not 'child'.", self.id).into());
    }
    if map.contains_key("pinnedTo") {
      self.pinned_to = json::get_string_field(map, "pinnedTo")?.map(|s| PinnedTo::from_str(&s)).transpose()?;
    }
    if self.pinned_to.is_some() && self.relationship_to_parent != RelationshipToParent::Child {
      return Err(format!("Item '{}' has pinnedTo set, but its relationshipToParent is not 'child'.", self.id).into());
    }
    if json::get_integer_field(map, "creationDate")?.is_some() {
      cannot_update_err("creationDate", &self.id)?;
    }
    if let Some(u) = json::get_integer_field(map, "lastModifiedDate")? {
      self.last_modified_date = u;
    }
    let updated_datetime = json::get_integer_field(map, "dateTime")?.unwrap_or(self.datetime);
    let updated_end_datetime =
      if map.contains_key("endDateTime") { json::get_integer_field(map, "endDateTime")? } else { self.end_datetime };
    validate_datetime_range(self.item_type, updated_datetime, updated_end_datetime, &self.id)?;
    self.datetime = updated_datetime;
    self.end_datetime = updated_end_datetime;
    if map.contains_key("ordering") {
      self.ordering = map
        .get("ordering")
        .unwrap()
        .as_array()
        .ok_or(format!("'ordering' field for item '{}' is not an array.", self.id))?
        .iter()
        .map(|v| match v.as_i64() {
          Some(v) => {
            if v >= 0 && v <= 255 {
              Some(v as u8)
            } else {
              None
            }
          }
          None => None,
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(format!(
          "One or more element of the 'ordering' field in an update for item '{}' was invalid.",
          &self.id
        ))?;
    }

    // container
    if let Some(u) = json::get_string_field(map, "orderChildrenBy")? {
      if !is_container_item_type(self.item_type) {
        not_applicable_err("orderChildrenBy", self.item_type, &self.id)?;
      }
      self.order_children_by = Some(u);
    }

    // positionable
    if let Some(u) = json::get_vector_field(map, "spatialPositionGr")? {
      if !is_positionable_type(self.item_type) {
        not_applicable_err("spatialPositionGr", self.item_type, &self.id)?;
      }
      self.spatial_position_gr = Some(u);
    }

    // x-sizable
    if let Some(v) = json::get_integer_field(map, "spatialWidthGr")? {
      if !is_x_sizeable_item_type(self.item_type) && !is_link_item(self) {
        not_applicable_err("spatialWidthGr", self.item_type, &self.id)?;
      }
      self.spatial_width_gr = Some(v);
    }

    // y-sizable
    if let Some(v) = json::get_integer_field(map, "spatialHeightGr")? {
      if !is_y_sizeable_item_type(self.item_type) && !optional_height_item_type(self.item_type) && !is_link_item(self) {
        not_applicable_err("spatialHeightGr", self.item_type, &self.id)?;
      }
      self.spatial_height_gr = Some(v);
    }

    // titled
    if let Some(v) = json::get_string_field(map, "title")? {
      if !is_titled_item_type(self.item_type) {
        not_applicable_err("title", self.item_type, &self.id)?;
      }
      self.title = Some(v);
    }

    // flags
    if let Some(v) = json::get_integer_field(map, "flags")? {
      if !is_flags_item_type(self.item_type) {
        not_applicable_err("flags", self.item_type, &self.id)?;
      }
      self.flags = Some(v);
    }

    // permission flags
    if let Some(v) = json::get_integer_field(map, "permissionFlags")? {
      if !is_permission_flags_item_type(self.item_type) {
        not_applicable_err("permissionFlags", self.item_type, &self.id)?;
      }
      self.permission_flags = Some(v);
    }

    // data
    // Like the data file, all these fields are immutable.
    if json::get_integer_field(map, "originalCreationDate")?.is_some() {
      cannot_update_err("originalCreationDate", &self.id)?;
    }
    if json::get_string_field(map, "mimeType")?.is_some() {
      cannot_update_err("mimeType", &self.id)?;
    }
    if json::get_integer_field(map, "fileSizeBytes")?.is_some() {
      cannot_update_err("fileSizeBytes", &self.id)?;
    }

    // text document view
    if let Some(v) = json::get_integer_field(map, "documentWidthBl")? {
      if self.item_type != ItemType::Text {
        not_applicable_err("documentWidthBl", self.item_type, &self.id)?;
      }
      self.document_width_bl = Some(v);
    }
    if let Some(v) = get_bool_field(map, "documentShowTitle")? {
      if self.item_type != ItemType::Text {
        not_applicable_err("documentShowTitle", self.item_type, &self.id)?;
      }
      self.document_show_title = Some(v);
    }

    // tabular
    if let Some(v) = json::get_table_columns_field(map, "tableColumns")? {
      if !is_tabular_item_type(self.item_type) {
        not_applicable_err("tableColumns", self.item_type, &self.id)?;
      }
      self.table_columns = Some(v);
    }
    if let Some(v) = json::get_integer_field(map, "numberOfVisibleColumns")? {
      if !is_tabular_item_type(self.item_type) {
        not_applicable_err("numberOfVisibleColumns", self.item_type, &self.id)?;
      }
      self.number_of_visible_columns = Some(v);
    }

    // colorable
    if let Some(v) = json::get_integer_field(map, "backgroundColorIndex")? {
      if !is_colorable_item_type(self.item_type) {
        not_applicable_err("backgroundColorIndex", self.item_type, &self.id)?;
      }
      self.background_color_index = Some(v);
    }

    // aspect
    if let Some(v) = json::get_float_field(map, "naturalAspect")? {
      if !is_aspect_item_type(self.item_type) {
        not_applicable_err("naturalAspect", self.item_type, &self.id)?;
      }
      self.natural_aspect = Some(v);
    }

    // page
    if let Some(v) = json::get_integer_field(map, "innerSpatialWidthGr")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("innerSpatialWidthGr", self.item_type, &self.id)?;
      }
      self.inner_spatial_width_gr = Some(v);
    }
    if let Some(v) = json::get_integer_field(map, "listWidthGr")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("listWidthGr", self.item_type, &self.id)?;
      }
      self.list_width_gr = Some(v);
    }
    if let Some(v) = json::get_string_field(map, "arrangeAlgorithm")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("arrangeAlgorithm", self.item_type, &self.id)?;
      }
      self.arrange_algorithm = Some(ArrangeAlgorithm::from_str(&v)?);
    }
    if let Some(v) = json::get_vector_field(map, "defaultPopupPositionGr")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("defaultPopupPositionGr", self.item_type, &self.id)?;
      }
      self.default_popup_position_gr = Some(v);
    }
    if let Some(v) = json::get_integer_field(map, "defaultPopupWidthGr")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("defaultPopupWidthGr", self.item_type, &self.id)?;
      }
      self.default_popup_width_gr = Some(v);
    }
    if let Some(raw) = map.get("popupPositionGr") {
      if !is_popup_positionable_item_type(self.item_type) {
        not_applicable_err("popupPositionGr", self.item_type, &self.id)?;
      }
      if raw.is_null() {
        self.popup_position_gr = None;
      } else {
        let v = json::get_vector_field(map, "popupPositionGr")?;
        self.popup_position_gr = v;
      }
    }
    if let Some(raw) = map.get("popupWidthGr") {
      if !is_popup_positionable_item_type(self.item_type) {
        not_applicable_err("popupWidthGr", self.item_type, &self.id)?;
      }
      if raw.is_null() {
        self.popup_width_gr = None;
      } else {
        let v = json::get_integer_field(map, "popupWidthGr")?;
        self.popup_width_gr = v;
      }
    }
    if let Some(v) = json::get_float_vector_field(map, "defaultCellPopupPositionNorm")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("defaultCellPopupPositionNorm", self.item_type, &self.id)?;
      }
      self.default_cell_popup_position_norm = Some(v);
    }
    if let Some(v) = json::get_float_field(map, "defaultCellPopupWidthNorm")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("defaultCellPopupWidthNorm", self.item_type, &self.id)?;
      }
      self.default_cell_popup_width_norm = Some(v);
    }
    if let Some(raw) = map.get("cellPopupPositionNorm") {
      if !is_popup_positionable_item_type(self.item_type) {
        not_applicable_err("cellPopupPositionNorm", self.item_type, &self.id)?;
      }
      if raw.is_null() {
        self.cell_popup_position_norm = None;
      } else {
        let v = json::get_float_vector_field(map, "cellPopupPositionNorm")?;
        self.cell_popup_position_norm = v;
      }
    }
    if let Some(raw) = map.get("cellPopupWidthNorm") {
      if !is_popup_positionable_item_type(self.item_type) {
        not_applicable_err("cellPopupWidthNorm", self.item_type, &self.id)?;
      }
      if raw.is_null() {
        self.cell_popup_width_norm = None;
      } else {
        let v = json::get_float_field(map, "cellPopupWidthNorm")?;
        self.cell_popup_width_norm = v;
      }
    }
    if let Some(v) = json::get_integer_field(map, "gridNumberOfColumns")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("gridNumberOfColumns", self.item_type, &self.id)?;
      }
      self.grid_number_of_columns = Some(v);
    }
    if let Some(v) = json::get_float_field(map, "gridCellAspect")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("gridCellAspect", self.item_type, &self.id)?;
      }
      self.grid_cell_aspect = Some(v);
    }
    if let Some(v) = json::get_integer_field(map, "docWidthBl")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("docWidthBl", self.item_type, &self.id)?;
      }
      self.doc_width_bl = Some(v);
    }
    if let Some(v) = json::get_float_field(map, "justifiedRowAspect")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("justifiedRowAspect", self.item_type, &self.id)?;
      }
      self.justified_row_aspect = Some(v);
    }
    if let Some(v) = json::get_float_field(map, "calendarDayRowHeightBl")? {
      if self.item_type != ItemType::Page {
        not_applicable_err("calendarDayRowHeightBl", self.item_type, &self.id)?;
      }
      self.calendar_day_row_height_bl = Some(v);
    }

    // note
    if let Some(v) = json::get_string_field(map, "url")? {
      if self.item_type == ItemType::Note {
        self.urls = Some(note_urls_from_legacy_url(self.title.as_deref().unwrap_or(""), &v));
        self.url = None;
      } else {
        not_applicable_err("url", self.item_type, &self.id)?;
      }
    }
    if map.contains_key("urls") {
      if self.item_type != ItemType::Note {
        not_applicable_err("urls", self.item_type, &self.id)?;
      }
      let urls = get_note_urls_field(map, "urls")?.ok_or("'urls' field was missing after presence check.")?;
      validate_note_urls(&urls, self.title.as_deref().unwrap_or(""), &self.id)?;
      self.urls = Some(urls);
      self.url = None;
    }
    if map.contains_key("emoji") {
      if self.item_type != ItemType::Note
        && self.item_type != ItemType::File
        && self.item_type != ItemType::Text
        && self.item_type != ItemType::Password
      {
        not_applicable_err("emoji", self.item_type, &self.id)?;
      }
      self.emoji = json::get_string_field(map, "emoji")?;
    }
    if map.contains_key("iconMode") {
      if !is_icon_item_type(self.item_type) {
        not_applicable_err("iconMode", self.item_type, &self.id)?;
      }
      self.icon_mode = match json::get_string_field(map, "iconMode")? {
        Some(v) => Some(validate_item_icon_mode(self.item_type, ItemIconMode::from_str(&v)?, &self.id)?),
        None => None,
      };
    }
    if map.contains_key("inlineMarks") {
      if self.item_type != ItemType::Note {
        not_applicable_err("inlineMarks", self.item_type, &self.id)?;
      }
      let inline_marks = get_note_inline_marks_field(map, "inlineMarks")?
        .ok_or("'inlineMarks' field was missing after presence check.")?;
      validate_note_inline_marks(&inline_marks, self.title.as_deref().unwrap_or(""), &self.id)?;
      self.inline_marks = Some(inline_marks);
    }

    // file

    // password
    if let Some(v) = json::get_string_field(map, "text")? {
      if self.item_type == ItemType::Password {
        self.text = Some(v);
      } else {
        not_applicable_err("text", self.item_type, &self.id)?;
      }
    }

    // table

    // image
    if let Some(v) = json::get_dimensions_field(map, "imageSizePx")? {
      if self.item_type != ItemType::Image {
        not_applicable_err("imageSizePx", self.item_type, &self.id)?;
      }
      self.image_size_px = Some(v);
    }
    if let Some(v) = json::get_string_field(map, "thumbnail")? {
      if self.item_type == ItemType::Image {
        self.thumbnail = Some(v);
      } else {
        not_applicable_err("thumbnail", self.item_type, &self.id)?;
      }
    }

    // rating
    if let Some(v) = json::get_integer_field(map, "rating")? {
      if self.item_type != ItemType::Rating {
        not_applicable_err("rating", self.item_type, &self.id)?;
      }
      self.rating = Some(v);
    }
    if let Some(v) = json::get_string_field(map, "ratingType")? {
      if self.item_type != ItemType::Rating {
        not_applicable_err("ratingType", self.item_type, &self.id)?;
      }
      self.rating_type = Some(RatingType::from_str(&v)?);
    }

    // divider
    if let Some(v) = json::get_string_field(map, "dividerDirection")? {
      if self.item_type != ItemType::Divider {
        not_applicable_err("dividerDirection", self.item_type, &self.id)?;
      }
      self.divider_direction = Some(DividerDirection::from_str(&v)?);
    }

    // link
    if let Some(v) = json::get_string_field(map, "linkTo")? {
      if self.item_type != ItemType::Link {
        not_applicable_err("linkTo", self.item_type, &self.id)?;
      }
      self.link_to = Some(v);
    }
    // composite

    // work
    if let Some(value) = map.get(work::WORK_EXECUTION_FIELD) {
      self.work_execution = serde_json::from_value(value.clone())?;
    }
    work::apply_work_fields_update(
      &mut self.work,
      map,
      self.item_type == ItemType::Work,
      self.item_type.as_str(),
      &self.id,
    )?;
    self.validate_fields()
  }
}

fn get_bool_field(map: &Map<String, Value>, field: &str) -> InfuResult<Option<bool>> {
  let v = match map.get(field) {
    None => return Ok(None),
    Some(v) if v.is_null() => return Ok(None),
    Some(v) => v,
  };
  Ok(Some(v.as_bool().ok_or(format!("'{}' field was not of type 'bool'.", field))?))
}

fn to_json(item: &Item) -> InfuResult<serde_json::Map<String, serde_json::Value>> {
  fn nan_err(field_name: &str, item_id: &str) -> String {
    format!("Could not serialize the '{}' field of item '{}' because it is not a number.", field_name, item_id)
  }
  fn unexpected_field_err(field_name: &str, item_id: &str, item_type: ItemType) -> InfuResult<()> {
    Err(format!("'{}' field cannot be set for item '{}' of type {}.", field_name, item_id, item_type).into())
  }

  item.validate_fields()?;
  validate_datetime_range(item.item_type, item.datetime, item.end_datetime, &item.id)?;

  let mut result = Map::new();
  result.insert(String::from("itemType"), Value::String(item.item_type.as_str().to_owned()));
  result.insert(String::from("id"), Value::String(item.id.clone()));
  result.insert(String::from("ownerId"), Value::String(item.owner_id.clone()));
  match &item.parent_id {
    Some(uid) => {
      result.insert(String::from("parentId"), Value::String(uid.clone()));
    }
    None => {
      result.insert(String::from("parentId"), Value::Null);
    }
  };
  result
    .insert(String::from("relationshipToParent"), Value::String(String::from(item.relationship_to_parent.as_str())));
  if let Some(field) = &item.field {
    result.insert("field".to_owned(), Value::String(field.clone()));
  }
  if let Some(group_id) = &item.group_id {
    result.insert(String::from("groupId"), Value::String(group_id.clone()));
  }
  if let Some(pinned_to) = item.pinned_to {
    result.insert(String::from("pinnedTo"), Value::String(pinned_to.as_str().to_owned()));
  }
  result.insert(String::from("creationDate"), Value::Number(item.creation_date.into()));
  result.insert(String::from("lastModifiedDate"), Value::Number(item.last_modified_date.into()));
  result.insert(String::from("dateTime"), Value::Number(item.datetime.into()));
  if let Some(end_datetime) = item.end_datetime {
    result.insert(String::from("endDateTime"), Value::Number(end_datetime.into()));
  }
  result.insert(
    String::from("ordering"),
    Value::Array(item.ordering.iter().map(|v| Value::Number((*v).into())).collect::<Vec<_>>()),
  );

  // container
  if let Some(order_children_by) = &item.order_children_by {
    if !is_container_item_type(item.item_type) {
      unexpected_field_err("orderChildrenBy", &item.id, item.item_type)?
    }
    result.insert(String::from("orderChildrenBy"), Value::String(order_children_by.clone()));
  }

  // positionable
  if let Some(spatial_position_gr) = &item.spatial_position_gr {
    if !is_positionable_type(item.item_type) {
      unexpected_field_err("spatialPositionGr", &item.id, item.item_type)?
    }
    result.insert(String::from("spatialPositionGr"), json::vector_to_object(&spatial_position_gr));
  }

  // x-sizeable
  if let Some(spatial_width_gr) = item.spatial_width_gr {
    if !is_x_sizeable_item_type(item.item_type) && !is_link_item(item) {
      unexpected_field_err("spatialWidthGr", &item.id, item.item_type)?
    }
    result.insert(String::from("spatialWidthGr"), Value::Number(spatial_width_gr.into()));
  }

  // y-sizable
  if let Some(spatial_height_gr) = item.spatial_height_gr {
    if !is_y_sizeable_item_type(item.item_type) && !optional_height_item_type(item.item_type) && !is_link_item(item) {
      unexpected_field_err("spatialHeightGr", &item.id, item.item_type)?
    }
    result.insert(String::from("spatialHeightGr"), Value::Number(spatial_height_gr.into()));
  }

  // titled
  if let Some(title) = &item.title {
    if !is_titled_item_type(item.item_type) {
      unexpected_field_err("title", &item.id, item.item_type)?
    }
    result.insert(String::from("title"), Value::String(title.clone()));
  }

  // data
  if let Some(original_creation_date) = item.original_creation_date {
    if !is_data_item_type(item.item_type) {
      unexpected_field_err("originalCreationDate", &item.id, item.item_type)?
    }
    result.insert(String::from("originalCreationDate"), Value::Number(original_creation_date.into()));
  }
  if let Some(mime_type) = &item.mime_type {
    if !is_data_item_type(item.item_type) {
      unexpected_field_err("mimeType", &item.id, item.item_type)?
    }
    result.insert(String::from("mimeType"), Value::String(mime_type.clone()));
  }
  if let Some(file_size_bytes) = item.file_size_bytes {
    if !is_data_item_type(item.item_type) {
      unexpected_field_err("fileSizeBytes", &item.id, item.item_type)?
    }
    result.insert(String::from("fileSizeBytes"), Value::Number(file_size_bytes.into()));
  }

  // text document view
  if let Some(document_width_bl) = item.document_width_bl {
    if item.item_type != ItemType::Text {
      unexpected_field_err("documentWidthBl", &item.id, item.item_type)?
    }
    result.insert(String::from("documentWidthBl"), Value::Number(document_width_bl.into()));
  }
  if let Some(document_show_title) = item.document_show_title {
    if item.item_type != ItemType::Text {
      unexpected_field_err("documentShowTitle", &item.id, item.item_type)?
    }
    result.insert(String::from("documentShowTitle"), Value::Bool(document_show_title));
  }

  // tabular
  if let Some(table_columns) = &item.table_columns {
    if !is_tabular_item_type(item.item_type) {
      unexpected_field_err("tableColumns", &item.id, item.item_type)?
    }
    result.insert(String::from("tableColumns"), json::table_columns_to_array(table_columns));
  }
  if let Some(number_of_visible_columns) = item.number_of_visible_columns {
    if !is_tabular_item_type(item.item_type) {
      unexpected_field_err("numberOfVisibleColumns", &item.id, item.item_type)?
    }
    result.insert(String::from("numberOfVisibleColumns"), Value::Number(number_of_visible_columns.into()));
  }
  if let Some(saved_page_settings) = &item.saved_page_settings {
    if item.item_type != ItemType::Table {
      unexpected_field_err("savedPageSettings", &item.id, item.item_type)?
    }
    result.insert(String::from("savedPageSettings"), serde_json::to_value(saved_page_settings)?);
  }
  if let Some(saved_table_settings) = &item.saved_table_settings {
    if item.item_type != ItemType::Page {
      unexpected_field_err("savedTableSettings", &item.id, item.item_type)?
    }
    result.insert(String::from("savedTableSettings"), serde_json::to_value(saved_table_settings)?);
  }

  // flags
  if let Some(flags) = item.flags {
    if !is_flags_item_type(item.item_type) {
      unexpected_field_err("flags", &item.id, item.item_type)?
    }
    result.insert(String::from("flags"), Value::Number(flags.into()));
  }

  // permission flags
  if let Some(permission_flags) = item.permission_flags {
    if !is_permission_flags_item_type(item.item_type) {
      unexpected_field_err("permissionFlags", &item.id, item.item_type)?
    }
    result.insert(String::from("permissionFlags"), Value::Number(permission_flags.into()));
  }

  // colorable
  if let Some(background_color_index) = item.background_color_index {
    if !is_colorable_item_type(item.item_type) {
      unexpected_field_err("backgroundColorIndex", &item.id, item.item_type)?
    }
    result.insert(String::from("backgroundColorIndex"), Value::Number(background_color_index.into()));
  }

  // aspect
  if let Some(natural_aspect) = item.natural_aspect {
    if !is_aspect_item_type(item.item_type) {
      unexpected_field_err("naturalAspect", &item.id, item.item_type)?
    }
    result.insert(
      String::from("naturalAspect"),
      Value::Number(Number::from_f64(natural_aspect).ok_or(nan_err("naturalAspect", &item.id))?),
    );
  }

  // page
  if let Some(inner_spatial_width_gr) = item.inner_spatial_width_gr {
    if item.item_type != ItemType::Page {
      unexpected_field_err("innerSpatialWidthGr", &item.id, item.item_type)?
    }
    result.insert(String::from("innerSpatialWidthGr"), Value::Number(inner_spatial_width_gr.into()));
  }
  if let Some(list_width_gr) = item.list_width_gr {
    if item.item_type != ItemType::Page {
      unexpected_field_err("listWidthGr", &item.id, item.item_type)?
    }
    result.insert(String::from("listWidthGr"), Value::Number(list_width_gr.into()));
  }
  if let Some(arrange_algorithm) = &item.arrange_algorithm {
    if item.item_type != ItemType::Page {
      unexpected_field_err("arrangeAlgorithm", &item.id, item.item_type)?
    }
    result.insert(String::from("arrangeAlgorithm"), Value::String(String::from(arrange_algorithm.as_str())));
  }
  if let Some(default_popup_position_gr) = &item.default_popup_position_gr {
    if item.item_type != ItemType::Page {
      unexpected_field_err("defaultPopupPositionGr", &item.id, item.item_type)?
    }
    result.insert(String::from("defaultPopupPositionGr"), json::vector_to_object(&default_popup_position_gr));
  }
  if let Some(default_popup_width_gr) = item.default_popup_width_gr {
    if item.item_type != ItemType::Page {
      unexpected_field_err("defaultPopupWidthGr", &item.id, item.item_type)?
    }
    result.insert(String::from("defaultPopupWidthGr"), Value::Number(default_popup_width_gr.into()));
  }
  if let Some(popup_position_gr) = &item.popup_position_gr {
    if !is_popup_positionable_item_type(item.item_type) {
      unexpected_field_err("popupPositionGr", &item.id, item.item_type)?
    }
    result.insert(String::from("popupPositionGr"), json::vector_to_object(&popup_position_gr));
  }
  if let Some(popup_width_gr) = item.popup_width_gr {
    if !is_popup_positionable_item_type(item.item_type) {
      unexpected_field_err("popupWidthGr", &item.id, item.item_type)?
    }
    result.insert(String::from("popupWidthGr"), Value::Number(popup_width_gr.into()));
  }
  if let Some(default_cell_popup_position_norm) = &item.default_cell_popup_position_norm {
    if item.item_type != ItemType::Page {
      unexpected_field_err("defaultCellPopupPositionNorm", &item.id, item.item_type)?
    }
    result.insert(
      String::from("defaultCellPopupPositionNorm"),
      json::float_vector_to_object(&default_cell_popup_position_norm),
    );
  }
  if let Some(default_cell_popup_width_norm) = item.default_cell_popup_width_norm {
    if item.item_type != ItemType::Page {
      unexpected_field_err("defaultCellPopupWidthNorm", &item.id, item.item_type)?
    }
    result.insert(
      String::from("defaultCellPopupWidthNorm"),
      Value::Number(
        Number::from_f64(default_cell_popup_width_norm).ok_or(nan_err("defaultCellPopupWidthNorm", &item.id))?,
      ),
    );
  }
  if let Some(cell_popup_position_norm) = &item.cell_popup_position_norm {
    if !is_popup_positionable_item_type(item.item_type) {
      unexpected_field_err("cellPopupPositionNorm", &item.id, item.item_type)?
    }
    result.insert(String::from("cellPopupPositionNorm"), json::float_vector_to_object(&cell_popup_position_norm));
  }
  if let Some(cell_popup_width_norm) = item.cell_popup_width_norm {
    if !is_popup_positionable_item_type(item.item_type) {
      unexpected_field_err("cellPopupWidthNorm", &item.id, item.item_type)?
    }
    result.insert(
      String::from("cellPopupWidthNorm"),
      Value::Number(Number::from_f64(cell_popup_width_norm).ok_or(nan_err("cellPopupWidthNorm", &item.id))?),
    );
  }
  if let Some(grid_number_of_columns) = item.grid_number_of_columns {
    if item.item_type != ItemType::Page {
      unexpected_field_err("gridNumberOfColumns", &item.id, item.item_type)?
    }
    result.insert(String::from("gridNumberOfColumns"), Value::Number(grid_number_of_columns.into()));
  }
  if let Some(grid_cell_aspect) = item.grid_cell_aspect {
    if item.item_type != ItemType::Page {
      unexpected_field_err("gridCellAspect", &item.id, item.item_type)?
    }
    result.insert(
      String::from("gridCellAspect"),
      Value::Number(Number::from_f64(grid_cell_aspect).ok_or(nan_err("gridCellAspect", &item.id))?),
    );
  }
  if let Some(doc_width_bl) = item.doc_width_bl {
    if item.item_type != ItemType::Page {
      unexpected_field_err("docWidthBl", &item.id, item.item_type)?
    }
    result.insert(String::from("docWidthBl"), Value::Number(doc_width_bl.into()));
  }
  if let Some(justified_row_aspect) = item.justified_row_aspect {
    if item.item_type != ItemType::Page {
      unexpected_field_err("justifiedRowAspect", &item.id, item.item_type)?
    }
    result.insert(
      String::from("justifiedRowAspect"),
      Value::Number(Number::from_f64(justified_row_aspect).ok_or(nan_err("justifiedRowAspect", &item.id))?),
    );
  }
  if let Some(calendar_day_row_height_bl) = item.calendar_day_row_height_bl {
    if item.item_type != ItemType::Page {
      unexpected_field_err("calendarDayRowHeightBl", &item.id, item.item_type)?
    }
    result.insert(
      String::from("calendarDayRowHeightBl"),
      Value::Number(Number::from_f64(calendar_day_row_height_bl).ok_or(nan_err("calendarDayRowHeightBl", &item.id))?),
    );
  }

  // note
  if let Some(urls) = &item.urls {
    if item.item_type != ItemType::Note {
      unexpected_field_err("urls", &item.id, item.item_type)?
    }
    validate_note_urls(urls, item.title.as_deref().unwrap_or(""), &item.id)?;
    result.insert(String::from("urls"), note_urls_to_array(urls));
  }
  if let Some(emoji) = &item.emoji {
    if item.item_type != ItemType::Note
      && item.item_type != ItemType::File
      && item.item_type != ItemType::Text
      && item.item_type != ItemType::Password
    {
      unexpected_field_err("emoji", &item.id, item.item_type)?
    }
    result.insert(String::from("emoji"), Value::String(emoji.clone()));
  }
  if let Some(icon_mode) = &item.icon_mode {
    if !is_icon_item_type(item.item_type) {
      unexpected_field_err("iconMode", &item.id, item.item_type)?
    }
    result.insert(
      String::from("iconMode"),
      Value::String(validate_item_icon_mode(item.item_type, *icon_mode, &item.id)?.as_str().to_owned()),
    );
  }
  if let Some(inline_marks) = &item.inline_marks {
    if item.item_type != ItemType::Note {
      unexpected_field_err("inlineMarks", &item.id, item.item_type)?
    }
    validate_note_inline_marks(inline_marks, item.title.as_deref().unwrap_or(""), &item.id)?;
    result.insert(String::from("inlineMarks"), note_inline_marks_to_array(inline_marks));
  }

  // file

  // password
  if let Some(text) = &item.text {
    if item.item_type != ItemType::Password {
      unexpected_field_err("text", &item.id, item.item_type)?
    }
    result.insert(String::from("text"), Value::String(text.clone()));
  }

  // table

  // image
  if let Some(image_size_px) = &item.image_size_px {
    if item.item_type != ItemType::Image {
      unexpected_field_err("imageSizePx", &item.id, item.item_type)?
    }
    result.insert(String::from("imageSizePx"), json::dimensions_to_object(&image_size_px));
  }
  if let Some(thumbnail) = &item.thumbnail {
    if item.item_type != ItemType::Image {
      unexpected_field_err("thumbnail", &item.id, item.item_type)?
    }
    result.insert(String::from("thumbnail"), Value::String(thumbnail.clone()));
  }

  // rating
  if let Some(rating) = item.rating {
    if item.item_type != ItemType::Rating {
      unexpected_field_err("rating", &item.id, item.item_type)?
    }
    result.insert(String::from("rating"), Value::Number(rating.into()));
  }
  if let Some(rating_type) = &item.rating_type {
    if item.item_type != ItemType::Rating {
      unexpected_field_err("ratingType", &item.id, item.item_type)?
    }
    result.insert(String::from("ratingType"), Value::String(String::from(rating_type.as_str())));
  }

  // divider
  if let Some(divider_direction) = &item.divider_direction {
    if item.item_type != ItemType::Divider {
      unexpected_field_err("dividerDirection", &item.id, item.item_type)?
    }
    result.insert(String::from("dividerDirection"), Value::String(String::from(divider_direction.as_str())));
  }

  // link
  if let Some(link_to) = &item.link_to {
    if item.item_type != ItemType::Link {
      unexpected_field_err("linkTo", &item.id, item.item_type)?
    }
    result.insert(String::from("linkTo"), Value::String(link_to.clone()));
  }
  // composite

  // work
  if let Some(work) = &item.work {
    if item.item_type != ItemType::Work {
      unexpected_field_err("work fields", &item.id, item.item_type)?
    }
    work::work_fields_to_json(work, &mut result)?;
  }
  Ok(result)
}

fn from_json(map: &serde_json::Map<String, serde_json::Value>) -> InfuResult<Item> {
  fn not_applicable_err(field_name: &str, item_type: ItemType, item_id: &str) -> InfuError {
    format!(
      "'{}' field is not valid for item type '{}' - cannot read entry for item '{}'.",
      field_name, item_type, item_id
    )
    .into()
  }
  fn expected_for_err(field_name: &str, item_type: ItemType, item_id: &str) -> InfuError {
    format!(
      "'{}' field is expected for item type '{}' - cannot read entry for item '{}'.",
      field_name, item_type, item_id
    )
    .into()
  }
  fn default_item_icon_mode(map: &serde_json::Map<String, serde_json::Value>) -> InfuResult<ItemIconMode> {
    let emoji = json::get_string_field(map, "emoji")?;
    let has_emoji = emoji.as_ref().map(|v| !v.trim().is_empty()).unwrap_or(false);
    if has_emoji { Ok(ItemIconMode::Symbol) } else { Ok(ItemIconMode::Auto) }
  }

  json::validate_map_fields(map, &ALL_JSON_FIELDS)?;

  let id = json::get_string_field(map, "id")?.ok_or("'id' field was missing.")?;
  if !is_uid(&id) {
    return Err(format!("Item has invalid uid '{}'.", id).into());
  }

  let item_type_str = json::get_string_field(map, "itemType")?.ok_or("'itemType' field was missing.")?;
  let item_type = ItemType::from_str(&item_type_str)?;

  let parent_id = match map
    .get("parentId")
    .ok_or(InfuError::new("'parentId' field was missing, and must always be set, even if null."))?
  {
    Value::Null => None,
    Value::String(uid_maybe) => {
      if !is_uid(uid_maybe) {
        return Err(format!("Item has invalid parent uid '{}'.", uid_maybe).into());
      }
      Some(uid_maybe.clone())
    }
    _ => return Err("'parentId' field was not of type 'string'.".into()),
  };
  let relationship_to_parent = RelationshipToParent::from_str(
    &json::get_string_field(map, "relationshipToParent")?.ok_or("'relationshipToParent' field is missing.")?,
  )?;
  let group_id = json::get_string_field(map, "groupId")?;
  if let Some(group_id) = &group_id {
    if !is_uid(group_id) {
      return Err(format!("Item '{}' has invalid groupId '{}'.", id, group_id).into());
    }
    if relationship_to_parent != RelationshipToParent::Child {
      return Err(format!("Item '{}' has groupId set, but its relationshipToParent is not 'child'.", id).into());
    }
  }
  let pinned_to = json::get_string_field(map, "pinnedTo")?.map(|s| PinnedTo::from_str(&s)).transpose()?;
  if pinned_to.is_some() && relationship_to_parent != RelationshipToParent::Child {
    return Err(format!("Item '{}' has pinnedTo set, but its relationshipToParent is not 'child'.", id).into());
  }

  let datetime = json::get_integer_field(map, "dateTime")?.ok_or("'dateTime' field was missing.")?;
  let end_datetime = json::get_integer_field(map, "endDateTime")?;
  validate_datetime_range(item_type, datetime, end_datetime, &id)?;

  let r = Item {
    item_type: item_type.clone(),
    id: id.clone(),
    object_version_id: map.get(OBJECT_VERSION_ID_FIELD).map(|v| read_object_version(item_type, None, v)).transpose()?,
    owner_id: json::get_string_field(map, "ownerId")?.ok_or("'owner_id' field was missing.")?,
    parent_id,
    relationship_to_parent,
    field: json::get_field_name(map)?,
    group_id,
    pinned_to,
    creation_date: json::get_integer_field(map, "creationDate")?.ok_or("'creationDate' field was missing.")?,
    last_modified_date: json::get_integer_field(map, "lastModifiedDate")?
      .ok_or("'lastModifiedDate' field was missing.")?,
    datetime,
    end_datetime,
    ordering: map
      .get("ordering")
      .ok_or(format!("'ordering' field for item '{}' was missing.", &id))?
      .as_array()
      .ok_or(format!("'ordering' field for item '{}' was not of type 'array'.", &id))?
      .iter()
      .map(|v| match v.as_i64() {
        Some(v) => {
          if v >= 0 && v <= 255 {
            Some(v as u8)
          } else {
            None
          }
        }
        None => None,
      })
      .collect::<Option<Vec<_>>>()
      .ok_or(format!("One or more element of the 'ordering' field for item '{}' was invalid.", &id))?,

    // container
    order_children_by: match json::get_string_field(map, "orderChildrenBy")? {
      Some(v) => {
        if is_container_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("orderChildrenBy", item_type, &id))
        }
      }
      None => {
        if is_container_item_type(item_type) {
          Err(expected_for_err("orderChildrenBy", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // positionable
    spatial_position_gr: match json::get_vector_field(map, "spatialPositionGr")? {
      Some(v) => {
        if is_positionable_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("spatialPositionGr", item_type, &id))
        }
      }
      None => {
        if is_positionable_type(item_type) {
          Err(expected_for_err("spatialPositionGr", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // x-sizable
    spatial_width_gr: match json::get_integer_field(map, "spatialWidthGr")? {
      Some(v) => {
        if is_x_sizeable_item_type(item_type) || item_type == ItemType::Link {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("spatialWidthGr", item_type, &id))
        }
      }
      None => {
        if is_x_sizeable_item_type(item_type) || item_type == ItemType::Link {
          Err(expected_for_err("spatialWidthGr", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // y-sizable
    spatial_height_gr: match json::get_integer_field(map, "spatialHeightGr")? {
      Some(v) => {
        if is_y_sizeable_item_type(item_type) || item_type == ItemType::Link || optional_height_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("spatialHeightGr", item_type, &id))
        }
      }
      None => {
        if optional_height_item_type(item_type) {
          Ok(None)
        } else if is_y_sizeable_item_type(item_type) || item_type == ItemType::Link {
          Err(expected_for_err("spatialHeightGr", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // titled
    title: match json::get_string_field(map, "title")? {
      Some(v) => {
        if is_titled_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("title", item_type, &id))
        }
      }
      None => {
        // Query items were untitled before titles were added for chat history, so older records have none.
        if item_type == ItemType::Composite || item_type == ItemType::Search {
          Ok(Some(String::new()))
        } else if is_titled_item_type(item_type) {
          Err(expected_for_err("title", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // data
    original_creation_date: match json::get_integer_field(map, "originalCreationDate")? {
      Some(v) => {
        if is_data_item_type(item_type) {
          Ok(Some(crate::util::time::sanitize_original_creation_date(v, &format!("loading item {}", id))))
        } else {
          Err(not_applicable_err("originalCreationDate", item_type, &id))
        }
      }
      None => {
        if is_data_item_type(item_type) {
          Err(expected_for_err("originalCreationDate", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    mime_type: match json::get_string_field(map, "mimeType")? {
      Some(v) => {
        if is_data_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("mimeType", item_type, &id))
        }
      }
      None => {
        if is_data_item_type(item_type) {
          Err(expected_for_err("mimeType", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    file_size_bytes: match json::get_integer_field(map, "fileSizeBytes")? {
      Some(v) => {
        if is_data_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("fileSizeBytes", item_type, &id))
        }
      }
      None => {
        if is_data_item_type(item_type) {
          Err(expected_for_err("fileSizeBytes", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // text document view
    document_width_bl: match json::get_integer_field(map, "documentWidthBl")? {
      Some(v) => {
        if item_type == ItemType::Text {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("documentWidthBl", item_type, &id))
        }
      }
      None => Ok(None),
    }?,
    document_show_title: match get_bool_field(map, "documentShowTitle")? {
      Some(v) => {
        if item_type == ItemType::Text {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("documentShowTitle", item_type, &id))
        }
      }
      None => Ok(None),
    }?,

    // tabular
    table_columns: match json::get_table_columns_field(map, "tableColumns")? {
      Some(v) => {
        if is_tabular_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("tableColumns", item_type, &id))
        }
      }
      None => {
        if is_tabular_item_type(item_type) {
          Err(expected_for_err("tableColumns", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    number_of_visible_columns: match json::get_integer_field(map, "numberOfVisibleColumns")? {
      Some(v) => {
        if is_tabular_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("numberOfVisibleColumns", item_type, &id))
        }
      }
      None => {
        if is_tabular_item_type(item_type) {
          Err(expected_for_err("numberOfVisibleColumns", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    saved_page_settings: match map.get("savedPageSettings") {
      Some(value) if item_type == ItemType::Table => Some(serde_json::from_value(value.clone())?),
      Some(_) => return Err(not_applicable_err("savedPageSettings", item_type, &id)),
      None => None,
    },
    saved_table_settings: match map.get("savedTableSettings") {
      Some(value) if item_type == ItemType::Page => Some(serde_json::from_value(value.clone())?),
      Some(_) => return Err(not_applicable_err("savedTableSettings", item_type, &id)),
      None => None,
    },

    // flags
    flags: match json::get_integer_field(map, "flags")? {
      Some(v) => {
        if is_flags_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("flags", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::File
          || item_type == ItemType::Text
          || item_type == ItemType::Password
          || item_type == ItemType::Search
        {
          Ok(Some(0))
        } else if is_flags_item_type(item_type) {
          Err(expected_for_err("flags", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // permission flags
    permission_flags: match json::get_integer_field(map, "permissionFlags")? {
      Some(v) => {
        if is_permission_flags_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("permissionFlags", item_type, &id))
        }
      }
      None => {
        if is_permission_flags_item_type(item_type) {
          Err(expected_for_err("permissionFlags", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // colorable
    background_color_index: match json::get_integer_field(map, "backgroundColorIndex")? {
      Some(v) => {
        if is_colorable_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("backgroundColorIndex", item_type, &id))
        }
      }
      None => {
        if is_colorable_item_type(item_type) {
          Err(expected_for_err("backgroundColorIndex", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // aspect
    natural_aspect: match json::get_float_field(map, "naturalAspect")? {
      Some(v) => {
        if is_aspect_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("naturalAspect", item_type, &id))
        }
      }
      None => {
        if is_aspect_item_type(item_type) {
          Err(expected_for_err("naturalAspect", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // page
    inner_spatial_width_gr: match json::get_integer_field(map, "innerSpatialWidthGr")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("innerSpatialWidthGr", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Page {
          Err(expected_for_err("innerSpatialWidthGr", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    list_width_gr: match json::get_integer_field(map, "listWidthGr")? {
      Some(v) if item_type == ItemType::Page => Some(v),
      Some(_) => return Err(not_applicable_err("listWidthGr", item_type, &id)),
      None => None,
    },
    arrange_algorithm: match &json::get_string_field(map, "arrangeAlgorithm")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(ArrangeAlgorithm::from_str(v)?))
        } else {
          Err(not_applicable_err("arrangeAlgorithm", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Page {
          Err(expected_for_err("arrangeAlgorithm", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    default_popup_position_gr: match json::get_vector_field(map, "defaultPopupPositionGr")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("defaultPopupPositionGr", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Page {
          Err(expected_for_err("defaultPopupPositionGr", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    default_popup_width_gr: match json::get_integer_field(map, "defaultPopupWidthGr")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("defaultPopupWidthGr", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Page {
          Err(expected_for_err("defaultPopupWidthGr", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    popup_position_gr: match json::get_vector_field(map, "popupPositionGr")? {
      Some(v) => {
        if is_popup_positionable_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("popupPositionGr", item_type, &id))
        }
      }
      None => Ok(None),
    }?,
    popup_width_gr: match json::get_integer_field(map, "popupWidthGr")? {
      Some(v) => {
        if is_popup_positionable_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("popupWidthGr", item_type, &id))
        }
      }
      None => Ok(None),
    }?,
    default_cell_popup_position_norm: match json::get_float_vector_field(map, "defaultCellPopupPositionNorm")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("defaultCellPopupPositionNorm", item_type, &id))
        }
      }
      None => Ok(None),
    }?,
    default_cell_popup_width_norm: match json::get_float_field(map, "defaultCellPopupWidthNorm")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("defaultCellPopupWidthNorm", item_type, &id))
        }
      }
      None => Ok(None),
    }?,
    cell_popup_position_norm: match json::get_float_vector_field(map, "cellPopupPositionNorm")? {
      Some(v) => {
        if is_popup_positionable_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("cellPopupPositionNorm", item_type, &id))
        }
      }
      None => Ok(None),
    }?,
    cell_popup_width_norm: match json::get_float_field(map, "cellPopupWidthNorm")? {
      Some(v) => {
        if is_popup_positionable_item_type(item_type) {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("cellPopupWidthNorm", item_type, &id))
        }
      }
      None => Ok(None),
    }?,
    grid_number_of_columns: match json::get_integer_field(map, "gridNumberOfColumns")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("gridNumberOfColumns", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Page {
          Err(expected_for_err("gridNumberOfColumns", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    grid_cell_aspect: match json::get_float_field(map, "gridCellAspect")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("gridCellAspect", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Page {
          Err(expected_for_err("gridCellAspect", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    doc_width_bl: match json::get_integer_field(map, "docWidthBl")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("docWidthBl", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Page {
          Err(expected_for_err("docWidthBl", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    justified_row_aspect: match json::get_float_field(map, "justifiedRowAspect")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("justifiedRowAspect", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Page {
          Err(expected_for_err("justifiedRowAspect", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    calendar_day_row_height_bl: match json::get_float_field(map, "calendarDayRowHeightBl")? {
      Some(v) => {
        if item_type == ItemType::Page {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("calendarDayRowHeightBl", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Page {
          Err(expected_for_err("calendarDayRowHeightBl", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // note
    url: None,
    urls: {
      let title = json::get_string_field(map, "title")?;
      let title = title.as_deref().unwrap_or("");
      match get_note_urls_field(map, "urls")? {
        Some(v) => {
          if item_type == ItemType::Note {
            validate_note_urls(&v, title, &id)?;
            Ok(Some(v))
          } else {
            Err(not_applicable_err("urls", item_type, &id))
          }
        }
        None => {
          if let Some(legacy_url) = json::get_string_field(map, "url")? {
            if item_type == ItemType::Note {
              Ok(Some(note_urls_from_legacy_url(title, &legacy_url)))
            } else {
              Err(not_applicable_err("url", item_type, &id))
            }
          } else if item_type == ItemType::Note {
            Err(expected_for_err("urls", item_type, &id))
          } else {
            Ok(None)
          }
        }
      }
    }?,
    emoji: match json::get_string_field(map, "emoji")? {
      Some(v) => {
        if item_type == ItemType::Note
          || item_type == ItemType::File
          || item_type == ItemType::Text
          || item_type == ItemType::Password
        {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("emoji", item_type, &id))
        }
      }
      None => Ok(None),
    }?,
    icon_mode: match json::get_string_field(map, "iconMode")? {
      Some(v) => {
        if is_icon_item_type(item_type) {
          Ok(Some(validate_item_icon_mode(item_type, ItemIconMode::from_str(&v)?, &id)?))
        } else {
          Err(not_applicable_err("iconMode", item_type, &id))
        }
      }
      None => {
        if is_icon_item_type(item_type) {
          Ok(Some(default_item_icon_mode(map)?))
        } else {
          Ok(None)
        }
      }
    }?,
    inline_marks: match get_note_inline_marks_field(map, "inlineMarks")? {
      Some(v) => {
        if item_type == ItemType::Note {
          let title = json::get_string_field(map, "title")?.ok_or("'title' field was missing.")?;
          validate_note_inline_marks(&v, &title, &id)?;
          Ok(Some(v))
        } else {
          Err(not_applicable_err("inlineMarks", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Note {
          Err(expected_for_err("inlineMarks", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // file

    // password
    text: match json::get_string_field(map, "text")? {
      Some(v) => {
        if item_type == ItemType::Password {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("text", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Password {
          Err(expected_for_err("text", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // table

    // image
    image_size_px: match json::get_dimensions_field(map, "imageSizePx")? {
      Some(v) => {
        if item_type == ItemType::Image {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("imageSizePx", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Image {
          Err(expected_for_err("imageSizePx", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    thumbnail: match json::get_string_field(map, "thumbnail")? {
      Some(v) => {
        if item_type == ItemType::Image {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("thumbnail", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Image {
          Err(expected_for_err("thumbnail", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // rating
    rating: match json::get_integer_field(map, "rating")? {
      Some(v) => {
        if item_type == ItemType::Rating {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("rating", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Rating {
          Err(expected_for_err("rating", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    rating_type: match &json::get_string_field(map, "ratingType")? {
      Some(v) => {
        if item_type == ItemType::Rating {
          Ok(Some(RatingType::from_str(v)?))
        } else {
          Err(not_applicable_err("ratingType", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Rating {
          Ok(None)
        } else {
          Ok(None)
        }
      }
    }?,

    // divider
    divider_direction: match &json::get_string_field(map, "dividerDirection")? {
      Some(v) => {
        if item_type == ItemType::Divider {
          Ok(Some(DividerDirection::from_str(v)?))
        } else {
          Err(not_applicable_err("dividerDirection", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Divider {
          Err(expected_for_err("dividerDirection", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,

    // link
    link_to: match json::get_string_field(map, "linkTo")? {
      Some(v) => {
        if item_type == ItemType::Link {
          Ok(Some(v))
        } else {
          Err(not_applicable_err("linkTo", item_type, &id))
        }
      }
      None => {
        if item_type == ItemType::Link {
          Err(expected_for_err("linkTo", item_type, &id))
        } else {
          Ok(None)
        }
      }
    }?,
    // composite

    // work
    work: work::work_fields_from_json(map, item_type == ItemType::Work, item_type.as_str(), &id)?,
    work_execution: map
      .get(work::WORK_EXECUTION_FIELD)
      .map(|value| serde_json::from_value(value.clone()))
      .transpose()?,
  };

  r.validate_fields()?;
  Ok(r)
}

impl Item {
  pub fn new_note(
    parent_id: &Uid,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    spatial_width_gr: i64,
    relationship: RelationshipToParent,
    title: &str,
    flags: NoteFlags,
    url: Option<String>,
  ) -> Item {
    let urls = url.as_deref().map(|url| note_urls_from_legacy_url(title, url)).unwrap_or_default();
    Item {
      item_type: ItemType::Note,
      owner_id: EMPTY_UID.to_owned(),
      id: new_uid(),
      object_version_id: None,
      parent_id: Some(parent_id.to_owned()),
      relationship_to_parent: relationship,
      group_id: None,
      field: None,
      pinned_to: None,
      creation_date: unix_now_secs_i64().unwrap(),
      last_modified_date: unix_now_secs_i64().unwrap(),
      datetime: unix_now_secs_i64().unwrap(),
      end_datetime: None,
      ordering,
      flags: Some(flags.bits()),
      spatial_position_gr: Some(spatial_position_gr),
      spatial_width_gr: Some(spatial_width_gr),
      title: Some(title.to_owned()),
      url: None,
      urls: Some(urls),
      emoji: None,
      icon_mode: Some(ItemIconMode::Auto),
      inline_marks: Some(vec![]),
      order_children_by: None,
      spatial_height_gr: None,
      table_columns: None,
      number_of_visible_columns: None,
      link_to: None,
      original_creation_date: None,
      mime_type: None,
      file_size_bytes: None,
      document_width_bl: None,
      document_show_title: None,
      permission_flags: None,
      inner_spatial_width_gr: None,
      list_width_gr: None,
      natural_aspect: None,
      background_color_index: None,
      arrange_algorithm: None,
      default_popup_position_gr: None,
      default_popup_width_gr: None,
      popup_position_gr: None,
      popup_width_gr: None,
      default_cell_popup_position_norm: None,
      default_cell_popup_width_norm: None,
      cell_popup_position_norm: None,
      cell_popup_width_norm: None,
      grid_number_of_columns: None,
      grid_cell_aspect: None,
      doc_width_bl: None,
      justified_row_aspect: None,
      calendar_day_row_height_bl: None,
      saved_page_settings: None,
      saved_table_settings: None,
      text: None,
      image_size_px: None,
      thumbnail: None,
      rating: None,
      rating_type: None,
      divider_direction: None,
      work: None,
      work_execution: None,
    }
  }

  pub fn new_link(
    parent_id: &Uid,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    spatial_width_gr: i64,
    spatial_height_gr: i64,
    relationship: RelationshipToParent,
    link_to: &Uid,
  ) -> Item {
    Item {
      item_type: ItemType::Link,
      owner_id: EMPTY_UID.to_owned(),
      id: new_uid(),
      object_version_id: None,
      parent_id: Some(parent_id.to_owned()),
      relationship_to_parent: relationship,
      group_id: None,
      field: None,
      pinned_to: None,
      creation_date: unix_now_secs_i64().unwrap(),
      last_modified_date: unix_now_secs_i64().unwrap(),
      datetime: unix_now_secs_i64().unwrap(),
      end_datetime: None,
      ordering,
      flags: None,
      spatial_position_gr: Some(spatial_position_gr),
      spatial_width_gr: Some(spatial_width_gr),
      title: None,
      url: None,
      urls: None,
      emoji: None,
      icon_mode: None,
      inline_marks: None,
      order_children_by: None,
      spatial_height_gr: Some(spatial_height_gr),
      table_columns: None,
      number_of_visible_columns: None,
      link_to: Some(link_to.clone()),
      original_creation_date: None,
      mime_type: None,
      file_size_bytes: None,
      document_width_bl: None,
      document_show_title: None,
      permission_flags: None,
      inner_spatial_width_gr: None,
      list_width_gr: None,
      natural_aspect: None,
      background_color_index: None,
      arrange_algorithm: None,
      default_popup_position_gr: None,
      default_popup_width_gr: None,
      popup_position_gr: None,
      popup_width_gr: None,
      default_cell_popup_position_norm: None,
      default_cell_popup_width_norm: None,
      cell_popup_position_norm: None,
      cell_popup_width_norm: None,
      grid_number_of_columns: None,
      grid_cell_aspect: None,
      doc_width_bl: None,
      justified_row_aspect: None,
      calendar_day_row_height_bl: None,
      saved_page_settings: None,
      saved_table_settings: None,
      text: None,
      image_size_px: None,
      thumbnail: None,
      rating: None,
      rating_type: None,
      divider_direction: None,
      work: None,
      work_execution: None,
    }
  }

  pub fn new_table(
    parent_id: &Uid,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    spatial_width_gr: i64,
    spatial_height_gr: i64,
    relationship: RelationshipToParent,
    title: &str,
    flags: TableFlags,
    table_columns: Vec<TableColumn>,
    number_of_visible_columns: i64,
    order_children_by: &str,
  ) -> Item {
    Item {
      item_type: ItemType::Table,
      owner_id: EMPTY_UID.to_owned(),
      id: new_uid(),
      object_version_id: None,
      parent_id: Some(parent_id.to_owned()),
      relationship_to_parent: relationship,
      group_id: None,
      field: None,
      pinned_to: None,
      creation_date: unix_now_secs_i64().unwrap(),
      last_modified_date: unix_now_secs_i64().unwrap(),
      datetime: unix_now_secs_i64().unwrap(),
      end_datetime: None,
      ordering,
      flags: Some(flags.bits()),
      spatial_position_gr: Some(spatial_position_gr),
      order_children_by: Some(order_children_by.to_owned()),
      spatial_width_gr: Some(spatial_width_gr),
      spatial_height_gr: Some(spatial_height_gr),
      title: Some(title.to_owned()),
      url: None,
      urls: None,
      emoji: None,
      icon_mode: None,
      inline_marks: None,
      link_to: None,
      table_columns: Some(table_columns),
      number_of_visible_columns: Some(number_of_visible_columns),
      original_creation_date: None,
      mime_type: None,
      file_size_bytes: None,
      document_width_bl: None,
      document_show_title: None,
      permission_flags: None,
      inner_spatial_width_gr: None,
      list_width_gr: None,
      natural_aspect: None,
      background_color_index: None,
      arrange_algorithm: None,
      default_popup_position_gr: None,
      default_popup_width_gr: None,
      popup_position_gr: None,
      popup_width_gr: None,
      default_cell_popup_position_norm: None,
      default_cell_popup_width_norm: None,
      cell_popup_position_norm: None,
      cell_popup_width_norm: None,
      grid_number_of_columns: None,
      grid_cell_aspect: None,
      doc_width_bl: None,
      justified_row_aspect: None,
      calendar_day_row_height_bl: None,
      saved_page_settings: None,
      saved_table_settings: None,
      text: None,
      image_size_px: None,
      thumbnail: None,
      rating: None,
      rating_type: None,
      divider_direction: None,
      work: None,
      work_execution: None,
    }
  }

  pub fn new_placeholder(parent_id: &Uid, ordering: Vec<u8>) -> Item {
    Item {
      item_type: ItemType::Placeholder,
      owner_id: EMPTY_UID.to_owned(),
      id: new_uid(),
      object_version_id: None,
      parent_id: Some(parent_id.to_owned()),
      relationship_to_parent: RelationshipToParent::Attachment,
      group_id: None,
      field: None,
      pinned_to: None,
      creation_date: unix_now_secs_i64().unwrap(),
      last_modified_date: unix_now_secs_i64().unwrap(),
      datetime: unix_now_secs_i64().unwrap(),
      end_datetime: None,
      ordering,
      flags: None,
      spatial_position_gr: None,
      order_children_by: None,
      spatial_width_gr: None,
      spatial_height_gr: None,
      title: None,
      url: None,
      urls: None,
      emoji: None,
      icon_mode: None,
      inline_marks: None,
      link_to: None,
      table_columns: None,
      number_of_visible_columns: None,
      original_creation_date: None,
      mime_type: None,
      file_size_bytes: None,
      document_width_bl: None,
      document_show_title: None,
      permission_flags: None,
      inner_spatial_width_gr: None,
      list_width_gr: None,
      natural_aspect: None,
      background_color_index: None,
      arrange_algorithm: None,
      default_popup_position_gr: None,
      default_popup_width_gr: None,
      popup_position_gr: None,
      popup_width_gr: None,
      default_cell_popup_position_norm: None,
      default_cell_popup_width_norm: None,
      cell_popup_position_norm: None,
      cell_popup_width_norm: None,
      grid_number_of_columns: None,
      grid_cell_aspect: None,
      doc_width_bl: None,
      justified_row_aspect: None,
      calendar_day_row_height_bl: None,
      saved_page_settings: None,
      saved_table_settings: None,
      text: None,
      image_size_px: None,
      thumbnail: None,
      rating: None,
      rating_type: None,
      divider_direction: None,
      work: None,
      work_execution: None,
    }
  }

  pub fn new_query(
    parent_id: &Uid,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    spatial_width_gr: i64,
    relationship: RelationshipToParent,
  ) -> Item {
    Item {
      item_type: ItemType::Search,
      owner_id: EMPTY_UID.to_owned(),
      id: new_uid(),
      object_version_id: None,
      parent_id: Some(parent_id.to_owned()),
      relationship_to_parent: relationship,
      group_id: None,
      field: None,
      pinned_to: None,
      creation_date: unix_now_secs_i64().unwrap(),
      last_modified_date: unix_now_secs_i64().unwrap(),
      datetime: unix_now_secs_i64().unwrap(),
      end_datetime: None,
      ordering,
      flags: Some(0),
      spatial_position_gr: Some(spatial_position_gr),
      order_children_by: None,
      spatial_width_gr: Some(spatial_width_gr),
      spatial_height_gr: None,
      title: Some(String::new()),
      url: None,
      urls: None,
      emoji: None,
      icon_mode: None,
      inline_marks: None,
      link_to: None,
      table_columns: None,
      number_of_visible_columns: None,
      original_creation_date: None,
      mime_type: None,
      file_size_bytes: None,
      document_width_bl: None,
      document_show_title: None,
      permission_flags: None,
      inner_spatial_width_gr: None,
      list_width_gr: None,
      natural_aspect: None,
      background_color_index: None,
      arrange_algorithm: None,
      default_popup_position_gr: None,
      default_popup_width_gr: None,
      popup_position_gr: None,
      popup_width_gr: None,
      default_cell_popup_position_norm: None,
      default_cell_popup_width_norm: None,
      cell_popup_position_norm: None,
      cell_popup_width_norm: None,
      grid_number_of_columns: None,
      grid_cell_aspect: None,
      doc_width_bl: None,
      justified_row_aspect: None,
      calendar_day_row_height_bl: None,
      saved_page_settings: None,
      saved_table_settings: None,
      text: None,
      image_size_px: None,
      thumbnail: None,
      rating: None,
      rating_type: None,
      divider_direction: None,
      work: None,
      work_execution: None,
    }
  }

  pub fn new_search(
    parent_id: &Uid,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    spatial_width_gr: i64,
    relationship: RelationshipToParent,
  ) -> Item {
    Item::new_query(parent_id, ordering, spatial_position_gr, spatial_width_gr, relationship)
  }

  /// A placeholder has every type-specific field unset, so it is the base here.
  pub fn new_rating(
    parent_id: &Uid,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    relationship: RelationshipToParent,
    rating: i64,
    rating_type: RatingType,
  ) -> Item {
    Item {
      item_type: ItemType::Rating,
      relationship_to_parent: relationship,
      spatial_position_gr: Some(spatial_position_gr),
      rating: Some(rating),
      rating_type: Some(rating_type),
      ..Item::new_placeholder(parent_id, ordering)
    }
  }

  /// A placeholder has every type-specific field unset, so it is the base here.
  pub fn new_composite(
    parent_id: &Uid,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    spatial_width_gr: i64,
    relationship: RelationshipToParent,
  ) -> Item {
    Item {
      item_type: ItemType::Composite,
      relationship_to_parent: relationship,
      spatial_position_gr: Some(spatial_position_gr),
      spatial_width_gr: Some(spatial_width_gr),
      title: Some(String::new()),
      flags: Some(CompositeFlags::None.bits()),
      order_children_by: Some(String::new()),
      ..Item::new_placeholder(parent_id, ordering)
    }
  }

  /// A placeholder has every type-specific field unset, so it is the base here.
  pub fn new_work(
    parent_id: &Uid,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    spatial_width_gr: i64,
    relationship: RelationshipToParent,
    work: WorkFields,
  ) -> Item {
    Item {
      item_type: ItemType::Work,
      relationship_to_parent: relationship,
      spatial_position_gr: Some(spatial_position_gr),
      spatial_width_gr: Some(spatial_width_gr),
      title: Some(String::new()),
      work: Some(work),
      ..Item::new_placeholder(parent_id, ordering)
    }
  }

  /// A text item's content is an object in the object store, keyed by its id, which the caller stores.
  pub fn new_text(
    parent_id: &Uid,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    spatial_width_gr: i64,
    relationship: RelationshipToParent,
    title: &str,
    mime_type: &str,
    file_size_bytes: i64,
  ) -> Item {
    let placeholder = Item::new_placeholder(parent_id, ordering);
    Item {
      item_type: ItemType::Text,
      relationship_to_parent: relationship,
      spatial_position_gr: Some(spatial_position_gr),
      spatial_width_gr: Some(spatial_width_gr),
      title: Some(title.to_owned()),
      flags: Some(0),
      icon_mode: Some(ItemIconMode::Auto),
      original_creation_date: Some(placeholder.creation_date),
      mime_type: Some(mime_type.to_owned()),
      file_size_bytes: Some(file_size_bytes),
      ..placeholder
    }
  }

  pub fn new_divider(
    parent_id: &Uid,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    spatial_width_gr: i64,
    spatial_height_gr: i64,
    relationship: RelationshipToParent,
    divider_direction: DividerDirection,
  ) -> Item {
    Item {
      item_type: ItemType::Divider,
      owner_id: EMPTY_UID.to_owned(),
      id: new_uid(),
      object_version_id: None,
      parent_id: Some(parent_id.to_owned()),
      relationship_to_parent: relationship,
      group_id: None,
      field: None,
      pinned_to: None,
      creation_date: unix_now_secs_i64().unwrap(),
      last_modified_date: unix_now_secs_i64().unwrap(),
      datetime: unix_now_secs_i64().unwrap(),
      end_datetime: None,
      ordering,
      flags: None,
      spatial_position_gr: Some(spatial_position_gr),
      order_children_by: None,
      spatial_width_gr: Some(spatial_width_gr),
      spatial_height_gr: Some(spatial_height_gr),
      title: None,
      url: None,
      urls: None,
      emoji: None,
      icon_mode: None,
      inline_marks: None,
      link_to: None,
      table_columns: None,
      number_of_visible_columns: None,
      original_creation_date: None,
      mime_type: None,
      file_size_bytes: None,
      document_width_bl: None,
      document_show_title: None,
      permission_flags: None,
      inner_spatial_width_gr: None,
      list_width_gr: None,
      natural_aspect: None,
      background_color_index: None,
      arrange_algorithm: None,
      default_popup_position_gr: None,
      default_popup_width_gr: None,
      popup_position_gr: None,
      popup_width_gr: None,
      default_cell_popup_position_norm: None,
      default_cell_popup_width_norm: None,
      cell_popup_position_norm: None,
      cell_popup_width_norm: None,
      grid_number_of_columns: None,
      grid_cell_aspect: None,
      doc_width_bl: None,
      justified_row_aspect: None,
      calendar_day_row_height_bl: None,
      saved_page_settings: None,
      saved_table_settings: None,
      text: None,
      image_size_px: None,
      thumbnail: None,
      rating: None,
      rating_type: None,
      divider_direction: Some(divider_direction),
      work: None,
      work_execution: None,
    }
  }

  pub fn new_page(
    parent_id: Option<&Uid>,
    ordering: Vec<u8>,
    spatial_position_gr: Vector<i64>,
    spatial_width_gr: i64,
    relationship: RelationshipToParent,
    title: &str,
    order_children_by: &str,
    background_color_index: i64,
    permission_flags: i64,
    flags: i64,
    natural_aspect: f64,
    inner_spatial_width_gr: i64,
    arrange_algorithm: ArrangeAlgorithm,
    grid_number_of_columns: i64,
    grid_cell_aspect: f64,
    doc_width_bl: i64,
    justified_row_aspect: f64,
    calendar_day_row_height_bl: f64,
    table_columns: Vec<TableColumn>,
    number_of_visible_columns: i64,
  ) -> Item {
    let inner_spatial_width_br = inner_spatial_width_gr / GRID_SIZE;
    let inner_spatial_height_br: i64 = (inner_spatial_width_br as f64 / natural_aspect) as i64;
    let default_popup_width_gr = (inner_spatial_width_br / 2) * GRID_SIZE;
    let default_popup_position_gr = Vector {
      x: (inner_spatial_width_br / 2) * GRID_SIZE,
      y: ((inner_spatial_height_br as f64 * 0.4) as i64) * GRID_SIZE,
    };

    Item {
      item_type: ItemType::Page,
      owner_id: EMPTY_UID.to_owned(),
      id: new_uid(),
      object_version_id: None,
      parent_id: parent_id.map(|id| id.to_owned()),
      relationship_to_parent: relationship,
      group_id: None,
      field: None,
      pinned_to: None,
      creation_date: unix_now_secs_i64().unwrap(),
      last_modified_date: unix_now_secs_i64().unwrap(),
      datetime: unix_now_secs_i64().unwrap(),
      end_datetime: None,
      ordering,
      order_children_by: Some(order_children_by.to_owned()),
      spatial_position_gr: Some(spatial_position_gr),
      spatial_width_gr: Some(spatial_width_gr),
      spatial_height_gr: None,
      title: Some(title.to_owned()),
      flags: Some(flags),
      permission_flags: Some(permission_flags),
      background_color_index: Some(background_color_index),
      natural_aspect: Some(natural_aspect),
      inner_spatial_width_gr: Some(inner_spatial_width_gr),
      list_width_gr: Some(table_columns.first().map(|column| column.width_gr).unwrap_or(480)),
      arrange_algorithm: Some(arrange_algorithm),
      default_popup_position_gr: Some(default_popup_position_gr),
      default_popup_width_gr: Some(default_popup_width_gr),
      grid_number_of_columns: Some(grid_number_of_columns),
      grid_cell_aspect: Some(grid_cell_aspect),
      doc_width_bl: Some(doc_width_bl),
      justified_row_aspect: Some(justified_row_aspect),
      calendar_day_row_height_bl: Some(calendar_day_row_height_bl),
      saved_page_settings: None,
      saved_table_settings: None,
      table_columns: Some(table_columns),
      number_of_visible_columns: Some(number_of_visible_columns),

      url: None,
      urls: None,
      emoji: None,
      icon_mode: None,
      inline_marks: None,
      link_to: None,
      original_creation_date: None,
      mime_type: None,
      file_size_bytes: None,
      document_width_bl: None,
      document_show_title: None,
      popup_position_gr: None,
      popup_width_gr: None,
      default_cell_popup_position_norm: None,
      default_cell_popup_width_norm: None,
      cell_popup_position_norm: None,
      cell_popup_width_norm: None,
      text: None,
      image_size_px: None,
      thumbnail: None,
      rating: None,
      rating_type: None,
      divider_direction: None,
      work: None,
      work_execution: None,
    }
  }

  /// Computes a hash of the item including only properties relevant for the item type
  pub fn hash(&self) -> Uid {
    let mut hashes = Vec::new();

    // Base properties (always included)
    hashes.push(hash_string_to_uid(self.item_type.as_str()));
    hashes.push(hash_string_to_uid(&self.id));
    hashes.push(hash_string_to_uid(&self.owner_id));
    if let Some(parent_id) = &self.parent_id {
      hashes.push(hash_string_to_uid(parent_id));
    } else {
      hashes.push(hash_string_to_uid("00000000000000000000000000000000"));
    }
    hashes.push(hash_string_to_uid(self.relationship_to_parent.as_str()));
    if let Some(field) = &self.field {
      hashes.push(hash_string_to_uid(&format!("field:{field}")));
    }
    if let Some(group_id) = &self.group_id {
      hashes.push(hash_string_to_uid(group_id));
    }
    if let Some(pinned_to) = self.pinned_to {
      hashes.push(hash_string_to_uid(pinned_to.as_str()));
    }
    hashes.push(hash_i64_to_uid(self.creation_date));
    hashes.push(hash_i64_to_uid(self.last_modified_date));
    hashes.push(hash_i64_to_uid(self.datetime));
    if let Some(end_datetime) = self.end_datetime {
      hashes.push(hash_i64_to_uid(end_datetime));
    }
    hashes.push(hash_u8_vec_to_uid(&self.ordering));

    // Container properties
    if is_container_item_type(self.item_type) {
      if let Some(order_children_by) = &self.order_children_by {
        if !order_children_by.is_empty() {
          hashes.push(hash_string_to_uid(order_children_by));
        }
      }
    }

    // Positionable properties
    if is_positionable_type(self.item_type) {
      if let Some(spatial_position_gr) = &self.spatial_position_gr {
        let pos_str = format!("{},{}", spatial_position_gr.x, spatial_position_gr.y);
        hashes.push(hash_string_to_uid(&pos_str));
      }
    }

    // X-sizeable properties
    if is_x_sizeable_item_type(self.item_type) || is_link_item(self) {
      if let Some(spatial_width_gr) = self.spatial_width_gr {
        hashes.push(hash_i64_to_uid(spatial_width_gr));
      }
    }

    // Y-sizeable properties
    if is_y_sizeable_item_type(self.item_type) || is_link_item(self) || self.item_type == ItemType::Note {
      if let Some(spatial_height_gr) = self.spatial_height_gr {
        hashes.push(hash_i64_to_uid(spatial_height_gr));
      }
    }

    // Titled properties
    if is_titled_item_type(self.item_type) {
      if let Some(title) = &self.title {
        if !title.is_empty() {
          hashes.push(hash_string_to_uid(title));
        }
      }
    }

    // Data properties
    if is_data_item_type(self.item_type) {
      if let Some(original_creation_date) = self.original_creation_date {
        hashes.push(hash_i64_to_uid(original_creation_date));
      }
      if let Some(mime_type) = &self.mime_type {
        if !mime_type.is_empty() {
          hashes.push(hash_string_to_uid(mime_type));
        }
      }
      if let Some(file_size_bytes) = self.file_size_bytes {
        hashes.push(hash_i64_to_uid(file_size_bytes));
      }
    }

    // Text document view properties
    if self.item_type == ItemType::Text {
      if let Some(document_width_bl) = self.document_width_bl {
        hashes.push(hash_i64_to_uid(document_width_bl));
      }
      if let Some(document_show_title) = self.document_show_title {
        hashes.push(hash_i64_to_uid(if document_show_title { 1 } else { 0 }));
      }
    }

    // Tabular properties
    if is_tabular_item_type(self.item_type) {
      if let Some(table_columns) = &self.table_columns {
        hashes.push(hash_string_to_uid(&json::table_columns_to_array(table_columns).to_string()));
      }
      if let Some(number_of_visible_columns) = self.number_of_visible_columns {
        hashes.push(hash_i64_to_uid(number_of_visible_columns));
      }
    }

    // Flags properties
    if is_flags_item_type(self.item_type) {
      if let Some(flags) = self.flags {
        hashes.push(hash_i64_to_uid(flags));
      }
    }

    // Permission flags properties
    if is_permission_flags_item_type(self.item_type) {
      if let Some(permission_flags) = self.permission_flags {
        hashes.push(hash_i64_to_uid(permission_flags));
      }
    }

    // Colorable properties
    if is_colorable_item_type(self.item_type) {
      if let Some(background_color_index) = self.background_color_index {
        hashes.push(hash_i64_to_uid(background_color_index));
      }
    }

    // Aspect properties
    if is_aspect_item_type(self.item_type) {
      if let Some(natural_aspect) = self.natural_aspect {
        hashes.push(hash_f64_to_uid(natural_aspect));
      }
    }

    // Page-specific properties
    if self.item_type == ItemType::Page {
      if let Some(inner_spatial_width_gr) = self.inner_spatial_width_gr {
        hashes.push(hash_i64_to_uid(inner_spatial_width_gr));
      }
      if let Some(list_width_gr) = self.list_width_gr {
        hashes.push(hash_i64_to_uid(list_width_gr));
      }
      if let Some(arrange_algorithm) = &self.arrange_algorithm {
        // Note: arrange_algorithm is an enum, not a string, so no empty check needed
        hashes.push(hash_string_to_uid(arrange_algorithm.as_str()));
      }
      if let Some(default_popup_position_gr) = &self.default_popup_position_gr {
        let pos_str = format!("{},{}", default_popup_position_gr.x, default_popup_position_gr.y);
        hashes.push(hash_string_to_uid(&pos_str));
      }
      if let Some(default_popup_width_gr) = self.default_popup_width_gr {
        hashes.push(hash_i64_to_uid(default_popup_width_gr));
      }
      if let Some(popup_position_gr) = &self.popup_position_gr {
        let pos_str = format!("{},{}", popup_position_gr.x, popup_position_gr.y);
        hashes.push(hash_string_to_uid(&pos_str));
      }
      if let Some(popup_width_gr) = self.popup_width_gr {
        hashes.push(hash_i64_to_uid(popup_width_gr));
      }
      if let Some(default_cell_popup_position_norm) = &self.default_cell_popup_position_norm {
        let pos_str = format!("{},{}", default_cell_popup_position_norm.x, default_cell_popup_position_norm.y);
        hashes.push(hash_string_to_uid(&pos_str));
      }
      if let Some(default_cell_popup_width_norm) = self.default_cell_popup_width_norm {
        hashes.push(hash_f64_to_uid(default_cell_popup_width_norm));
      }
      if let Some(cell_popup_position_norm) = &self.cell_popup_position_norm {
        let pos_str = format!("{},{}", cell_popup_position_norm.x, cell_popup_position_norm.y);
        hashes.push(hash_string_to_uid(&pos_str));
      }
      if let Some(cell_popup_width_norm) = self.cell_popup_width_norm {
        hashes.push(hash_f64_to_uid(cell_popup_width_norm));
      }
      if let Some(grid_number_of_columns) = self.grid_number_of_columns {
        hashes.push(hash_i64_to_uid(grid_number_of_columns));
      }
      if let Some(grid_cell_aspect) = self.grid_cell_aspect {
        hashes.push(hash_f64_to_uid(grid_cell_aspect));
      }
      if let Some(doc_width_bl) = self.doc_width_bl {
        hashes.push(hash_i64_to_uid(doc_width_bl));
      }
      if let Some(justified_row_aspect) = self.justified_row_aspect {
        hashes.push(hash_f64_to_uid(justified_row_aspect));
      }
      if let Some(calendar_day_row_height_bl) = self.calendar_day_row_height_bl {
        hashes.push(hash_f64_to_uid(calendar_day_row_height_bl));
      }
    }

    // Note-specific properties
    if self.item_type == ItemType::Note {
      if let Some(urls) = &self.urls {
        for url in urls {
          hashes.push(hash_i64_to_uid(url.start));
          hashes.push(hash_i64_to_uid(url.end));
          hashes.push(hash_string_to_uid(&url.url));
        }
      }
      if let Some(inline_marks) = &self.inline_marks {
        for value in inline_marks {
          hashes.push(hash_i64_to_uid(*value));
        }
      }
    }

    // Note/File/Password icon properties
    if self.item_type == ItemType::Note
      || self.item_type == ItemType::File
      || self.item_type == ItemType::Text
      || self.item_type == ItemType::Password
    {
      if let Some(icon_mode) = &self.icon_mode {
        hashes.push(hash_string_to_uid(icon_mode.as_str()));
      }
      if let Some(emoji) = &self.emoji {
        if !emoji.is_empty() {
          hashes.push(hash_string_to_uid(emoji));
        }
      }
    }

    // Password-specific properties
    if self.item_type == ItemType::Password {
      if let Some(text) = &self.text {
        if !text.is_empty() {
          hashes.push(hash_string_to_uid(text));
        }
      }
    }

    // Image-specific properties
    if self.item_type == ItemType::Image {
      if let Some(image_size_px) = &self.image_size_px {
        let size_str = format!("{},{}", image_size_px.w, image_size_px.h);
        hashes.push(hash_string_to_uid(&size_str));
      }
      if let Some(thumbnail) = &self.thumbnail {
        if !thumbnail.is_empty() {
          hashes.push(hash_string_to_uid(thumbnail));
        }
      }
    }

    // Rating-specific properties
    if self.item_type == ItemType::Rating {
      if let Some(rating) = self.rating {
        hashes.push(hash_i64_to_uid(rating));
      }
      if let Some(rating_type) = &self.rating_type {
        hashes.push(hash_string_to_uid(rating_type.as_str()));
      }
    }

    // Divider-specific properties
    if self.item_type == ItemType::Divider {
      if let Some(divider_direction) = &self.divider_direction {
        hashes.push(hash_string_to_uid(divider_direction.as_str()));
      }
    }

    // Work-specific properties
    if let Some(work) = &self.work {
      if let Ok(work) = work::work_fields_hash_string(work) {
        hashes.push(hash_string_to_uid(&work));
      }
    }

    // Link-specific properties
    if self.item_type == ItemType::Link {
      if let Some(link_to) = &self.link_to {
        if !link_to.is_empty() {
          hashes.push(hash_string_to_uid(link_to));
        }
      }
    }
    // Combine all hashes
    let hash_refs: Vec<&Uid> = hashes.iter().collect();
    combine_hashes(&hash_refs)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn query_item() -> Item {
    let mut item =
      Item::new_query(&new_uid(), vec![128], Vector { x: 0, y: 0 }, 4 * GRID_SIZE, RelationshipToParent::Child);
    item.owner_id = new_uid();
    item
  }

  #[test]
  fn object_version_is_log_only_and_survives_later_edits() {
    let mut replay = query_item();
    let api = replay.to_api_json().unwrap();
    assert!(!replay.to_json().unwrap().contains_key(OBJECT_VERSION_ID_FIELD));
    for version in [1, 3, u32::MAX] {
      let mut next = replay.clone();
      next.object_version_id = Some(version);
      let update = Item::create_json_update(&replay, &next).unwrap();
      assert_eq!(update.len(), 3);
      assert_eq!(update[OBJECT_VERSION_ID_FIELD], version);
      replay.apply_json_update(&update).unwrap();
      assert_eq!(replay.object_version_id, Some(version));
      assert_eq!(replay.to_api_json().unwrap(), api);
      let full = replay.to_json().unwrap();
      assert_eq!(Item::from_json(&full).unwrap().object_version_id, Some(version));
      assert!(Item::from_api_json(&full).is_err());
    }
    let mut renamed = replay.clone();
    renamed.title = Some("After publication".into());
    let update = Item::create_json_update(&replay, &renamed).unwrap();
    assert!(!update.contains_key(OBJECT_VERSION_ID_FIELD));
    replay.apply_json_update(&update).unwrap();
    assert_eq!(replay.object_version_id, Some(u32::MAX));
  }

  #[test]
  fn object_version_rejects_invalid_values_types_and_regressions() {
    let mut query = query_item();
    for bad in serde_json::json!([0, -1, 4294967296_u64, 1.5, "1", null, true]).as_array().unwrap() {
      let mut entry = query.to_json().unwrap();
      entry.insert(OBJECT_VERSION_ID_FIELD.into(), bad.clone());
      assert!(Item::from_json(&entry).is_err(), "{bad}");
      let update = Map::from_iter([(OBJECT_VERSION_ID_FIELD.to_owned(), bad.clone())]);
      assert!(query.apply_json_update(&update).is_err(), "{bad}");
    }
    let mut work = work_item();
    let mut entry = work.to_json().unwrap();
    entry.insert(OBJECT_VERSION_ID_FIELD.into(), 1.into());
    assert!(Item::from_json(&entry).is_err());
    let update = Map::from_iter([(OBJECT_VERSION_ID_FIELD.to_owned(), 1.into())]);
    assert!(work.apply_json_update(&update).is_err());
    work.object_version_id = Some(1);
    assert!(work.to_json().is_err());
    query.object_version_id = Some(0);
    assert!(query.to_json().is_err());
    query.object_version_id = Some(2);
    assert!(query.apply_json_update(&update).is_err());
    let mut stale = query.clone();
    for version in [Some(1), None] {
      stale.object_version_id = version;
      assert!(Item::create_json_update(&query, &stale).is_err());
    }
  }

  #[test]
  fn query_item_without_title_loads_with_empty_title() {
    let mut map = to_json(&query_item()).unwrap();
    map.remove("title");
    assert_eq!(from_json(&map).unwrap().title.as_deref(), Some(""));
  }

  #[test]
  fn query_item_title_round_trips_and_updates() {
    let old = query_item();
    let mut new = old.clone();
    new.title = Some("Rust lifetimes".to_owned());
    assert_eq!(from_json(&to_json(&new).unwrap()).unwrap().title.as_deref(), Some("Rust lifetimes"));
    let update = Item::create_json_update(&old, &new).unwrap();
    assert_eq!(update.get("title"), Some(&Value::String("Rust lifetimes".to_owned())));
  }

  fn work_item() -> Item {
    let mut item = Item::new_work(
      &new_uid(),
      vec![128],
      Vector { x: 0, y: 0 },
      4 * GRID_SIZE,
      RelationshipToParent::Attachment,
      WorkFields::default(),
    );
    item.owner_id = new_uid();
    item
  }

  #[test]
  fn standalone_work_item_round_trips_with_its_definition_and_run() {
    use work::*;
    let mut item = work_item();
    item.title = Some("Questions".to_owned());
    item.work = Some(WorkFields {
      archetype_id: None,
      instruction: Some("List the questions an investor would ask.".to_owned()),
      answer: Some(WorkAnswer {
        answer_type: WorkAnswerType::Table,
        columns: Some(vec!["Question".to_owned(), "Asked by".to_owned()]),
        allow_irrelevant: true,
      }),
      inputs: Some(vec![
        WorkInput::Attached,
        WorkInput::ChildrenField { container_id: new_uid(), field: "Questions".to_owned() },
      ]),
      model: Some(WorkModel { backend: "gpu-tools".to_owned(), model: "default".to_owned(), reasoning_effort: None }),
      run: Some(WorkRun {
        status: WorkStatus::Done,
        error: None,
        ran_at: Some(1_700_000_000),
        ran_with: Some(vec![WorkRead { id: new_uid(), stamp: Some("0123456789abcdef".to_owned()) }]),
        recipe: Some("fedcba9876543210".to_owned()),
        model: None,
      }),
      recipe: false,
      sources_changed: true,
      tools: vec!["web".to_owned()],
    });
    let map = to_json(&item).unwrap();
    assert_eq!(
      map.get("workAnswer"),
      Some(&serde_json::json!({"type": "table", "columns": ["Question", "Asked by"], "allowIrrelevant": true}))
    );
    let read = from_json(&map).unwrap();
    assert_eq!(read.work, item.work);
    assert_eq!(read.title.as_deref(), Some("Questions"));
    assert_eq!(read.hash(), item.hash());
  }

  #[test]
  fn work_item_with_nothing_set_round_trips() {
    let item = work_item();
    let map = to_json(&item).unwrap();
    for field in work::WORK_JSON_FIELDS {
      assert!(!map.contains_key(field), "{field} written when unset");
    }
    assert_eq!(from_json(&map).unwrap().work, Some(WorkFields::default()));
  }

  #[test]
  fn work_fields_update_switches_between_standalone_and_inherited() {
    let mut standalone = work_item();
    standalone.work.as_mut().unwrap().instruction = Some("Summarize.".to_owned());
    let archetype = new_uid();
    let mut instance = standalone.clone();
    instance.work = Some(WorkFields { archetype_id: Some(archetype.clone()), ..Default::default() });

    let update = Item::create_json_update(&standalone, &instance).unwrap();
    assert_eq!(update.get("archetypeId"), Some(&Value::String(archetype)));
    assert_eq!(update.get("instruction"), Some(&Value::Null));
    assert!(!update.contains_key("workAnswer"));
    let mut applied = standalone.clone();
    applied.apply_json_update(&update).unwrap();
    assert_eq!(applied.work, instance.work);

    let reverse = Item::create_json_update(&instance, &standalone).unwrap();
    assert_eq!(reverse.get("instruction"), Some(&Value::String("Summarize.".to_owned())));
    assert_eq!(reverse.get("archetypeId"), Some(&Value::Null));
    applied.apply_json_update(&reverse).unwrap();
    assert_eq!(applied.work, standalone.work);
  }

  #[test]
  fn work_item_hash_follows_its_run() {
    use work::*;
    let old = work_item();
    let mut new = old.clone();
    new.work.as_mut().unwrap().run =
      Some(WorkRun { status: WorkStatus::Queued, error: None, ran_at: None, ran_with: None, recipe: None, model: None });
    assert_ne!(old.hash(), new.hash());
  }

  #[test]
  fn work_fields_are_refused_on_other_items() {
    let mut map = to_json(&query_item()).unwrap();
    map.insert(String::from("instruction"), Value::String("x".to_owned()));
    assert!(from_json(&map).is_err());

    let mut item = query_item();
    let mut update = Map::new();
    update.insert(String::from("workRun"), serde_json::json!({"status": "queued"}));
    assert!(item.apply_json_update(&update).is_err());
  }

  #[test]
  fn work_item_needs_a_width_and_title() {
    let mut map = to_json(&work_item()).unwrap();
    map.remove("spatialWidthGr");
    assert!(from_json(&map).is_err());
    let mut map = to_json(&work_item()).unwrap();
    map.remove("title");
    assert!(from_json(&map).is_err());
  }

  #[test]
  fn pinned_to_round_trips_updates_and_clears() {
    let old = query_item();
    assert!(!to_json(&old).unwrap().contains_key("pinnedTo"));

    let mut pinned = old.clone();
    pinned.pinned_to = Some(PinnedTo::Bottom);
    assert_eq!(from_json(&to_json(&pinned).unwrap()).unwrap().pinned_to, Some(PinnedTo::Bottom));
    let update = Item::create_json_update(&old, &pinned).unwrap();
    assert_eq!(update.get("pinnedTo"), Some(&Value::String("bottom".to_owned())));
    let mut applied = old.clone();
    applied.apply_json_update(&update).unwrap();
    assert_eq!(applied.pinned_to, Some(PinnedTo::Bottom));

    let clear = Item::create_json_update(&pinned, &old).unwrap();
    assert_eq!(clear.get("pinnedTo"), Some(&Value::Null));
    applied.apply_json_update(&clear).unwrap();
    assert_eq!(applied.pinned_to, None);
  }

  #[test]
  fn pinned_to_is_rejected_unless_child_or_valid() {
    let mut map = to_json(&query_item()).unwrap();
    map.insert(String::from("pinnedTo"), Value::String("middle".to_owned()));
    assert!(from_json(&map).is_err());

    map.insert(String::from("pinnedTo"), Value::String("top".to_owned()));
    map.insert(String::from("relationshipToParent"), Value::String("attachment".to_owned()));
    assert!(from_json(&map).is_err());

    let mut item = query_item();
    item.pinned_to = Some(PinnedTo::Top);
    let mut update = Map::new();
    update.insert(String::from("relationshipToParent"), Value::String("attachment".to_owned()));
    assert!(item.apply_json_update(&update).is_err());
  }
}

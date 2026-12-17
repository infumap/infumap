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

//! Pages, tables, composites, groups and notes as bounded text fragments for the chat tools, and the lines that
//! show search tool hits.
//!
//! Containers and notes change whenever the user edits them, so their fragments are built on demand from the
//! live database and never stored. A note's fragments are its text split at paragraph, line, sentence or word
//! boundaries. A container is first rendered under the database lock into units: blocks that are never split
//! across fragments unless one alone exceeds the budget, such as a table row, a composite, a group or a top-level
//! item. Stored fragment counts for files and images are read outside the lock, then the units are packed into
//! fragments in order. Child pages and nested tables are one-line references, so rendering never descends into
//! them. Spatial pages give each child's position and size, and calendar pages its day.
//!
//! A group is not an item but the id shared by two or more children of a page. It is listed as a unit of its page
//! and can be read on its own, as its members laid out the way its page lays them out.
//!
//! A search hit is shown as the record it belongs to: a table row with its cells, or an item with links to its
//! attachments. Its listing says which page or table lists it, in which fragment and group, so the result can
//! link everything from that container down.

use super::*;
use crate::ai::fragment::read_item_fragment_metadata;
use crate::web::routes::command::scope::{ResolvedScope, readable, resolve_content};
use crate::web::routes::command::search::{normalized_search_terms, sentence_matches_query_terms};
use futures_util::{StreamExt, stream};
use infusdk::item::sort_order::{SortKey, SortOrder, SortValue, compare_sort_values, item_sort_value};
use infusdk::item::table_row::{RowCell, TableRow};
use infusdk::item::{NoteFlags, NoteUrl, TableFlags};

/// Body text per fragment, excluding its header. The same budget infumap_get_fragment applies to documents.
const FRAGMENT_MAX_CHARS: usize = CHAT_FRAGMENT_TOOL_DEFAULT_MAX_CHARS;
/// Notes outside document pages are cut here; their full text is read as fragments of the note.
const NOTE_INLINE_MAX_CHARS: usize = 600;
const CELL_MAX_CHARS: usize = 200;
const LABEL_MAX_CHARS: usize = 80;
/// A note too long to be its own link label is linked by its start: in a container, where the body then repeats it,
/// and as an attachment in a search result.
const NOTE_LABEL_MAX_CHARS: usize = 40;
const BREADCRUMB_TITLE_MAX_CHARS: usize = 60;
const MAX_DEPTH: usize = 64;
pub(super) const MAX_PLACEMENTS: usize = 50_000;
/// A table row shown as a search result is cut here.
const ROW_LISTING_MAX_CHARS: usize = 300;
/// A note shown as a search result is cut here; its full text is read as fragments of the note.
const HIT_NOTE_MAX_CHARS: usize = 160;
/// A search result shows this many of its item's attachments, each cut to a short label.
const HIT_ATTACHMENTS_MAX: usize = 4;
/// A search result shows this many of the places that link to its item, the most recently changed first, and this
/// many for each page above it.
const HIT_BACKLINKS_MAX: usize = 3;
const HIT_ANCESTOR_BACKLINKS_MAX: usize = 2;
const NOTE_INLINE_MARK_BOLD: i64 = 0x001;
const NOTE_INLINE_MARK_ITALIC: i64 = 0x002;

/// What the chat tools may read: the user's readable items, limited to the chat's scope if it has one, and what the
/// user gave the chat whatever its scope (see `grant::Grant`).
pub(in crate::web::routes::command) struct Access<'a> {
  pub user_id: &'a str,
  pub scope: Option<&'a ResolvedScope>,
  /// What a chat run was given, readable outside its scope with what is directly on it. None outside chat runs.
  pub granted: Option<&'a HashSet<Uid>>,
}

impl Access<'_> {
  pub fn restricted(&self) -> bool {
    self.scope.is_some() || self.granted.is_some()
  }

  /// Whether `item` may be read, or listed where it is. A page directly on something granted is listed, but its
  /// contents are not readable unless it is granted too (`can_read_contents`): the grant reaches as far as writes do.
  pub fn can_read(&self, db: &Db, item: &Item) -> bool {
    self.allowed(db, item)
      && (self.in_scope(db, item)
        || self.granted_holds(db, item)
        || (item.item_type == ItemType::Page
          && item
            .parent_id
            .as_ref()
            .and_then(|id| db.item.get(id).ok())
            .is_some_and(|parent| self.granted_holds(db, parent))))
  }

  /// Whether what is in a container may be read: it is in scope, or on something granted.
  pub fn can_read_contents(&self, db: &Db, container: &Item) -> bool {
    self.allowed(db, container) && (self.in_scope(db, container) || self.granted_holds(db, container))
  }

  fn allowed(&self, db: &Db, item: &Item) -> bool {
    readable(item, self.user_id) && !crate::ai::search_eligibility::is_in_trash(db, item)
  }

  fn in_scope(&self, db: &Db, item: &Item) -> bool {
    self.scope.is_none_or(|scope| scope.contains(db, item))
  }

  fn granted_holds(&self, db: &Db, item: &Item) -> bool {
    self.granted.is_some_and(|granted| super::grant::holds(granted, db, item))
  }

  /// The item a placement displays. A link whose target is outside the scope has no content.
  pub fn content<'a>(&self, db: &'a Db, item: &'a Item) -> Option<&'a Item> {
    resolve_content(db, item, self.user_id).filter(|content| self.can_read(db, content))
  }
}

/// Ancestors are only checked for ownership, not scope. An excluded item's descendants are all excluded, so an
/// in-scope container never has an excluded ancestor; ancestors above an include root are shown for navigation.
fn ancestors<'a>(db: &'a Db, item: &'a Item, user_id: &str) -> InfuResult<Vec<&'a Item>> {
  let mut result = Vec::new();
  let mut seen = HashSet::from([&item.id]);
  let mut current = item;
  while let Some(parent_id) = current.parent_id.as_ref() {
    if is_empty_uid(parent_id) {
      break;
    }
    current = db.item.get(parent_id).map_err(|_| "Could not read page hierarchy.")?;
    if !readable(current, user_id) {
      return Err("Page was not found.".into());
    }
    if !seen.insert(&current.id) || result.len() >= MAX_DEPTH {
      return Err("Page hierarchy is cyclic or too deep.".into());
    }
    result.push(current);
  }
  result.reverse();
  Ok(result)
}

pub(super) struct ContainerFragment {
  pub text: String,
  /// The units in this fragment, in order. A unit split across fragments appears in each with its part of the text.
  pub units: Vec<FragmentUnit>,
}

pub(super) struct FragmentUnit {
  /// Placements rendered in the unit: a child with its attachments, or a composite or group with its members.
  pub item_ids: Vec<Uid>,
}

/// A table row on one line, with the placements rendered in it: the row item first, then its cells.
pub(super) struct Row {
  pub item_ids: Vec<Uid>,
  pub text: String,
}

pub(super) struct ContainerFragments {
  pub fragments: Vec<ContainerFragment>,
  pub rows: Vec<Row>,
}

impl ContainerFragments {
  /// The first fragment that renders the placement.
  pub fn fragment_of(&self, item_id: &Uid) -> Option<usize> {
    self.fragments.iter().position(|fragment| fragment.units.iter().any(|unit| unit.item_ids.contains(item_id)))
  }

  /// The table row rendering the placement.
  pub fn row_of(&self, item_id: &Uid) -> Option<&Row> {
    self.rows.iter().find(|row| row.item_ids.contains(item_id))
  }
}

/// How the search tool shows a hit: the page or table whose fragments list it, and the hit as text.
pub(super) struct HitListing {
  /// The listing container, when it is readable and in the scope.
  pub container_id: Option<Uid>,
  /// The container fragment listing the hit.
  pub container_fragment: usize,
  /// The group in the container that the hit belongs to, or that the item holding it does.
  pub group_id: Option<Uid>,
  /// The item `text` stands for: the hit, or for a table cell, its row, whose cells hold the cell's text.
  pub subject_id: Uid,
  /// The subject on one line: a table row with its cells, or else a linked label saying what the item is.
  pub text: String,
  /// " (linked from …)" for the pages above the subject that are linked from elsewhere, keyed by page id.
  pub ancestor_backlinks: HashMap<Uid, String>,
  /// How the steps above the subject that are attachments are shown, keyed by item id.
  pub ancestor_marks: HashMap<Uid, PathMark>,
}

/// How a location path shows a step that is an attachment, which a weak model would otherwise take for a folder: the
/// item holding it says what it is, a table row as "(row)", and an attachment outside a table follows "attached: ".
#[derive(Clone, Default, PartialEq, Debug)]
pub(super) struct PathMark {
  pub prefix: &'static str,
  pub suffix: String,
}

/// Marks for the attachment steps of `chain`, outermost first.
fn attachment_marks(chain: &[&Item]) -> HashMap<Uid, PathMark> {
  let mut marks = HashMap::<Uid, PathMark>::new();
  for index in 1..chain.len() {
    if chain[index].relationship_to_parent != RelationshipToParent::Attachment {
      continue;
    }
    let holder = chain[index - 1];
    // A table listing includes the row and its attachments together.
    let row = index >= 2 && is_tabular(chain[index - 2]);
    marks.entry(holder.id.clone()).or_default().suffix =
      if row { " (row)".to_owned() } else { format!(" ({})", holder.item_type.as_str()) };
    if !row {
      marks.entry(chain[index].id.clone()).or_default().prefix = "attached: ";
    }
  }
  marks
}

/// Listings for search hits, keyed by hit id, rendering each container once. A hit that is gone or that the chat
/// cannot read has no listing.
pub(super) async fn hit_listings(
  db: &Arc<tokio::sync::Mutex<Db>>,
  access: &Access<'_>,
  item_ids: &[Uid],
  search_text: &str,
) -> HashMap<Uid, HitListing> {
  let (labels, mut placements, data_dir, data_item_ids, container_item_ids) = {
    let db = db.lock().await;
    let home_page_id = db.user.get(&access.user_id.to_owned()).map(|user| user.home_page_id.clone());
    let mut renderer = Renderer::new(&db, access);
    renderer.search_labels = true;
    renderer.query_terms = normalized_search_terms(search_text);
    let mut labels = Vec::new();
    let mut placements = HashMap::new();
    for item_id in item_ids {
      let Ok(item) = db.item.get(item_id) else {
        continue;
      };
      if !access.can_read(&db, item) {
        continue;
      }
      // A cell is part of its row, so a hit on a cell shows the row. Any other attachment is its own result, after
      // the item it is attached to, so its snippet sits beside it.
      let parent = (item.relationship_to_parent == RelationshipToParent::Attachment)
        .then(|| db.item.get(item.parent_id.as_ref()?).ok())
        .flatten()
        .filter(|parent| access.can_read(&db, parent))
        .filter(|parent| parent.parent_id.as_ref().and_then(|id| db.item.get(id).ok()).is_some_and(is_tabular));
      let (subject_id, content) = match parent {
        Some(parent) => (parent.id.clone(), Some(parent)),
        None => (item_id.clone(), access.content(&db, item)),
      };
      let Some(label) = content.and_then(|content| renderer.record_label(content).ok()) else {
        continue;
      };
      let placement = listing_placement(&db, item);
      if let Some((container, child)) = placement {
        let group_id = child
          .group_id
          .as_ref()
          .filter(|group_id| group_members(&db, access, group_id).is_some_and(|(page, _)| page.id == container.id));
        // An item's day on a calendar page is where the page shows it, so its result carries it too.
        let date = (Layout::of(container) == Layout::Calendar).then(|| calendar_prefix(child));
        placements.insert(item_id.clone(), (container.id.clone(), group_id.cloned(), date, child.id.clone()));
      }
      let subject = parent.unwrap_or(item);
      let mut chain = ancestors(&db, subject, access.user_id).unwrap_or_default();
      chain.push(subject);
      let ancestor_marks = attachment_marks(&chain);
      let mut label = label;
      if let Some(name) = &subject.field {
        label.0.insert(0, Piece::Text(field_label(name)));
      }
      if let Some(mark) = ancestor_marks.get(&subject.id).filter(|mark| !mark.prefix.is_empty()) {
        label.0.insert(0, Piece::Text(mark.prefix.to_owned()));
      }
      let (backlinks, ancestor_backlinks) = match home_page_id.as_ref() {
        Some(home_page_id) => renderer.record_backlinks(item, subject, home_page_id),
        None => (Pieces::default(), Vec::new()),
      };
      labels.push((item_id.clone(), subject_id, label, backlinks, ancestor_backlinks, ancestor_marks));
    }
    (labels, placements, db.item.data_dir().to_owned(), renderer.data_item_ids, renderer.container_item_ids)
  };
  let mut counts = data_fragment_counts(&data_dir, access.user_id, &data_item_ids).await;
  let mut rendered = HashMap::new();
  for container_id in placements.values().map(|(container_id, ..)| container_id).chain(&container_item_ids) {
    if !rendered.contains_key(container_id) {
      rendered.insert(container_id.clone(), container_fragments(db, access, container_id, false).await.ok());
    }
  }
  // Rendered as infumap_get_fragment renders them, so the counts agree with what reading them gives.
  for container_id in &container_item_ids {
    if let Some(fragments) = rendered.get(container_id).and_then(Option::as_ref) {
      counts.insert(container_id.clone(), fragments.fragments.len());
    }
  }
  labels
    .into_iter()
    .map(|(item_id, subject_id, label, backlinks, ancestor_backlinks, ancestor_marks)| {
      let text = label.render(&counts);
      let ancestor_backlinks =
        ancestor_backlinks.into_iter().map(|(ancestor_id, pieces)| (ancestor_id, pieces.render(&counts))).collect();
      let mut listing = HitListing {
        container_id: None,
        container_fragment: 0,
        group_id: None,
        subject_id,
        text,
        ancestor_backlinks,
        ancestor_marks,
      };
      let placement = placements.remove(&item_id);
      let fragments = placement.as_ref().and_then(|(container_id, ..)| rendered.get(container_id)?.as_ref());
      // Document pages do not render attachments, so an attachment is located by the child of the container holding it.
      let child_id = placement.as_ref().map(|(.., child_id)| child_id);
      let ordinal = fragments.and_then(|fragments| {
        fragments.fragment_of(&item_id).or_else(|| child_id.and_then(|child_id| fragments.fragment_of(child_id)))
      });
      if let (Some((container_id, group_id, date, _)), Some(fragments), Some(ordinal)) = (placement, fragments, ordinal)
      {
        listing.container_id = Some(container_id);
        listing.container_fragment = ordinal;
        listing.group_id = group_id;
        // A row's cells are part of the record, so a row or cell hit is shown as the whole row.
        if let Some(row) = fragments.row_of(&item_id) {
          let (text, truncated) = excerpt(&row.text, ROW_LISTING_MAX_CHARS);
          listing.subject_id = row.item_ids[0].clone();
          listing.text = if truncated { format!("{text}…") } else { text };
        }
        if let Some(date) = date {
          listing.text.insert_str(0, &date);
        }
      }
      listing.text.push_str(&backlinks.render(&counts));
      (item_id, listing)
    })
    .collect()
}

/// Composites are rendered inside the page or table that holds them, so they never list their own items.
fn is_listing_container(item: &Item) -> bool {
  matches!(item.item_type, ItemType::Page | ItemType::Table)
}

/// The root page above `item`, or the item itself when it is a root.
fn root_id<'a>(db: &'a Db, item: &'a Item) -> Option<&'a Uid> {
  let mut current = item;
  for _ in 0..MAX_DEPTH {
    match current.parent_id.as_ref().filter(|parent_id| !is_empty_uid(parent_id)) {
      None => return Some(&current.id),
      Some(parent_id) => current = db.item.get(parent_id).ok()?,
    }
  }
  None
}

/// The page or table whose fragments list `item`, and its child that holds `item`: the item itself, or for an
/// attachment or composite member, the item or composite it is part of.
fn listing_placement<'a>(db: &'a Db, item: &'a Item) -> Option<(&'a Item, &'a Item)> {
  let mut current = item;
  for _ in 0..MAX_DEPTH {
    let parent = db.item.get(current.parent_id.as_ref()?).ok()?;
    if current.relationship_to_parent == RelationshipToParent::Child && is_listing_container(parent) {
      return Some((parent, current));
    }
    current = parent;
  }
  None
}

/// A container rendered under the database lock, waiting for the stored fragment counts of its data items.
pub(super) struct ContainerOutline {
  heading: String,
  location: String,
  /// A line after the heading in every fragment: a table's columns, or the legend for a spatial page's geometry.
  preamble: Option<String>,
  /// Said in the preamble only when the container needs more than one fragment.
  multi_fragment_note: Option<&'static str>,
  row_count: Option<usize>,
  /// Top-level children, counted for containers that are not tables, whose rows are counted instead.
  item_count: Option<usize>,
  separator: &'static str,
  units: Vec<Unit>,
  rows: Vec<(Vec<Uid>, Pieces)>,
  data_item_ids: HashSet<Uid>,
  /// The items whose text the listing cuts or leaves out, in listing order.
  untold_item_ids: Vec<Uid>,
}

struct Unit {
  pieces: Pieces,
  item_ids: Vec<Uid>,
  /// The table rows in the unit, first and last, counted from zero.
  rows: Option<(usize, usize)>,
  /// The top-level children in the unit, first and last, counted from zero: one, or a group's members.
  items: Option<(usize, usize)>,
}

#[derive(Clone)]
enum Piece {
  Text(String),
  /// ", N fragments" when the data item has stored fragments, or for a search result's page or table, when it was
  /// rendered; otherwise nothing.
  FragmentCount(Uid),
  /// Where a document table's rows start, after its header, which this holds: a fragment that starts among the rows
  /// repeats the header, so its rows keep their column names. With block links, it repeats the table's link too.
  TableRowsStart {
    header: String,
    table_id: Uid,
  },
  TableRowsEnd,
  /// A document block's own link, given only when the model asks for block links (`blockLinks`). It takes no room
  /// when the text is cut into fragments, so a page has the same fragments, and search results the same fragment
  /// ordinals, with links or without.
  BlockLink(BlockLink),
}

#[derive(Clone)]
struct BlockLink {
  /// The block's own item: for a link, the link and not its target, since it is the link that sits in the page.
  item_id: Uid,
  /// Said in the link's text where another block's link may sit close by: "table" or "composite".
  kind: Option<&'static str>,
  place: LinkPlace,
}

#[derive(Clone, Copy, PartialEq)]
enum LinkPlace {
  /// Complete a label already in the text, so the marker is visible even without block links.
  LabelTarget,
  /// At the end of the text before it, after a space.
  EndOfLine,
  /// On a line of its own after the text before it: after a code fence or a divider, where text on the same line
  /// would change what the Markdown means.
  NextLine,
  /// On a line of its own before the text after it.
  LineBefore,
}

impl BlockLink {
  fn text(&self) -> String {
    let link = || match self.kind {
      Some(kind) => format!("[↗ {kind}](infumap://{})", self.item_id),
      None => format!("[↗](infumap://{})", self.item_id),
    };
    match self.place {
      LinkPlace::LabelTarget => format!("(infumap://{})", self.item_id),
      LinkPlace::EndOfLine => format!(" {}", link()),
      LinkPlace::NextLine => format!("\n{}", link()),
      LinkPlace::LineBefore => format!("{}\n", link()),
    }
  }
}

/// The rows of a document table in a rendered unit, as character offsets, and its header.
struct TableRows {
  start: usize,
  end: usize,
  header: String,
  table_id: Uid,
}

/// A unit's text, where its document tables' rows are, and its block links with the character offsets they go at.
struct RenderedUnit {
  text: String,
  tables: Vec<TableRows>,
  links: Vec<(usize, BlockLink)>,
}

#[derive(Clone, Default)]
struct Pieces(Vec<Piece>);

impl Pieces {
  fn text(&mut self, text: &str) {
    if let Some(Piece::Text(last)) = self.0.last_mut() {
      last.push_str(text);
    } else if !text.is_empty() {
      self.0.push(Piece::Text(text.to_owned()));
    }
  }

  fn fragment_count(&mut self, item_id: &Uid) {
    self.0.push(Piece::FragmentCount(item_id.clone()));
  }

  fn append(&mut self, other: Pieces) {
    for piece in other.0 {
      match piece {
        Piece::Text(text) => self.text(&text),
        piece => self.0.push(piece),
      }
    }
  }

  fn is_empty(&self) -> bool {
    self.0.is_empty()
  }

  /// The text, without block links.
  fn render(&self, counts: &HashMap<Uid, usize>) -> String {
    self.render_unit(counts).text
  }

  /// The text with its block links, for text that is never cut into fragments.
  fn render_with_links(&self, counts: &HashMap<Uid, usize>) -> String {
    let unit = self.render_unit(counts);
    let chars = unit.text.chars().collect::<Vec<_>>();
    let mut text = String::new();
    let mut at = 0;
    for (offset, link) in &unit.links {
      text.extend(&chars[at..*offset]);
      text.push_str(&link.text());
      at = *offset;
    }
    text.extend(&chars[at..]);
    text
  }

  /// The text without block links, where the rows of each document table in it are, and where the links go.
  fn render_unit(&self, counts: &HashMap<Uid, usize>) -> RenderedUnit {
    let mut result = String::new();
    let mut chars = 0;
    let mut tables = Vec::new();
    let mut links = Vec::new();
    let mut open: Option<(usize, &String, &Uid)> = None;
    for piece in &self.0 {
      match piece {
        Piece::Text(text) => {
          result.push_str(text);
          chars += text.chars().count();
        }
        Piece::FragmentCount(item_id) => {
          if let Some(count) = counts.get(item_id).filter(|count| **count > 0) {
            let text = format!(", {}", count_label(*count, "fragment"));
            chars += text.chars().count();
            result.push_str(&text);
          }
        }
        Piece::TableRowsStart { header, table_id } => open = Some((chars, header, table_id)),
        Piece::TableRowsEnd => {
          if let Some((start, header, table_id)) = open.take() {
            tables.push(TableRows { start, end: chars, header: header.clone(), table_id: table_id.clone() });
          }
        }
        Piece::BlockLink(link) => links.push((chars, link.clone())),
      }
    }
    RenderedUnit { text: result, tables, links }
  }
}

/// Renders a container under the database lock, then reads stored fragment counts without it. `block_links` links
/// each block of a document page or composite, and each row of a table in one.
pub(super) async fn container_fragments(
  db: &Arc<tokio::sync::Mutex<Db>>,
  access: &Access<'_>,
  container_id: &Uid,
  block_links: bool,
) -> InfuResult<ContainerFragments> {
  let (outline, data_dir) = {
    let db = db.lock().await;
    (container_outline(&db, access, container_id)?, db.item.data_dir().to_owned())
  };
  let counts = data_fragment_counts(&data_dir, access.user_id, &outline.data_item_ids).await;
  Ok(outline.fragments(&counts, block_links))
}

/// A group's members as fragments, laid out as its page lays them out.
pub(super) async fn group_fragments(
  db: &Arc<tokio::sync::Mutex<Db>>,
  access: &Access<'_>,
  group_id: &Uid,
  block_links: bool,
) -> InfuResult<ContainerFragments> {
  let (outline, data_dir) = {
    let db = db.lock().await;
    (group_outline(&db, access, group_id)?, db.item.data_dir().to_owned())
  };
  let counts = data_fragment_counts(&data_dir, access.user_id, &outline.data_item_ids).await;
  Ok(outline.fragments(&counts, block_links))
}

/// A container's listing in one piece, for an item chosen as the chat's scope, and the items in it whose text the
/// listing cuts or leaves out: notes cut short and data items, in listing order. Nothing below its direct children is
/// read, as for fragments.
pub(super) async fn whole_container(
  db: &Arc<tokio::sync::Mutex<Db>>,
  access: &Access<'_>,
  container_id: &Uid,
) -> InfuResult<(String, Vec<Uid>)> {
  let (outline, data_dir) = {
    let db = db.lock().await;
    (container_outline(&db, access, container_id)?, db.item.data_dir().to_owned())
  };
  let counts = data_fragment_counts(&data_dir, access.user_id, &outline.data_item_ids).await;
  let mut text = format!("{}{}", outline.heading, outline.location);
  if let Some(preamble) = &outline.preamble {
    text.push('\n');
    text.push_str(preamble);
  }
  let units = outline.units.iter().map(|unit| unit.pieces.render(&counts)).collect::<Vec<_>>();
  text.push('\n');
  text.push_str(if units.is_empty() { "(empty)".to_owned() } else { units.join(outline.separator) }.as_str());
  Ok((text, outline.untold_item_ids))
}

/// Stored fragment counts. Items without fragments, or whose manifest cannot be read, are left out.
async fn data_fragment_counts(data_dir: &str, user_id: &str, item_ids: &HashSet<Uid>) -> HashMap<Uid, usize> {
  let counts = stream::iter(item_ids.iter().cloned().map(|item_id| async move {
    let metadata = read_item_fragment_metadata(data_dir, user_id, &item_id).await.ok().flatten();
    metadata.map(|metadata| (item_id, metadata.fragment_count))
  }))
  .buffer_unordered(8)
  .collect::<Vec<_>>()
  .await;
  counts.into_iter().flatten().collect()
}

pub(super) fn container_outline(db: &Db, access: &Access, container_id: &Uid) -> InfuResult<ContainerOutline> {
  let container = db.item.get(container_id).map_err(|_| "Container was not found.")?;
  if !access.can_read_contents(db, container) {
    return Err("Container was not found.".into());
  }
  if !is_container_item_type(container.item_type) {
    return Err("Item is not a page, table, or composite.".into());
  }
  let ancestors = ancestors(db, container, access.user_id)?;
  let mut renderer = Renderer::new(db, access);
  renderer.active.insert(container.id.clone());
  let entries = entries(renderer.children(container)?);
  let units = renderer.layout_units(container, entries)?;
  let (heading, location) = heading(db, access, container, &ancestors);
  let mut outline = renderer.outline(heading, location, container, units);
  if let Some(recipes) = recipes_line(db, access, container) {
    outline.preamble = Some(match outline.preamble.take() {
      Some(preamble) => format!("{recipes}\n{preamble}"),
      None => recipes,
    });
  }
  Ok(outline)
}

/// List attached recipes even after all instances have been replaced with answers.
pub(super) fn attached_recipes<'a>(db: &'a Db, access: &Access, container: &Item) -> InfuResult<Vec<&'a Item>> {
  let mut recipes = db.item.get_attachments(&container.id)?;
  recipes.retain(|item| super::super::work_items::is_recipe(item) && access.can_read(db, item));
  recipes.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
  Ok(recipes)
}

fn recipes_line(db: &Db, access: &Access, container: &Item) -> Option<String> {
  let recipes = attached_recipes(db, access, container).ok()?;
  if recipes.is_empty() {
    return None;
  }
  let recipes = recipes.iter().map(|recipe| format!("{} ({})", item_link(recipe), work_state(db, access, recipe)));
  Some(format!("Recipes: {}", recipes.collect::<Vec<_>>().join("; ")))
}

/// The document's Markdown body, without its title, location or fragment metadata. Also renders a composite's members.
pub(in crate::web::routes::command) fn document_body_markdown(
  db: &Db,
  access: &Access,
  page: &Item,
  max_bytes: usize,
  too_large_error: &'static str,
) -> InfuResult<String> {
  let mut renderer = Renderer::new(db, access);
  renderer.document_byte_limit = Some((max_bytes, too_large_error));
  renderer.block_links = false;
  renderer.for_model = false;
  renderer.document_body(page)
}

/// A page's Markdown for a page export, and the images and files it refers to, which the export carries, in the order
/// they are first referred to. Every page is written as a document page shows its children, whatever its arrangement:
/// a layout description, as chat outlines give, is noise to a person reading the file. Links to the carried items are
/// infumap:// links like the others, which the export points at the files.
pub(in crate::web::routes::command) fn page_export_markdown(
  db: &Db,
  access: &Access,
  page: &Item,
  max_bytes: usize,
  too_large_error: &'static str,
) -> InfuResult<(String, Vec<Uid>)> {
  let mut renderer = Renderer::new(db, access);
  renderer.document_byte_limit = Some((max_bytes, too_large_error));
  renderer.export = Some(ExportFiles::default());
  renderer.block_links = false;
  renderer.for_model = false;
  let body = renderer.document_body(page)?;
  Ok((body, renderer.export.map(|export| export.ids).unwrap_or_default()))
}

/// Whether a page export carries the item's bytes: images and files, but not chats, whose files are transcripts.
pub(in crate::web::routes::command) fn is_exported_data_item(item: &Item) -> bool {
  infusdk::item::is_data_item_type(item.item_type)
    && !crate::ai::chat_transcripts::is_chat_item(item)
    && item.mime_type.as_deref().is_some_and(|mime_type| !mime_type.is_empty())
}

/// An item as Markdown to view, copy or download: a document page's body or a composite's members, as a document page
/// shows them, or a table. The title is left out: it names the file, and a page opened from a Markdown file takes its
/// title from the file name, so a title heading would be repeated on each round trip. Links are infumap:// links, which
/// the route serving it turns into web addresses.
pub(in crate::web::routes::command) fn item_markdown(
  db: &Db,
  access: &Access,
  item: &Item,
  max_bytes: usize,
  too_large_error: &'static str,
) -> InfuResult<String> {
  match item.item_type {
    ItemType::Page if item.arrange_algorithm == Some(ArrangeAlgorithm::Document) => {
      document_body_markdown(db, access, item, max_bytes, too_large_error)
    }
    ItemType::Composite => document_body_markdown(db, access, item, max_bytes, too_large_error),
    ItemType::Table => {
      let mut renderer = Renderer::new(db, access);
      renderer.document_byte_limit = Some((max_bytes, too_large_error));
      renderer.block_links = false;
      renderer.for_model = false;
      let mut pieces = Pieces::default();
      renderer.document_table_markdown(item, item, false, &mut pieces)?;
      Ok(pieces.render(&HashMap::new()))
    }
    _ => Err("Only document pages, composites and tables can be shown as Markdown.".into()),
  }
}

/// The group's page, if the chat can read it, and the members it can read, if they are still a group.
pub(super) fn group_members<'a>(db: &'a Db, access: &Access, group_id: &Uid) -> Option<(&'a Item, Vec<&'a Item>)> {
  let page = db.item.get(&db.item.group_container_id(group_id)?).ok().filter(|page| access.can_read(db, page))?;
  let mut members = db.item.get_children(&page.id).ok()?;
  members.retain(|member| member.group_id.as_ref() == Some(group_id) && access.can_read(db, member));
  (members.len() >= 2).then_some((page, members))
}

/// A group read on its own: its members as units, in the order and layout of its page.
fn group_outline(db: &Db, access: &Access, group_id: &Uid) -> InfuResult<ContainerOutline> {
  let (page, _) = group_members(db, access, group_id).ok_or("Item was not found.")?;
  let mut path = ancestors(db, page, access.user_id)?;
  path.push(page);
  let mut renderer = Renderer::new(db, access);
  renderer.active.insert(page.id.clone());
  let mut members = renderer.children(page)?;
  members.retain(|member| member.group_id.as_ref() == Some(group_id));
  let heading = format!("{} (group, {})", group_link(group_id), count_label(members.len(), "item"));
  let location = location(db, access, &path, None);
  let units = renderer.layout_units(page, members.into_iter().map(Entry::Item).collect())?;
  Ok(renderer.outline(heading, location, page, units))
}

fn group_link(group_id: &Uid) -> String {
  format!("[group](infumap://{group_id})")
}

fn count_label(count: usize, noun: &str) -> String {
  format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

impl ContainerOutline {
  /// The fragments, cut the same with block links or without: the links are put in after the text is cut.
  pub fn fragments(&self, counts: &HashMap<Uid, usize>, block_links: bool) -> ContainerFragments {
    struct Chunk {
      body: String,
      chars: usize,
      units: Vec<FragmentUnit>,
      rows: Option<(usize, usize)>,
      items: Option<(usize, usize)>,
    }
    let separator_chars = self.separator.chars().count();
    let mut chunks: Vec<Chunk> = Vec::new();
    for unit in &self.units {
      let rendered = unit.pieces.render_unit(counts);
      for (piece_chars, piece) in unit_pieces(&rendered, FRAGMENT_MAX_CHARS, block_links) {
        let fits = chunks.last().is_some_and(|chunk| chunk.chars + separator_chars + piece_chars <= FRAGMENT_MAX_CHARS);
        if !fits {
          chunks.push(Chunk { body: String::new(), chars: 0, units: Vec::new(), rows: None, items: None });
        }
        let chunk = chunks.last_mut().expect("a chunk was just pushed");
        if !chunk.body.is_empty() {
          chunk.body.push_str(self.separator);
          chunk.chars += separator_chars;
        }
        chunk.body.push_str(&piece);
        chunk.chars += piece_chars;
        chunk.units.push(FragmentUnit { item_ids: unit.item_ids.clone() });
        if let Some((first_row, last_row)) = unit.rows {
          chunk.rows = Some(chunk.rows.map_or((first_row, last_row), |(first, _)| (first, last_row)));
        }
        if let Some((first_item, last_item)) = unit.items {
          chunk.items = Some(chunk.items.map_or((first_item, last_item), |(first, _)| (first, last_item)));
        }
      }
    }
    if chunks.is_empty() {
      chunks.push(Chunk { body: "(empty)".to_owned(), chars: 0, units: Vec::new(), rows: None, items: None });
    }

    let last = chunks.len() - 1;
    let fragments: Vec<ContainerFragment> = chunks
      .into_iter()
      .enumerate()
      .map(|(ordinal, chunk)| {
        let mut text = format!("{}{}{}", self.heading, self.location, fragment_position(ordinal, last));
        // Saying which rows or items a fragment holds, out of how many, tells the model at the top whether it has seen
        // them all, without counting lines.
        if let (Some((first, end)), Some(row_count)) = (chunk.rows, self.row_count) {
          text.push_str(&format!(" · rows {}–{} of {row_count}", first + 1, end + 1));
        } else if let (Some((first, end)), Some(item_count)) = (chunk.items, self.item_count) {
          text.push_str(&format!(" · items {}–{} of {item_count}", first + 1, end + 1));
        }
        if let Some(preamble) = &self.preamble {
          text.push('\n');
          text.push_str(preamble);
          if let Some(note) = self.multi_fragment_note.filter(|_| last > 0) {
            text.push(' ');
            text.push_str(note);
          }
        }
        text.push('\n');
        text.push_str(&chunk.body);
        ContainerFragment { text, units: chunk.units }
      })
      .collect();
    let rows =
      self.rows.iter().map(|(item_ids, pieces)| Row { item_ids: item_ids.clone(), text: pieces.render(counts) });
    ContainerFragments { fragments, rows: rows.collect() }
  }
}

/// " · fragment N of 0–M" in a fragment header, or nothing for an item read in one fragment.
pub(super) fn fragment_position(ordinal: usize, last: usize) -> String {
  if last == 0 { String::new() } else { format!(" · fragment {ordinal} of 0–{last}") }
}

/// The start of a note's or document's fragment headers, as for containers: its link and kind, then " in " and its
/// breadcrumb. The location is left out when the chat cannot read the item's ancestors.
pub(super) fn item_heading(db: &Db, access: &Access, content: &Item) -> (String, String) {
  let heading = if crate::ai::chat_transcripts::is_chat_item(content) {
    format!("{} (chat)", item_link(content))
  } else {
    match content.item_type {
      // A note's text follows its header, so the label need only identify it.
      ItemType::Note => match note_label(content, NOTE_LABEL_MAX_CHARS) {
        Some((label, _)) => format!("[{}]({}) (note)", escape_label(&label), link_url(content)),
        None => format!("{} (note)", item_link(content)),
      },
      ItemType::Work => work_heading(db, access, content),
      ItemType::File => match content.mime_type.as_deref().filter(|mime_type| !mime_type.is_empty()) {
        Some(mime_type) => format!("{} (file, {mime_type})", item_link(content)),
        None => format!("{} (file)", item_link(content)),
      },
      item_type => format!("{} ({})", item_link(content), item_type.as_str()),
    }
  };
  let path = ancestors(db, content, access.user_id).unwrap_or_default();
  let location = location(db, access, &path, Some(content));
  (heading, location)
}

/// A note's text, with its URLs as Markdown links, split into fragments. An empty note has none.
pub(super) fn note_fragments(note: &Item) -> Vec<String> {
  let text = note_text(note);
  if text.is_empty() { Vec::new() } else { split_text(&text, FRAGMENT_MAX_CHARS) }
}

/// A note's text, with its URLs as Markdown links.
pub(super) fn note_text(note: &Item) -> String {
  note_markdown(note.title.as_deref().unwrap_or(""), note_urls(note)).trim().to_owned()
}

/// A work item's answer, if it has one: the item a run made, which a work item reads as, as a link reads as its target.
fn answer<'a>(db: &'a Db, item: &Item) -> Option<&'a Item> {
  super::super::work_items::work_answer(db, item)
}

/// What an item sorts as: a work item as its answer, as a link sorts as its target (resolved by the caller). One
/// without an answer has no value, and sorts last.
fn sorted_as<'a>(db: &'a Db, item: &'a Item) -> &'a Item {
  if item.item_type == ItemType::Work { answer(db, item).unwrap_or(item) } else { item }
}

pub(super) fn work_heading(db: &Db, access: &Access, item: &Item) -> String {
  format!("{} (work item, {})", item_link(item), work_state(db, access, item))
}

/// A work item's state as a model is told it: whether it has run and how, and whether its answer is out of date. An
/// answer kept from an earlier run is said to be, so a failed re-run isn't taken for no answer.
pub(in crate::web::routes::command) fn work_state(db: &Db, access: &Access, item: &Item) -> String {
  use infusdk::item::work::WorkStatus;
  if super::super::work_items::is_recipe(item) {
    return format!("recipe, {}", super::super::work_items::recipe_counts_for(db, item, access).describe());
  }
  let Some(run) = item.work.as_ref().and_then(|work| work.run.as_ref()) else { return "not run".to_owned() };
  let earlier = if answer(db, item).is_some() { ", showing an earlier answer" } else { "" };
  let mut state = match run.status {
    WorkStatus::Queued => format!("queued to run{earlier}"),
    WorkStatus::Running => format!("running{earlier}"),
    WorkStatus::Done => "done".to_owned(),
    WorkStatus::Irrelevant => "found nothing relevant".to_owned(),
    // A previous run may have had broader access. Its provider errors can quote any input.
    WorkStatus::Failed if access.restricted() => format!("failed{earlier}"),
    WorkStatus::Failed => {
      format!("failed: {}{earlier}", run.error.as_deref().unwrap_or("").trim_end_matches('.'))
    }
  };
  if super::super::work_items::is_stale_for(db, access, item) {
    state.push_str(", out of date");
  }
  state
}

/// A work item read on its own, when its answer is a note or a rating or it has none: its instruction, as inherited,
/// then its answer, split into fragments. One whose answer is a composite or table reads as that answer instead (see
/// work_reads_as_answer).
#[cfg(test)]
pub(super) fn work_fragments(db: &Db, item: &Item) -> Vec<String> {
  work_fragments_with_access(db, &Access { user_id: &item.owner_id, scope: None, granted: None }, item)
}

pub(super) fn work_fragments_with_access(db: &Db, access: &Access, item: &Item) -> Vec<String> {
  let recipe = super::super::work_items::readable_recipe(db, access, item).ok();
  let instruction = recipe
    .as_ref()
    .and_then(|recipe| recipe.instruction.as_ref())
    .map(|instruction| instruction.trim())
    .unwrap_or_default();
  if super::super::work_items::is_recipe(item) {
    let counts = super::super::work_items::recipe_counts_for(db, item, access).describe();
    let mut text = format!("Instruction: {instruction}");
    // A recipe can be reused on a different page. Show the inputs an instance
    // needs without disclosing raw source ids outside this chat's access.
    if let Some(inputs) = recipe.and_then(|recipe| recipe.inputs.as_ref()) {
      let labels = inputs.iter().map(|input| super::work::input_label(db, access, input)).collect::<Vec<_>>();
      if !labels.is_empty() {
        text.push_str(&format!("\nInputs: {}", labels.join(", ")));
      }
    }
    if let Some(recipe) = recipe
      && !recipe.tools.is_empty()
    {
      text.push_str(&format!("\n{}", super::work::tools_label(&recipe.tools)));
    }
    text.push_str(&format!("\n\nA shared recipe never runs. It is {counts}."));
    return split_text(&text, FRAGMENT_MAX_CHARS);
  }
  let answer = match answer(db, item) {
    Some(answer) if answer.item_type == ItemType::Note => format!("Answer:\n{}", note_text(answer)),
    Some(answer) if answer.item_type == ItemType::Rating => format!("Answer: rating {}", answer.rating.unwrap_or(0)),
    Some(answer) => format!("Answer: {} ({})", item_link(answer), answer.item_type.as_str()),
    None => format!("No answer: {}.", work_state(db, access, item)),
  };
  split_text(&format!("Instruction: {instruction}\n\n{answer}"), FRAGMENT_MAX_CHARS)
}

/// The answer a work item reads as when read on its own: a composite or table, which is read as a container. A note
/// or a rating is short enough to give with the instruction, in work_fragments.
pub(in crate::web::routes::command) fn work_reads_as_answer<'a>(db: &'a Db, item: &Item) -> Option<&'a Item> {
  answer(db, item).filter(|answer| is_container_item_type(answer.item_type))
}

/// The start of `text` where split_text would first cut it, and whether anything was left out. Only that cut is
/// worked out, from the text up to the first line break past the budget: links never span lines, so nothing after
/// it can move the cut.
fn excerpt(text: &str, max_chars: usize) -> (String, bool) {
  let head_end = text.char_indices().skip(max_chars).find(|(_, ch)| *ch == '\n').map_or(text.len(), |(index, _)| index);
  let chars = text[..head_end].chars().collect::<Vec<_>>();
  if head_end == text.len() && chars.len() <= max_chars {
    return (text.to_owned(), false);
  }
  let cut = cut_point(&chars, &markdown_link_ranges(&chars), 0, max_chars);
  (chars[..cut].iter().collect::<String>().trim_end().to_owned(), true)
}

/// Splits text into pieces of at most `max_chars`, cutting where cut_point says.
pub(super) fn split_text(text: &str, max_chars: usize) -> Vec<String> {
  let chars = text.chars().collect::<Vec<_>>();
  split_ranges(&chars, max_chars).into_iter().map(|(start, end)| chars[start..end].iter().collect()).collect()
}

/// The character ranges split_text cuts `chars` into, end exclusive, without the whitespace around each cut.
fn split_ranges(chars: &[char], max_chars: usize) -> Vec<(usize, usize)> {
  let links = markdown_link_ranges(chars);
  let mut ranges = Vec::new();
  let mut start = 0;
  while chars.len() - start > max_chars {
    let cut = cut_point(chars, &links, start, max_chars);
    let mut end = cut;
    while end > start && chars[end - 1].is_whitespace() {
      end -= 1;
    }
    ranges.push((start, end));
    start = cut;
    while start < chars.len() && chars[start].is_whitespace() {
      start += 1;
    }
  }
  ranges.push((start, chars.len()));
  ranges
}

/// Where a unit's text is cut: a character range, and the document table whose header the piece repeats, when it
/// starts among the table's rows.
struct UnitCut<'t> {
  start: usize,
  end: usize,
  table: Option<&'t TableRows>,
}

/// A unit's text cut as split_text cuts it, where a piece that starts among a document table's rows begins with the
/// table's header. The budget leaves room for the longest header, but no less than half of it.
fn unit_cuts<'t>(chars: &[char], tables: &'t [TableRows], max_chars: usize) -> Vec<UnitCut<'t>> {
  let unheaded = |(start, end)| UnitCut { start, end, table: None };
  if tables.is_empty() || chars.len() <= max_chars {
    return split_ranges(chars, max_chars).into_iter().map(unheaded).collect();
  }
  let longest_header = tables.iter().map(|table| table.header.chars().count() + 1).max().unwrap_or(0);
  let ranges = split_ranges(chars, max_chars.saturating_sub(longest_header).max(max_chars / 2));
  ranges
    .into_iter()
    .enumerate()
    .map(|(index, (start, end))| UnitCut {
      start,
      end,
      table: tables.iter().find(|table| index > 0 && table.start <= start && start < table.end),
    })
    .collect()
}

/// A unit's pieces as unit_cuts cuts them: each piece's length without block links, which is what fragments are
/// filled to, and its text, with the links when `with_links`. A link goes in the piece holding the text it is
/// placed against: a trailing link with the text before it, a leading one with the text after it. Where a cut falls
/// between the two, the link goes at that piece's edge.
fn unit_pieces(unit: &RenderedUnit, max_chars: usize, with_links: bool) -> Vec<(usize, String)> {
  let chars = unit.text.chars().collect::<Vec<_>>();
  let cuts = unit_cuts(&chars, &unit.tables, max_chars);
  let mut links_in = (0..cuts.len()).map(|_| Vec::new()).collect::<Vec<_>>();
  if with_links {
    for (offset, link) in &unit.links {
      let index = match link.place {
        LinkPlace::LineBefore => cuts.iter().position(|cut| *offset < cut.end).unwrap_or(cuts.len() - 1),
        LinkPlace::LabelTarget | LinkPlace::EndOfLine | LinkPlace::NextLine => {
          cuts.iter().rposition(|cut| cut.start < *offset).unwrap_or(0)
        }
      };
      links_in[index].push(((*offset).clamp(cuts[index].start, cuts[index].end), link));
    }
  }
  cuts
    .iter()
    .zip(links_in)
    .map(|(cut, links)| {
      let mut text = String::new();
      let mut chars_without_links = cut.end - cut.start;
      if let Some(table) = cut.table {
        if with_links {
          let item_id = table.table_id.clone();
          text.push_str(&BlockLink { item_id, kind: Some("table"), place: LinkPlace::LineBefore }.text());
        }
        text.push_str(&table.header);
        text.push('\n');
        chars_without_links += table.header.chars().count() + 1;
      }
      let mut at = cut.start;
      for (offset, link) in links {
        text.extend(&chars[at..offset]);
        text.push_str(&link.text());
        at = offset;
      }
      text.extend(&chars[at..cut.end]);
      (chars_without_links, text)
    })
    .collect()
}

/// Where the piece of at most `max_chars` starting at `start` ends: the last cut in the second half of the budget
/// after a blank line, else a line break, else a sentence, else a word, and never inside a Markdown link. With none
/// of those, it cuts where a link spanning the budget starts, or failing that, at the budget mid-word. `links` are
/// the ranges markdown_link_ranges finds in `chars`, which hold at least the budget.
fn cut_point(chars: &[char], links: &[(usize, usize)], start: usize, max_chars: usize) -> usize {
  // A cut at `index` ends a piece just before chars[index]. Links are sorted and never overlap.
  let link_around = |index: usize| {
    let before = links.partition_point(|(start, _)| *start < index);
    links[..before].last().filter(|(_, end)| index < *end)
  };
  let in_link = |index: usize| link_around(index).is_some();
  let after_blank_line = |index: usize| index >= 2 && chars[index - 1] == '\n' && chars[index - 2] == '\n';
  let after_line = |index: usize| chars[index - 1] == '\n';
  let after_sentence = |index: usize| {
    (chars[index - 1].is_whitespace() && index >= 2 && matches!(chars[index - 2], '.' | '!' | '?'))
      || matches!(chars[index - 1], '。' | '！' | '？')
  };
  let after_word = |index: usize| chars[index - 1].is_whitespace();
  let boundaries: [&dyn Fn(usize) -> bool; 4] = [&after_blank_line, &after_line, &after_sentence, &after_word];
  let end = start + max_chars;
  let earliest = start + max_chars / 2 + 1;
  boundaries
    .iter()
    .find_map(|boundary| (earliest..=end).rev().find(|index| boundary(*index) && !in_link(*index)))
    .unwrap_or_else(|| {
      link_around(end).map(|(link_start, _)| *link_start).filter(|link_start| *link_start > start).unwrap_or(end)
    })
}

/// Character ranges of `[label](target)` links and `<target>` autolinks, end exclusive.
fn markdown_link_ranges(chars: &[char]) -> Vec<(usize, usize)> {
  let find =
    |from: usize, close: char| (from..chars.len()).find(|index| chars[*index] == close || chars[*index] == '\n');
  let mut ranges = Vec::new();
  let mut index = 0;
  while index < chars.len() {
    match chars[index] {
      '\\' => index += 1,
      '[' => {
        let mut label_end = index + 1;
        while label_end < chars.len() && chars[label_end] != ']' && chars[label_end] != '\n' {
          label_end += if chars[label_end] == '\\' { 2 } else { 1 };
        }
        if chars.get(label_end) == Some(&']')
          && chars.get(label_end + 1) == Some(&'(')
          && let Some(target_end) = find(label_end + 2, ')').filter(|end| chars[*end] == ')')
        {
          ranges.push((index, target_end + 1));
          index = target_end;
        }
      }
      '<' => {
        let target_end = (index + 1..chars.len()).find(|end| chars[*end] == '>' || chars[*end].is_whitespace());
        if let Some(target_end) = target_end.filter(|end| chars[*end] == '>' && *end > index + 1) {
          ranges.push((index, target_end + 1));
          index = target_end;
        }
      }
      _ => {}
    }
    index += 1;
  }
  ranges
}

pub(in crate::web::routes::command) fn is_tabular(container: &Item) -> bool {
  container.item_type == ItemType::Table
    || (container.item_type == ItemType::Page && container.arrange_algorithm == Some(ArrangeAlgorithm::Table))
}

/// Model-facing column addresses use the stored heading verbatim (JSON-escaped). Collapsing
/// whitespace here could make a copied heading refer to a different column.
fn column_slots(container: &Item) -> Vec<String> {
  container
    .table_columns
    .iter()
    .flatten()
    .enumerate()
    .map(|(index, column)| {
      let role = if index == 0 { " (row item)" } else { "" };
      let hidden = container.number_of_visible_columns.is_some_and(|count| index >= count.max(0) as usize);
      let visibility = if hidden { " (hidden)" } else { "" };
      // Preserve copyable JSON strings even when a heading contains the column separator.
      format!("{}{role}{visibility}", super::column::address(index, &column.name)).replace('|', "\\u007c")
    })
    .collect()
}

fn layout_name(arrange_algorithm: Option<ArrangeAlgorithm>) -> &'static str {
  match arrange_algorithm {
    Some(ArrangeAlgorithm::SpatialStretch) => "spatial",
    Some(ArrangeAlgorithm::SingleCell) => "single cell",
    Some(arrange_algorithm) => arrange_algorithm.as_str(),
    None => "unknown",
  }
}

/// The container's link and kind, with how it orders its children where its layout doesn't fix that, and its
/// location, or nothing for a root page.
fn heading(db: &Db, access: &Access, container: &Item, ancestors: &[&Item]) -> (String, String) {
  let mut kind = match container.item_type {
    ItemType::Page => format!("page, {} layout", layout_name(container.arrange_algorithm)),
    item_type => item_type.as_str().to_owned(),
  };
  if let Some(order) = children_order(container) {
    kind.push_str(", ");
    kind.push_str(&order);
  }
  (format!("{} ({kind})", item_link(container)), location(db, access, ancestors, Some(container)))
}

/// How a container orders its children, for the containers the user can sort: tables, and the page layouts the web
/// client offers its sort control for (`showOrderByButton` in Toolbar_Page.tsx). Whether an order is deliberate
/// matters to a reader: in a list in manual order, position can mean priority; in a sorted one, nothing. Spatial,
/// document and calendar pages, and composites, get nothing: their layout already says how they are ordered.
pub(super) fn children_order(container: &Item) -> Option<String> {
  let sortable = match container.item_type {
    ItemType::Table => true,
    ItemType::Page => matches!(
      container.arrange_algorithm,
      Some(
        ArrangeAlgorithm::List
          | ArrangeAlgorithm::Grid
          | ArrangeAlgorithm::Catalog
          | ArrangeAlgorithm::Justified
          | ArrangeAlgorithm::Table
      )
    ),
    _ => false,
  };
  if !sortable {
    return None;
  }
  let Some(order) = container.order_children_by.as_deref().and_then(SortOrder::parse) else {
    return Some("manual order".to_owned());
  };
  // In the client's terms: a table sorts by a column, ascending or descending, and other pages by title.
  Some(match order.key {
    SortKey::Type => format!("sorted by type{}", if order.descending { ", descending" } else { "" }),
    SortKey::Value if is_tabular(container) => {
      let column = super::column::label(container, order.col);
      format!("sorted by {column}, {}", if order.descending { "descending" } else { "ascending" })
    }
    SortKey::Value => format!("sorted by title {}", if order.descending { "Z→A" } else { "A→Z" }),
  })
}

/// " in " and the breadcrumb of `path`, the ancestors of `item` (a group's when it is none), or " attached to "
/// when `item` is an attachment outside a table. Nothing for an empty path.
fn location(db: &Db, access: &Access, path: &[&Item], item: Option<&Item>) -> String {
  if path.is_empty() {
    return String::new();
  }
  let chain = path.iter().copied().chain(item).collect::<Vec<_>>();
  let marks = attachment_marks(&chain);
  let attached = item.and_then(|item| marks.get(&item.id)).is_some_and(|mark| !mark.prefix.is_empty());
  format!(" {} {}", if attached { "attached to" } else { "in" }, breadcrumb(db, access, path, &marks))
}

/// Titles of `path`, outermost first, with attachment steps marked. Only the last is linked, so the model can go up a
/// level without a uid for every ancestor.
fn breadcrumb(db: &Db, access: &Access, path: &[&Item], marks: &HashMap<Uid, PathMark>) -> String {
  let last = path.len().saturating_sub(1);
  let crumbs = path.iter().enumerate().map(|(index, item)| {
    let label = if index == last && access.can_read(db, item) {
      item_link(item)
    } else {
      clamp_label(item.title.as_deref().unwrap_or(""), BREADCRUMB_TITLE_MAX_CHARS)
    };
    let mark = marks.get(&item.id).cloned().unwrap_or_default();
    format!("{}{label}{}", mark.prefix, mark.suffix)
  });
  crumbs.collect::<Vec<_>>().join(" › ")
}

/// One listing line per item, in order, with stored fragment counts: the members of a collection a chat is limited to,
/// for its system prompt. Items the access can't read are left out.
pub(super) async fn item_lines(
  db: &Arc<tokio::sync::Mutex<Db>>,
  access: &Access<'_>,
  item_ids: &[Uid],
) -> InfuResult<Vec<String>> {
  let (labels, data_dir, data_item_ids) = {
    let db = db.lock().await;
    let mut renderer = Renderer::new(&db, access);
    let mut labels = Vec::new();
    for item_id in item_ids {
      let Some(content) = db.item.get(item_id).ok().and_then(|item| access.content(&db, item)) else {
        continue;
      };
      let mut pieces = Pieces::default();
      renderer.label(content, &mut pieces)?;
      labels.push(pieces);
    }
    (labels, db.item.data_dir().to_owned(), renderer.data_item_ids)
  };
  let counts = data_fragment_counts(&data_dir, access.user_id, &data_item_ids).await;
  Ok(labels.iter().map(|pieces| pieces.render(&counts)).collect())
}

/// An item's attachments as its listing shows them, for when it is read on its own: otherwise a note holding a page
/// shows no sign of it. None for an item without attachments the chat can read. `block_links` as for containers.
pub(super) async fn attached_line(
  db: &Arc<tokio::sync::Mutex<Db>>,
  access: &Access<'_>,
  item_id: &Uid,
  block_links: bool,
) -> Option<String> {
  let (pieces, data_dir, data_item_ids) = {
    let db = db.lock().await;
    let item = db.item.get(item_id).ok()?;
    let mut renderer = Renderer::new(&db, access);
    let mut pieces = Pieces::default();
    for attachment in renderer.attachments(item).ok()? {
      let cell = renderer.cell(attachment).ok()?;
      if !cell.is_empty() {
        pieces.text(if pieces.is_empty() { "attached: " } else { "; " });
        pieces.append(cell);
      }
    }
    if pieces.is_empty() {
      return None;
    }
    (pieces, db.item.data_dir().to_owned(), renderer.data_item_ids)
  };
  let counts = data_fragment_counts(&data_dir, access.user_id, &data_item_ids).await;
  Some(if block_links { pieces.render_with_links(&counts) } else { pieces.render(&counts) })
}

fn link_url(item: &Item) -> String {
  format!("infumap://{}", item.id)
}

/// An item's title on one line, cut to label length, or what it is when untitled. Composites have no titles.
pub(in crate::web::routes::command) fn item_label(item: &Item) -> String {
  let title = plain_label(item.title.as_deref().unwrap_or("")).0;
  match item.item_type {
    ItemType::Composite => "composite".to_owned(),
    // A local label can use the item's own instruction. Instances have only a recipe ID here.
    ItemType::Work if title.is_empty() => {
      let instruction = plain_label(item.work.as_ref().and_then(|work| work.instruction.as_deref()).unwrap_or("")).0;
      if instruction.is_empty() { "untitled work item".to_owned() } else { clamp_label(&instruction, LABEL_MAX_CHARS) }
    }
    _ if title.is_empty() => format!("untitled {}", item.item_type.as_str()),
    _ => clamp_label(&title, LABEL_MAX_CHARS),
  }
}

pub(in crate::web::routes::command) fn item_link(item: &Item) -> String {
  format!("[{}]({})", escape_label(&item_label(item)), link_url(item))
}

/// Text as a one-line link label, without the Markdown that notes pasted from documents carry: heading, list and
/// quote markers, emphasis and code marks, and table separator lines are dropped, links and images become their
/// text, and table cells and lines are joined with " · ". The URLs of the links dropped are returned, for a label
/// that is all of a note. Plain text keeps its words: only a line-leading "# " is a heading, and a single `*` or
/// `_` stays.
fn plain_label(text: &str) -> (String, Vec<String>) {
  let mut parts = Vec::new();
  let mut urls = Vec::new();
  for line in text.lines() {
    let line = strip_line_marker(line.trim());
    if line.is_empty() || is_table_separator(line) {
      continue;
    }
    let line = plain_inline(line, &mut urls);
    let cells = line.trim().strip_prefix('|').map(|row| row.strip_suffix('|').unwrap_or(row));
    let line = match cells {
      Some(row) => row.split('|').map(str::trim).filter(|cell| !cell.is_empty()).collect::<Vec<_>>().join(" · "),
      None => line,
    };
    let line = single_line(&line);
    if !line.is_empty() {
      parts.push(line);
    }
  }
  let label = parts.join(" · ");
  // Text that is all syntax, such as a divider of dashes, keeps its characters.
  if label.is_empty() { (single_line(text), urls) } else { (label, urls) }
}

/// A line without a leading heading, quote or list marker.
fn strip_line_marker(line: &str) -> &str {
  let mut line = line;
  loop {
    let hashes = line.len() - line.trim_start_matches('#').len();
    let digits = line.len() - line.trim_start_matches(|ch: char| ch.is_ascii_digit()).len();
    let marker = if hashes > 0 && line[hashes..].starts_with(' ') {
      hashes
    } else if line.starts_with("> ") || line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ") {
      1
    } else if digits > 0 && (line[digits..].starts_with(". ") || line[digits..].starts_with(") ")) {
      digits + 1
    } else {
      return line;
    };
    line = line[marker..].trim_start();
  }
}

fn is_table_separator(line: &str) -> bool {
  line.contains('-') && line.contains('|') && line.chars().all(|ch| matches!(ch, '|' | '-' | ':' | ' '))
}

/// A line with links and images as their text, adding their URLs to `urls`, and without `**`, `__` or backticks.
fn plain_inline(line: &str, urls: &mut Vec<String>) -> String {
  let chars = line.chars().collect::<Vec<_>>();
  let mut result = String::with_capacity(line.len());
  let mut position = 0;
  for (start, end) in markdown_link_ranges(&chars) {
    if chars[start] != '[' {
      continue;
    }
    let image = start > 0 && chars[start - 1] == '!';
    let prefix_end = if image { start - 1 } else { start };
    result.extend(&chars[position..prefix_end]);
    let link = chars[start..end].iter().collect::<String>();
    if let Some((text, url)) = link.strip_prefix('[').and_then(|link| link.rsplit_once("](")) {
      result.push_str(text);
      let url = url.strip_suffix(')').unwrap_or(url).trim();
      if !url.is_empty() && !image {
        urls.push(url.to_owned());
      }
    }
    position = end;
  }
  result.extend(&chars[position..]);
  result.replace("**", "").replace("__", "").replace('`', "")
}

/// " <url>" for each of a note's URLs, from its annotations and then from the Markdown links its label dropped.
fn note_url_suffix(note: &Item, link_urls: &[String]) -> String {
  let annotated = note_urls(note).iter().map(|url| url.url.trim()).filter(|url| !url.is_empty());
  let mut seen = HashSet::new();
  annotated
    .chain(link_urls.iter().map(String::as_str))
    .filter(|url| seen.insert(*url))
    .map(|url| format!(" <{url}>"))
    .collect()
}

/// The start of a note as a plain one-line label, cut at a word near `max_chars` and ending in "…" when cut, and
/// whether it was cut; none for a note without text.
fn note_label(note: &Item, max_chars: usize) -> Option<(String, bool)> {
  // Only the start of a long note is collapsed to one line: a label never needs more. Collapsing whitespace only
  // shortens text, so a label from the start can be shorter than the budget, but never wrongly uncut.
  let title = note.title.as_deref().unwrap_or("");
  let head_end = title.char_indices().nth(max_chars * 4).map_or(title.len(), |(index, _)| index);
  let line = plain_label(&title[..head_end]).0;
  if line.is_empty() {
    return None;
  }
  let (label, cut) = excerpt(&line, max_chars);
  let truncated = cut || head_end < title.len();
  Some((if truncated { format!("{}…", label.trim_end()) } else { label }, truncated))
}

fn note_kind(shown: bool) -> &'static str {
  if shown { " (note)" } else { "" }
}

fn single_line(text: &str) -> String {
  text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One line of at most `max_chars`, ending in "…" when cut.
fn clamp_label(text: &str, max_chars: usize) -> String {
  let (clamped, truncated) = clamp_text_chars(&single_line(text), max_chars);
  if truncated { format!("{}…", clamped.trim_end()) } else { clamped }
}

fn escape_label(text: &str) -> String {
  text.replace('[', "\\[").replace(']', "\\]")
}

pub(super) fn field_label(name: &str) -> String {
  format!("field {} — ", Value::from(name)).replace('|', "\\u007c")
}

fn escape_cell(text: &str) -> String {
  text.replace('|', "\\|")
}

/// Note text with its URL annotations as Markdown links. Annotation offsets are JavaScript UTF-16 indices.
fn note_markdown(text: &str, urls: &[NoteUrl]) -> String {
  let mut spans = urls.iter().filter(|url| url.end > url.start && !url.url.trim().is_empty()).collect::<Vec<_>>();
  spans.sort_by_key(|url| (url.start, url.end));
  let mut result = String::with_capacity(text.len());
  let mut position = 0i64;
  let mut next = 0;
  let mut open: Option<&NoteUrl> = None;
  let close = |result: &mut String, url: &NoteUrl| result.push_str(&format!("]({})", url.url.trim()));
  for ch in text.chars() {
    if let Some(url) = open.filter(|url| position >= url.end) {
      close(&mut result, url);
      open = None;
    }
    if open.is_none() {
      // Spans overlapping one already written are dropped.
      while next < spans.len() && spans[next].end <= position {
        next += 1;
      }
      if next < spans.len() && spans[next].start <= position {
        open = Some(spans[next]);
        next += 1;
        result.push('[');
      }
    }
    result.push(ch);
    position += ch.len_utf16() as i64;
  }
  if let Some(url) = open {
    close(&mut result, url);
  }
  result
}

/// A note as one block of Markdown, as a document page shows it: its heading, list or code formatting, bold and
/// italic, and its links. Nested list items are indented as if each level had a bulleted parent.
pub(in crate::web::routes::command) fn document_note_markdown(note: &Item) -> String {
  DocumentListColumns::default().note_markdown(note)
}

/// Where the text of each open list level of a document starts, so that a nested note lines up under its parent's
/// text. CommonMark nests a line under a list item only when it starts at or past the item's text: two spaces under
/// `- `, three under `1. `. Indenting by a fixed two spaces made a bullet under a numbered item its sibling. A level
/// with no list item open, as when the first item of a list is already indented, is taken to be a bullet.
#[derive(Default)]
struct DocumentListColumns(Vec<Option<usize>>);

impl DocumentListColumns {
  fn marker_column(&self, level: usize) -> usize {
    if level == 0 {
      return 0;
    }
    self.0.get(level - 1).copied().flatten().unwrap_or_else(|| self.marker_column(level - 1) + 2)
  }

  /// The column of the list item text a note at `level` belongs to, if one is open.
  fn parent_text_column(&self, level: usize) -> Option<usize> {
    level.checked_sub(1).and_then(|parent| self.0.get(parent).copied().flatten())
  }

  /// A block that is not a note, such as a table or divider, ends any list.
  fn end_lists(&mut self) {
    self.0.clear();
  }

  fn note_markdown(&mut self, note: &Item) -> String {
    let text = note.title.as_deref().unwrap_or("");
    let flags = NoteFlags::from_bits_truncate(note.flags.unwrap_or(0));
    let level = usize::from(flags.contains(NoteFlags::Indent1)) + 2 * usize::from(flags.contains(NoteFlags::Indent2));
    let heading = [
      (NoteFlags::Heading1, "# "),
      (NoteFlags::Heading2, "## "),
      (NoteFlags::Heading3, "### "),
      (NoteFlags::Heading4, "#### "),
    ]
    .into_iter()
    .find(|(flag, _)| flags.bits() & flag.bits() != 0 && !flags.contains(NoteFlags::Code));
    if let Some((_, marker)) = heading {
      self.end_lists();
      return format!("{marker}{}", note_markdown_with_marks(note));
    }
    let list_marker = if flags.contains(NoteFlags::Code) {
      None
    } else if flags.contains(NoteFlags::Bullet1) {
      Some("- ")
    } else if flags.contains(NoteFlags::Numbered) {
      Some("1. ")
    } else {
      None
    };
    if let Some(marker) = list_marker {
      let column = self.marker_column(level);
      self.0.truncate(level);
      self.0.resize(level, None);
      self.0.push(Some(column + marker.len()));
      return format!("{}{marker}{}", " ".repeat(column), note_markdown_with_marks(note));
    }
    // A paragraph or code block nested under an open list item belongs to it. Anywhere else its indent is dropped:
    // four spaces would make a paragraph a code block.
    let indent = match self.parent_text_column(level) {
      Some(column) => {
        self.0.truncate(level);
        " ".repeat(column)
      }
      None => {
        self.end_lists();
        String::new()
      }
    };
    if flags.contains(NoteFlags::Code) {
      let longest_run = text.split(|ch| ch != '`').map(str::len).max().unwrap_or(0);
      let fence = "`".repeat(longest_run.max(2) + 1);
      let body = text.lines().map(|line| if line.is_empty() { String::new() } else { format!("{indent}{line}") });
      return format!("{indent}{fence}\n{}\n{indent}{fence}", body.collect::<Vec<_>>().join("\n"));
    }
    format!("{indent}{}", note_markdown_with_marks(note))
  }
}

/// A note's text with its bold and italic marks and its links as Markdown. Offsets are JavaScript UTF-16 indices.
/// Marks are trimmed of the whitespace at their ends, since `**bold **` is not bold in CommonMark. Bold is opened
/// outside italic, and both are closed and reopened where a link starts or ends, so they nest properly.
pub(super) fn note_markdown_with_marks(note: &Item) -> String {
  let text = note.title.as_deref().unwrap_or("");
  let marks = note.inline_marks.as_deref().unwrap_or(&[]);
  if marks.is_empty() {
    return note_markdown(text, note_urls(note));
  }
  let chars = text.chars().collect::<Vec<_>>();
  let mut offsets = Vec::with_capacity(chars.len() + 1);
  let mut offset = 0i64;
  for ch in &chars {
    offsets.push(offset);
    offset += ch.len_utf16() as i64;
  }
  offsets.push(offset);
  let index_at = |utf16: i64| offsets.partition_point(|offset| *offset < utf16);

  let mut char_marks = vec![0i64; chars.len()];
  for mark in marks.chunks_exact(3) {
    let (mut start, mut end) = (index_at(mark[0]), index_at(mark[1]).min(chars.len()));
    while start < end && chars[start].is_whitespace() {
      start += 1;
    }
    while end > start && chars[end - 1].is_whitespace() {
      end -= 1;
    }
    for flags in &mut char_marks[start..end] {
      *flags |= mark[2] & (NOTE_INLINE_MARK_BOLD | NOTE_INLINE_MARK_ITALIC);
    }
  }

  // The link each character is in, chosen as note_markdown chooses them.
  let mut spans =
    note_urls(note).iter().filter(|url| url.end > url.start && !url.url.trim().is_empty()).collect::<Vec<_>>();
  spans.sort_by_key(|url| (url.start, url.end));
  let mut char_links: Vec<Option<usize>> = vec![None; chars.len()];
  let (mut next, mut open) = (0, None::<usize>);
  for (index, position) in offsets[..chars.len()].iter().enumerate() {
    if open.is_some_and(|span| *position >= spans[span].end) {
      open = None;
    }
    if open.is_none() {
      while next < spans.len() && spans[next].end <= *position {
        next += 1;
      }
      if next < spans.len() && spans[next].start <= *position {
        open = Some(next);
        next += 1;
      }
    }
    char_links[index] = open;
  }

  let delimiter = |flag: i64| if flag == NOTE_INLINE_MARK_BOLD { "**" } else { "*" };
  let mut result = String::with_capacity(text.len() + 16);
  let mut open_marks: Vec<i64> = Vec::new();
  let mut open_link: Option<usize> = None;
  let close_marks_from = |result: &mut String, open_marks: &mut Vec<i64>, from: usize| {
    while open_marks.len() > from {
      result.push_str(delimiter(open_marks.pop().unwrap()));
    }
  };
  for (index, ch) in chars.iter().enumerate() {
    let link = char_links[index];
    if link != open_link {
      close_marks_from(&mut result, &mut open_marks, 0);
      if let Some(span) = open_link {
        result.push_str(&format!("]({})", spans[span].url.trim()));
      }
      if link.is_some() {
        result.push('[');
      }
      open_link = link;
    }
    let wanted = char_marks[index];
    let keep = open_marks.iter().take_while(|flag| wanted & **flag != 0).count();
    close_marks_from(&mut result, &mut open_marks, keep);
    for flag in [NOTE_INLINE_MARK_BOLD, NOTE_INLINE_MARK_ITALIC] {
      if wanted & flag != 0 && !open_marks.contains(&flag) {
        result.push_str(delimiter(flag));
        open_marks.push(flag);
      }
    }
    result.push(*ch);
  }
  close_marks_from(&mut result, &mut open_marks, 0);
  if let Some(span) = open_link {
    result.push_str(&format!("]({})", spans[span].url.trim()));
  }
  result
}

fn note_urls(note: &Item) -> &[NoteUrl] {
  note.urls.as_deref().unwrap_or(&[])
}

/// How a spatial page's geometry is given, and the size of its visible area.
fn spatial_legend(page: &Item) -> String {
  let width = page.inner_spatial_width_gr.unwrap_or(0) as f64 / GRID_SIZE as f64;
  let height = page.natural_aspect.filter(|aspect| *aspect > 0.0).map_or(0.0, |aspect| (width / aspect).floor());
  format!(
    "Page area {}×{} blocks. Items start with @x,y w×h in blocks from the top left. A height with ~ is estimated: \
     text sets it, laid out in the user's font. ? is unknown.",
    number(width),
    number(height)
  )
}

/// "@x,y w×h " for a child of a spatial page, in blocks. `members` are the contents of a composite's members, for
/// its height (see geometry::spatial_height_bl).
pub(super) fn spatial_prefix(placement: &Item, content: Option<&Item>, members: &[Option<&Item>]) -> String {
  let blocks = |gr: i64| gr as f64 / GRID_SIZE as f64;
  let position = placement.spatial_position_gr.as_ref().map_or((0, 0), |position| (position.x, position.y));
  // A rating is drawn a block square, whatever width it was given.
  let width = match content {
    Some(content) if content.item_type == ItemType::Rating => 1.0,
    _ => blocks(placement.spatial_width_gr.unwrap_or(0)),
  };
  let height = match geometry::spatial_height_bl(placement, content, members) {
    geometry::Height::Known(height) => number(height),
    geometry::Height::Estimated(height) => format!("~{}", number(height)),
    geometry::Height::Unknown => "?".to_owned(),
  };
  format!("@{},{} {}×{height} ", number(blocks(position.0)), number(blocks(position.1)), number(width))
}

/// A number of blocks to one decimal place, without a trailing ".0".
fn number(value: f64) -> String {
  let text = format!("{:.1}", value);
  text.strip_suffix(".0").map(str::to_owned).unwrap_or(text)
}

/// "2026-01-03 Sat: " for an item on a calendar page, or its first and last days. The calendar places items by day,
/// so the time of day is left out: it is whatever the item was created with. Dates are taken as stored, without
/// converting between time zones.
fn calendar_prefix(item: &Item) -> String {
  let format = |seconds: i64| {
    time::OffsetDateTime::from_unix_timestamp(seconds).ok().map(|date| {
      let weekday = date.weekday().to_string();
      format!("{:04}-{:02}-{:02} {}", date.year(), u8::from(date.month()), date.day(), &weekday[..3])
    })
  };
  match (format(item.datetime), item.end_datetime.and_then(format)) {
    (Some(start), Some(end)) => format!("{start} – {end}: "),
    (Some(start), None) => format!("{start}: "),
    (None, _) => String::new(),
  }
}

/// How a container lays out its children.
#[derive(Clone, Copy, PartialEq)]
enum Layout {
  /// One row per line with its cells.
  Table,
  /// Notes as Markdown.
  Document,
  /// Bullet lines with a date prefix.
  Calendar,
  /// Bullet lines with a position and size prefix.
  Spatial,
  /// Bullet lines.
  Lines,
}

impl Layout {
  fn of(container: &Item) -> Layout {
    if is_tabular(container) {
      return Layout::Table;
    }
    // A composite is a stack of notes, shown as a document page shows its children.
    if container.item_type == ItemType::Composite {
      return Layout::Document;
    }
    match container.arrange_algorithm.filter(|_| container.item_type == ItemType::Page) {
      Some(ArrangeAlgorithm::Document) => Layout::Document,
      Some(ArrangeAlgorithm::Calendar) => Layout::Calendar,
      Some(ArrangeAlgorithm::SpatialStretch) => Layout::Spatial,
      _ => Layout::Lines,
    }
  }
}

/// A child of a container, or a group of its children.
enum Entry<'a> {
  Item(&'a Item),
  Group(Uid, Vec<&'a Item>),
}

/// Children in display order, with each group in place of its first member. A group id held by only one child is
/// not a group: the other members were moved or deleted.
fn entries<'a>(children: Vec<&'a Item>) -> Vec<Entry<'a>> {
  let mut group_sizes = HashMap::<&Uid, usize>::new();
  for group_id in children.iter().filter_map(|child| child.group_id.as_ref()) {
    *group_sizes.entry(group_id).or_default() += 1;
  }
  let mut written_groups = HashSet::new();
  let mut entries = Vec::new();
  for child in &children {
    match child.group_id.as_ref().filter(|group_id| group_sizes[group_id] >= 2) {
      Some(group_id) => {
        if written_groups.insert(group_id) {
          let members = children.iter().filter(|item| item.group_id.as_ref() == Some(group_id)).copied().collect();
          entries.push(Entry::Group(group_id.clone(), members));
        }
      }
      None => entries.push(Entry::Item(child)),
    }
  }
  entries
}

/// What children sorted by type are grouped by, as the web client groups them: files, images and text by format
/// (their normalized mime type), after the other items by item type.
fn type_sort_key(item: &Item) -> String {
  if is_data_item_type(item.item_type) {
    format!("1{}", item.mime_type.as_deref().unwrap_or(""))
  } else {
    format!("0{}", item.item_type)
  }
}

/// Resolve placements before checking access and following individual cell links.
pub(in crate::web::routes::command) fn mapped_row<'a>(
  db: &'a Db,
  table: &'a Item,
  row: &'a Item,
  holder: &'a Item,
) -> InfuResult<TableRow<'a>> {
  let mut attachments = db.item.get_attachments(&holder.id)?;
  attachments.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
  Ok(TableRow::from_items(table, row, holder, &attachments)?)
}

fn sort_cell<'a>(
  db: &'a Db,
  access: &Access,
  table: &Item,
  placement: &Item,
  row: &'a Item,
  col: usize,
) -> InfuResult<Option<&'a Item>> {
  if col == 0 {
    return Ok(Some(row));
  }
  let mapping = mapped_row(db, table, placement, row)?;
  let Some(id) = mapping.attachment_id(col) else { return Ok(None) };
  let cell = db.item.get(id)?;
  if !access.can_read(db, cell) {
    return Ok(None);
  }
  Ok(access.content(db, cell).filter(|cell| cell.item_type != ItemType::Placeholder))
}

/// Readable children in the order the container displays them.
pub(in crate::web::routes::command) fn readable_children_in_display_order<'a>(
  db: &'a Db,
  access: &Access,
  container: &Item,
) -> InfuResult<Vec<&'a Item>> {
  let mut items = db.item.get_children(&container.id)?;
  items.retain(|item| access.can_read(db, item));
  let by_ordering = |a: &&Item, b: &&Item| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id));
  match container.arrange_algorithm.filter(|_| container.item_type == ItemType::Page) {
    Some(ArrangeAlgorithm::Document) => items.sort_by(by_ordering),
    Some(ArrangeAlgorithm::SpatialStretch) => items.sort_by_key(|item| {
      let position = item.spatial_position_gr.as_ref().map_or((0, 0), |position| (position.y, position.x));
      (position, item.id.clone())
    }),
    Some(ArrangeAlgorithm::Calendar) => {
      items.sort_by(|a, b| a.datetime.cmp(&b.datetime).then_with(|| by_ordering(a, b)))
    }
    _ => match container.order_children_by.as_deref().and_then(SortOrder::parse) {
      Some(order) => {
        struct Keyed<'a> {
          item: &'a Item,
          unresolved: bool,
          type_key: Option<String>,
          value: Option<SortValue>,
          row_value: Option<SortValue>,
        }
        let mut keyed = Vec::with_capacity(items.len());
        for item in items {
          let row = access.content(db, item);
          let cell = match row {
            Some(row) => sort_cell(db, access, container, item, row, order.col)?,
            None => None,
          };
          keyed.push(Keyed {
            item,
            unresolved: row.is_none(),
            type_key: cell.filter(|_| order.key == SortKey::Type).map(type_sort_key),
            value: cell.map(|cell| sorted_as(db, cell)).and_then(item_sort_value),
            row_value: row.filter(|_| order.col > 0).map(|row| sorted_as(db, row)).and_then(item_sort_value),
          });
        }
        // As the client's sortChildren: unresolved links last, a missing cell's type last, ties broken by the row's
        // own value, then by id.
        keyed.sort_by(|a, b| {
          a.unresolved
            .cmp(&b.unresolved)
            .then_with(|| match (&a.type_key, &b.type_key) {
              (Some(a), Some(b)) if order.descending => b.cmp(a),
              (Some(a), Some(b)) => a.cmp(b),
              (a, b) => a.is_none().cmp(&b.is_none()),
            })
            .then_with(|| compare_sort_values(&a.value, &b.value, order.descending))
            .then_with(|| compare_sort_values(&a.row_value, &b.row_value, false))
            .then_with(|| a.item.id.cmp(&b.item.id))
        });
        items = keyed.into_iter().map(|keyed| keyed.item).collect();
      }
      _ => items.sort_by(by_ordering),
    },
  }
  // A list page shows its pinned children in bands above and below the others, in the order the user put them
  // whatever the page is sorted by. Pins mean nothing in other layouts. The sort is stable, so the others keep
  // their order.
  if container.item_type == ItemType::Page && container.arrange_algorithm == Some(ArrangeAlgorithm::List) {
    let band = |item: &Item| match item.pinned_to {
      Some(PinnedTo::Top) => 0,
      None => 1,
      Some(PinnedTo::Bottom) => 2,
    };
    items.sort_by(|a, b| {
      band(a)
        .cmp(&band(b))
        .then_with(|| if a.pinned_to.is_some() { by_ordering(a, b) } else { std::cmp::Ordering::Equal })
    });
  }
  Ok(items)
}

struct Renderer<'a, 'b> {
  db: &'a Db,
  access: &'b Access<'b>,
  /// Containers being expanded, so a link cannot expand a composite inside itself.
  active: HashSet<Uid>,
  data_item_ids: HashSet<Uid>,
  /// Notes cut short and data items, whose text is only in their own fragments, in the order they are rendered.
  untold_item_ids: Vec<Uid>,
  /// Labels search results: pages and tables give their fragment counts, rather than their items or rows.
  search_labels: bool,
  /// The most bytes a whole-document Markdown render may have, and the error given past it. Tool fragments have no
  /// limit: they are bounded by MAX_PLACEMENTS and cut into fragments.
  document_byte_limit: Option<(usize, &'static str)>,
  /// Where the text of each open list level starts in a document, for the notes nested under it.
  document_list: DocumentListColumns,
  /// Pages and tables whose fragment counts the labels need.
  container_item_ids: HashSet<Uid>,
  /// A search result shows attachments matching a search word in the title or field name.
  query_terms: Vec<String>,
  placements: usize,
  unit_item_ids: Vec<Uid>,
  rows: Vec<(Vec<Uid>, Pieces)>,
  /// Set when rendering a page export: the files it refers to.
  export: Option<ExportFiles>,
  /// Whether document blocks carry their links, for fragments to show on request. Off for Markdown and exports, which
  /// never show them, so their byte limit is checked on whole lines of text.
  block_links: bool,
  /// Model reads include the field names in document table headings.
  /// A link item's own link follows what its target shows. A read gives the target's link,
  /// so without its own the link item couldn't be named, and moving or trashing the target's link would move or trash
  /// the target itself. Off for Markdown and exports, which are for people.
  for_model: bool,
}

/// The images and files a page export refers to, in the order first referred to.
#[derive(Default)]
struct ExportFiles {
  ids: Vec<Uid>,
  seen: HashSet<Uid>,
}

impl<'a, 'b> Renderer<'a, 'b> {
  fn new(db: &'a Db, access: &'b Access<'b>) -> Self {
    Renderer {
      db,
      access,
      active: HashSet::new(),
      data_item_ids: HashSet::new(),
      untold_item_ids: Vec::new(),
      search_labels: false,
      document_byte_limit: None,
      document_list: DocumentListColumns::default(),
      container_item_ids: HashSet::new(),
      query_terms: Vec::new(),
      placements: 0,
      unit_item_ids: Vec::new(),
      rows: Vec::new(),
      export: None,
      block_links: true,
      for_model: true,
    }
  }

  /// A block's own link, at `place`, given only on request. A link item's is given always instead, as `[↗ link]`
  /// (see `for_model`): one link per block either way.
  fn block_link(&self, pieces: &mut Pieces, placement: &Item, kind: Option<&'static str>, place: LinkPlace) {
    if placement.item_type == ItemType::Link && self.for_model {
      pieces.text(&BlockLink { item_id: placement.id.clone(), kind: Some("link"), place }.text());
    } else if self.block_links {
      pieces.0.push(Piece::BlockLink(BlockLink { item_id: placement.id.clone(), kind, place }));
    }
  }

  /// A link item's own link, after what its target shows on the line: ` [↗ link](infumap://…)`.
  fn link_item_link(&self, pieces: &mut Pieces, placement: &Item) {
    if placement.item_type == ItemType::Link && self.for_model {
      pieces.text(&BlockLink { item_id: placement.id.clone(), kind: Some("link"), place: LinkPlace::EndOfLine }.text());
    }
  }

  fn visit(&mut self, placement: &Item) -> InfuResult<()> {
    self.placements += 1;
    if self.placements > MAX_PLACEMENTS {
      return Err(format!("Container has more than {MAX_PLACEMENTS} placements; read a smaller container.").into());
    }
    self.unit_item_ids.push(placement.id.clone());
    Ok(())
  }

  fn check_document_bytes(&self, bytes: usize) -> InfuResult<()> {
    match self.document_byte_limit {
      Some((limit, error)) if bytes > limit => Err(error.into()),
      _ => Ok(()),
    }
  }

  /// Readable children in the order the container displays them.
  fn children(&self, container: &Item) -> InfuResult<Vec<&'a Item>> {
    readable_children_in_display_order(self.db, self.access, container)
  }

  /// What a composite's members show, in order, with None for one the chat can't read. Unlike `children`, it keeps
  /// those: the client draws them, so they take up height.
  fn composite_members(&self, composite: &Item) -> InfuResult<Vec<Option<&'a Item>>> {
    let mut members = self.db.item.get_children(&composite.id)?;
    members.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
    Ok(
      members
        .into_iter()
        .map(|member| if self.access.can_read(self.db, member) { self.access.content(self.db, member) } else { None })
        .collect(),
    )
  }

  /// All placements in attachment order. Callers filter access before showing them.
  fn attachments(&self, item: &Item) -> InfuResult<Vec<&'a Item>> {
    let mut items = self.db.item.get_attachments(&item.id)?;
    items.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
    Ok(items)
  }

  fn readable_child_count(&self, container: &Item) -> InfuResult<usize> {
    Ok(self.db.item.get_children(&container.id)?.into_iter().filter(|item| self.access.can_read(self.db, item)).count())
  }

  /// The outline of `container`'s units, with its columns when it is tabular, or its size when it is spatial.
  fn outline(self, heading: String, location: String, container: &Item, units: Vec<Unit>) -> ContainerOutline {
    let tabular = is_tabular(container);
    let preamble = match Layout::of(container) {
      Layout::Table => Some(column_slots(container))
        .filter(|slots| !slots.is_empty())
        .map(|slots| format!("Columns: {}", slots.join(" | "))),
      Layout::Spatial => Some(spatial_legend(container)),
      _ => None,
    };
    ContainerOutline {
      heading,
      location,
      preamble,
      // A neighbour above or below an item can be listed far from it, past a fragment boundary.
      multi_fragment_note: (Layout::of(container) == Layout::Spatial)
        .then_some("Listed top to bottom, then left to right; nearby items may be in different fragments."),
      row_count: tabular.then_some(self.rows.len()),
      item_count: (!tabular)
        .then(|| units.iter().filter_map(|unit| unit.items).map(|(_, last)| last + 1).max())
        .flatten(),
      separator: if Layout::of(container) == Layout::Document { "\n\n" } else { "\n" },
      units,
      rows: self.rows,
      data_item_ids: self.data_item_ids,
      untold_item_ids: self.untold_item_ids,
    }
  }

  fn untold(&mut self, content: &Item) {
    if !self.untold_item_ids.contains(&content.id) {
      self.untold_item_ids.push(content.id.clone());
    }
  }

  /// One unit per entry. A group is a line linking it, then its members beneath it.
  fn layout_units(&mut self, container: &Item, entries: Vec<Entry<'a>>) -> InfuResult<Vec<Unit>> {
    let layout = Layout::of(container);
    let mut units = Vec::new();
    let mut next_item = 0;
    for entry in entries {
      let mut pieces = Pieces::default();
      let first_row = self.rows.len();
      let first_item = next_item;
      match entry {
        Entry::Item(child) => {
          next_item += 1;
          self.entry_item(container, child, 0, &mut pieces)?
        }
        Entry::Group(group_id, members) => {
          next_item += members.len();
          let bullet = if matches!(layout, Layout::Lines | Layout::Calendar | Layout::Spatial) { "- " } else { "" };
          self.document_list.end_lists();
          pieces.text(&format!("{bullet}{} (group, {})", group_link(&group_id), count_label(members.len(), "item")));
          for member in members {
            pieces.text(if layout == Layout::Document { "\n\n" } else { "\n" });
            self.entry_item(container, member, 1, &mut pieces)?;
          }
        }
      }
      let rows = (self.rows.len() > first_row).then(|| (first_row, self.rows.len() - 1));
      let items = Some((first_item, next_item - 1));
      units.push(Unit { pieces, item_ids: std::mem::take(&mut self.unit_item_ids), rows, items });
    }
    Ok(units)
  }

  fn entry_item(&mut self, container: &Item, child: &'a Item, depth: usize, pieces: &mut Pieces) -> InfuResult<()> {
    match Layout::of(container) {
      Layout::Table => {
        pieces.text(&"  ".repeat(depth));
        self.table_row(container, child, pieces)
      }
      // Document pages have no indentation to show grouping with; members follow the group line.
      Layout::Document => self.document_block(child, 0, pieces),
      Layout::Calendar => self.item_lines(child, depth, &calendar_prefix(child), true, pieces),
      Layout::Spatial => {
        let content = self.access.content(self.db, child);
        let members = match content {
          Some(composite) if composite.item_type == ItemType::Composite => self.composite_members(composite)?,
          _ => Vec::new(),
        };
        let prefix = spatial_prefix(child, content, &members);
        self.item_lines(child, depth, &prefix, true, pieces)
      }
      Layout::Lines => self.item_lines(child, depth, "", true, pieces),
    }
  }

  /// A row and its cells on one line, also kept whole for search results.
  fn table_row(&mut self, table: &Item, row: &'a Item, pieces: &mut Pieces) -> InfuResult<()> {
    let first_item = self.unit_item_ids.len();
    let mut row_pieces = Pieces::default();
    let content = self.access.content(self.db, row);
    self.visit(row)?;
    match content {
      None => {
        row_pieces.text("(unavailable link)");
        self.link_item_link(&mut row_pieces, row);
      }
      Some(content) => {
        if content.item_type == ItemType::Note {
          let (label, link_urls) = plain_label(content.title.as_deref().unwrap_or(""));
          let (text, cut) = clamp_text_chars(&label, CELL_MAX_CHARS);
          if cut {
            self.untold(content);
          }
          let text = if cut { format!("{}…", text.trim_end()) } else { text };
          row_pieces.text(&format!("[{}]({})", escape_cell(&escape_label(&text)), link_url(content)));
          // A cut label leaves its links' URLs to the note's own text.
          row_pieces.text(&escape_cell(&note_url_suffix(content, if cut { &[] } else { &link_urls })));
        } else {
          self.label(content, &mut row_pieces)?;
        }
        self.link_item_link(&mut row_pieces, row);
        let mapping = mapped_row(self.db, table, row, content)?;
        let mut last = 0;
        let mut first_extra = true;
        for (column, id) in mapping.ordered_attachments() {
          let cell = self.cell(self.db.item.get(id)?)?;
          if cell.is_empty() {
            continue;
          }
          if let Some(index) = column {
            row_pieces.text(&" | ".repeat(index - last));
            last = index;
          } else {
            row_pieces.text(if first_extra { " · attached: " } else { "; " });
            first_extra = false;
          }
          row_pieces.append(cell);
        }
      }
    }
    self.rows.push((self.unit_item_ids[first_item..].to_vec(), row_pieces.clone()));
    pieces.append(row_pieces);
    Ok(())
  }

  /// A table cell or attachment on one line. Empty for placeholders and attachments the chat cannot read. One shown
  /// as text, with no link of its own (a note, a rating, a divider), gets its block link, so it can be named.
  fn cell(&mut self, attachment: &'a Item) -> InfuResult<Pieces> {
    let mut pieces = Pieces::default();
    if !self.access.can_read(self.db, attachment) || attachment.item_type == ItemType::Placeholder {
      return Ok(pieces);
    }
    if let Some(name) = &attachment.field {
      pieces.text(&field_label(name));
    }
    let content = self.access.content(self.db, attachment);
    self.visit(attachment)?;
    match content {
      None => {
        pieces.text("(unavailable link)");
        self.link_item_link(&mut pieces, attachment);
      }
      Some(content) if content.item_type == ItemType::Note => {
        let text = note_markdown(content.title.as_deref().unwrap_or(""), note_urls(content));
        let (text, truncated) = excerpt(&single_line(&text), CELL_MAX_CHARS);
        if attachment.field.is_some() && text.is_empty() {
          pieces.text("(blank note)");
        } else {
          pieces.text(&escape_cell(&text));
        }
        if truncated {
          self.untold(content);
          pieces.text(&format!("… [more]({})", link_url(content)));
        }
        // A cut note's [more] is its link already.
        if !truncated || attachment.item_type == ItemType::Link {
          self.block_link(&mut pieces, attachment, None, LinkPlace::EndOfLine);
        }
      }
      Some(content) if matches!(content.item_type, ItemType::Rating | ItemType::Divider) => {
        self.label(content, &mut pieces)?;
        self.block_link(&mut pieces, attachment, None, LinkPlace::EndOfLine);
      }
      Some(content) if content.item_type == ItemType::Work => match answer(self.db, content) {
        Some(answer) => {
          match answer.item_type {
            ItemType::Note => {
              let (text, truncated) = excerpt(&single_line(&note_text(answer)), CELL_MAX_CHARS);
              pieces.text(&escape_cell(&text));
              if truncated {
                pieces.text(&format!("… [more]({})", link_url(content)));
              }
            }
            _ => self.label(answer, &mut pieces)?,
          }
          self.work_marker(&mut pieces, content, attachment);
        }
        None => {
          let state = work_state(self.db, self.access, content);
          pieces.text(&format!("(work item, {})", escape_cell(&state)));
          self.block_link(&mut pieces, attachment, None, LinkPlace::EndOfLine);
        }
      },
      Some(content) => {
        self.label(content, &mut pieces)?;
        self.link_item_link(&mut pieces, attachment);
      }
    }
    Ok(pieces)
  }

  /// The work item owns the answer even when the cell is a link to it. Keep the placement link separate.
  fn work_marker(&self, pieces: &mut Pieces, work: &Item, placement: &Item) {
    pieces.text(" [work]");
    self.block_link(pieces, work, None, LinkPlace::LabelTarget);
    let state = work_state(self.db, self.access, work);
    if state != "done" {
      pieces.text(&format!(" ({})", escape_cell(&state).replace('\n', "<br>")));
    }
    self.link_item_link(pieces, placement);
  }

  /// A bullet line for an item, followed by its attachments and, for a composite, its members.
  /// A placement's lines. A top-level note says it is one, as everything else in a listing says what it is: a short
  /// note reads like a title, which a weak model takes for a page to open. Composite members are left plain, under a
  /// line that says what holds them.
  fn item_lines(
    &mut self,
    placement: &'a Item,
    depth: usize,
    prefix: &str,
    top_level: bool,
    pieces: &mut Pieces,
  ) -> InfuResult<()> {
    if depth > MAX_DEPTH {
      return Err("Container is too deeply nested.".into());
    }
    let indent = "  ".repeat(depth);
    let content = self.access.content(self.db, placement);
    self.visit(placement)?;
    pieces.text(&format!("{indent}- {prefix}"));
    let Some(content) = content else {
      pieces.text("(unavailable link)");
      self.link_item_link(pieces, placement);
      return Ok(());
    };
    match content.item_type {
      ItemType::Note => {
        let text = content.title.as_deref().unwrap_or("");
        let urls = note_urls(content);
        let (line, link_urls) = plain_label(text);
        if line.is_empty() {
          pieces.text(&item_link(content));
        } else if line.chars().count() <= LABEL_MAX_CHARS {
          // The label is all of the note, so the URLs of links it dropped follow it.
          pieces.text(&format!("[{}]({}){}", escape_label(&line), link_url(content), note_kind(top_level)));
          pieces.text(&note_url_suffix(content, &link_urls));
        } else {
          let (body, truncated) = excerpt(&note_markdown(text, urls), NOTE_INLINE_MAX_CHARS);
          let label = escape_label(&clamp_label(&line, NOTE_LABEL_MAX_CHARS));
          pieces.text(&format!("[{label}]({}){}: {body}", link_url(content), note_kind(top_level)));
          if truncated {
            self.untold(content);
            let count = note_fragments(content).len();
            pieces.text(&format!("… (truncated; full text in {count} fragment{})", if count == 1 { "" } else { "s" }));
          }
        }
      }
      _ => self.label(content, pieces)?,
    }
    self.link_item_link(pieces, placement);
    let mut attached = Vec::new();
    for attachment in self.attachments(content)? {
      let cell = self.cell(attachment)?;
      if !cell.is_empty() {
        attached.push(cell);
      }
    }
    if !attached.is_empty() {
      pieces.text(&format!("\n{indent}  attached: "));
      for (index, cell) in attached.into_iter().enumerate() {
        if index > 0 {
          pieces.text("; ");
        }
        pieces.append(cell);
      }
    }
    if content.item_type == ItemType::Composite && self.active.insert(content.id.clone()) {
      for member in self.children(content)? {
        pieces.text("\n");
        self.item_lines(member, depth + 1, "", false, pieces)?;
      }
      self.active.remove(&content.id);
    }
    Ok(())
  }

  /// A note in a document page as Markdown, or any other item as a linked line.
  /// A document page's or composite's children as Markdown blocks, in display order.
  fn document_body(&mut self, page: &'a Item) -> InfuResult<String> {
    self.active.insert(page.id.clone());
    let mut body = String::new();
    let counts = HashMap::new();
    for child in self.children(page)? {
      let mut pieces = Pieces::default();
      self.document_block(child, 0, &mut pieces)?;
      let block = pieces.render(&counts);
      if block.trim().is_empty() {
        continue;
      }
      if !body.is_empty() {
        body.push_str("\n\n");
      }
      self.check_document_bytes(body.len().saturating_add(block.len()))?;
      body.push_str(&block);
    }
    Ok(body)
  }

  fn document_block(&mut self, placement: &'a Item, depth: usize, pieces: &mut Pieces) -> InfuResult<()> {
    if depth > MAX_DEPTH {
      return Err("Container is too deeply nested.".into());
    }
    let content = self.access.content(self.db, placement);
    self.visit(placement)?;
    let Some(content) = content else {
      pieces.text("(unavailable link)");
      self.link_item_link(pieces, placement);
      return Ok(());
    };
    if !matches!(content.item_type, ItemType::Note | ItemType::Composite) {
      self.document_list.end_lists();
    }
    match content.item_type {
      ItemType::Note => {
        let markdown = self.document_list.note_markdown(content);
        let fenced = markdown.lines().last().is_some_and(|line| {
          let line = line.trim_start();
          line.starts_with("```") || line.starts_with("~~~")
        });
        pieces.text(&markdown);
        self.block_link(pieces, placement, None, if fenced { LinkPlace::NextLine } else { LinkPlace::EndOfLine });
      }
      ItemType::Divider => {
        pieces.text("---");
        self.block_link(pieces, placement, None, LinkPlace::NextLine);
      }
      ItemType::Composite if self.active.insert(content.id.clone()) => {
        self.block_link(pieces, placement, Some("composite"), LinkPlace::LineBefore);
        for (index, member) in self.children(content)?.into_iter().enumerate() {
          if index > 0 {
            pieces.text("\n\n");
          }
          self.document_block(member, depth + 1, pieces)?;
        }
        self.active.remove(&content.id);
      }
      // A table is always written out whole, however long: tables in documents range from a few rows to thousands,
      // and every rule tried for when to give a link instead had exceptions. A long one is cut into fragments with
      // its header repeated.
      ItemType::Table => self.document_table_markdown(placement, content, true, pieces)?,
      // A work item is its answer, written out as that item is. A model is told the work item and its state first; an
      // export, for a person, has only the answer.
      ItemType::Work if answer(self.db, content).is_some() => {
        let answer = answer(self.db, content).expect("checked above");
        if self.export.is_none() {
          pieces.text(&format!("{}:", work_heading(self.db, self.access, content)));
          self.block_link(pieces, placement, None, LinkPlace::EndOfLine);
          pieces.text("\n\n");
        }
        self.document_block(answer, depth + 1, pieces)?;
      }
      _ => {
        self.label(content, pieces)?;
        self.block_link(pieces, placement, None, LinkPlace::EndOfLine);
      }
    }
    if self.export.is_some() {
      // A table page is exported as document blocks. Keep all its attachments, in that view's order.
      let table_page = placement
        .parent_id
        .as_ref()
        .and_then(|id| self.db.item.get(id).ok())
        .filter(|parent| depth == 0 && is_tabular(parent) && self.access.can_read_contents(self.db, parent));
      let attachments = match table_page {
        Some(table) => mapped_row(self.db, table, placement, content)?
          .ordered_attachments()
          .map(|(_, id)| self.db.item.get(id))
          .collect::<InfuResult<Vec<_>>>()?,
        None if content.item_type == ItemType::Table => Vec::new(),
        None => self.attachments(content)?,
      };
      for attachment in attachments {
        if attachment.item_type == ItemType::Placeholder || !self.access.can_read(self.db, attachment) {
          continue;
        }
        let mut attached = Pieces::default();
        self.document_block(attachment, depth + 1, &mut attached)?;
        if !attached.render(&HashMap::new()).trim().is_empty() {
          pieces.text("\n\n");
          if let Some(name) = &attachment.field {
            pieces.text(&format!("Field {}\n\n", Value::from(name.clone())));
          }
          pieces.append(attached);
        }
      }
    }
    if let Some(Piece::Text(text)) = pieces.0.last() {
      self.check_document_bytes(text.len())?;
    }
    Ok(())
  }

  /// A table as a GFM table, with a header row even when the table hides it, since GFM requires one. With `title`, a
  /// title the table shows comes first, in bold. `placement` is the table, or a link to it, as it sits in the page.
  fn document_table_markdown(
    &mut self,
    placement: &Item,
    table: &'a Item,
    title: bool,
    pieces: &mut Pieces,
  ) -> InfuResult<()> {
    let columns = table.table_columns.as_deref().unwrap_or(&[]);
    let visible = table.number_of_visible_columns.map_or(columns.len(), |count| count.max(0) as usize);
    let columns = &columns[..visible.min(columns.len())];
    if columns.is_empty() {
      return self.label(table, pieces);
    }
    let table_title = table.title.as_deref().map(single_line).filter(|title| !title.is_empty());
    let shows_title = !TableFlags::from_bits_truncate(table.flags.unwrap_or(0)).contains(TableFlags::HideTitle);
    if let Some(table_title) = table_title.filter(|_| title && shows_title) {
      pieces.text(&format!("**{table_title}**"));
      self.block_link(pieces, placement, Some("table"), LinkPlace::EndOfLine);
      pieces.text("\n\n");
    } else {
      self.block_link(pieces, placement, Some("table"), LinkPlace::LineBefore);
    }
    let markdown_row = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
    let header = format!(
      "{}\n{}",
      markdown_row(columns.iter().map(|column| escape_cell(&single_line(&column.name))).collect()),
      markdown_row(
        columns
          .iter()
          .map(|column| match column.align.map(|align| align.as_str()) {
            Some("center") => ":---:".to_owned(),
            Some("right") => "---:".to_owned(),
            _ => "---".to_owned(),
          })
          .collect(),
      )
    );
    pieces.text(&header);
    pieces.0.push(Piece::TableRowsStart { header, table_id: placement.id.clone() });
    for row in self.children(table)? {
      self.visit(row)?;
      pieces.text("\n| ");
      self.document_table_cell(row, "", pieces);
      if let Some(content) = self.access.content(self.db, row) {
        let mapping = mapped_row(self.db, table, row, content)?;
        // Markdown represents the visible view. Unnamed values share
        // column zero and never introduce additional pipes or headings.
        for id in mapping.inline {
          self.document_table_attachment(id, " · ", pieces)?;
        }
        for destination in &mapping.cells[1..columns.len()] {
          pieces.text(" | ");
          if let RowCell::Attachment(id) = destination {
            self.document_table_attachment(id, "", pieces)?;
          }
        }
      } else {
        pieces.text(&" | ".repeat(columns.len() - 1));
      }
      pieces.text(" |");
      if let Some(Piece::Text(text)) = pieces.0.last() {
        self.check_document_bytes(text.len())?;
      }
    }
    pieces.0.push(Piece::TableRowsEnd);
    Ok(())
  }

  fn document_table_attachment(&mut self, id: &Uid, prefix: &str, pieces: &mut Pieces) -> InfuResult<()> {
    let cell = self.db.item.get(id)?;
    if !self.access.can_read(self.db, cell) {
      return Ok(());
    }
    self.visit(cell)?;
    self.document_table_cell(cell, prefix, pieces);
    Ok(())
  }

  fn document_table_cell(&mut self, placement: &'a Item, prefix: &str, pieces: &mut Pieces) {
    let Some(item) = self.access.content(self.db, placement) else {
      self.link_item_link(pieces, placement);
      return;
    };
    let text = match item.item_type {
      ItemType::Placeholder => return,
      ItemType::Note => note_markdown_with_marks(item),
      ItemType::Work => {
        let answer = answer(self.db, item).map(|answer| match answer.item_type {
          ItemType::Note => note_markdown_with_marks(answer),
          _ if self.export.is_some() => self.export_label(answer),
          _ => item_link(answer),
        });
        match answer {
          _ if self.export.is_some() => answer.unwrap_or_default(),
          Some(text) if self.for_model => {
            pieces.text(prefix);
            pieces.text(&escape_cell(&text.replace('\n', "<br>")));
            self.work_marker(pieces, item, placement);
            return;
          }
          Some(text) => match work_state(self.db, self.access, item).as_str() {
            "done" => text,
            state => format!("{text} (work item, {state})"),
          },
          None => format!("(work item, {})", work_state(self.db, self.access, item)),
        }
      }
      _ if self.export.is_some() => self.export_label(item),
      _ => item_link(item),
    };
    let row = placement.relationship_to_parent == RelationshipToParent::Child;
    if text.is_empty() && !row {
      return;
    }
    pieces.text(prefix);
    pieces.text(&escape_cell(&text.replace('\n', "<br>")));
    if row || matches!(placement.item_type, ItemType::Link | ItemType::Note | ItemType::Work) {
      self.block_link(pieces, placement, None, LinkPlace::EndOfLine);
    }
  }

  /// A search hit's linked label, then links to the attachments whose titles hold a search word: an item's title entry
  /// holds its attachments' titles, so these may be why it matched. At most a few, each with a short label.
  fn record_label(&mut self, content: &'a Item) -> InfuResult<Pieces> {
    let mut pieces = self.hit_label(content, HIT_NOTE_MAX_CHARS, true)?;
    let mut attachments = self.attachments(content)?;
    attachments.retain(|item| {
      let title = self.access.content(self.db, item).and_then(|content| content.title.as_deref());
      item.item_type != ItemType::Placeholder
        && self.access.can_read(self.db, item)
        && (title.is_some_and(|title| sentence_matches_query_terms(title, &self.query_terms))
          || item.field.as_deref().is_some_and(|field| sentence_matches_query_terms(field, &self.query_terms)))
    });
    for (index, attachment) in attachments.iter().take(HIT_ATTACHMENTS_MAX).enumerate() {
      pieces.text(if index == 0 { " · attached: " } else { "; " });
      if let Some(name) = &attachment.field {
        pieces.text(&field_label(name));
      }
      match self.access.content(self.db, attachment) {
        None => pieces.text("(unavailable link)"),
        Some(content) => pieces.append(self.hit_label(content, NOTE_LABEL_MAX_CHARS, false)?),
      }
    }
    if attachments.len() > HIT_ATTACHMENTS_MAX {
      pieces.text(&format!("; +{} more", attachments.len() - HIT_ATTACHMENTS_MAX));
    }
    Ok(pieces)
  }

  /// Where a hit's record and the pages above it are linked from: " · linked from: …" for the subject, the item the
  /// result stands for, and " (linked from …)" for each page above it, keyed by page id. People often link a page
  /// rather than the items in it, so the page holding a hit may be what places it in context. A place is given once
  /// on a line, and never when it is on the hit's path already.
  fn record_backlinks(&mut self, hit: &'a Item, subject: &'a Item, home_page_id: &Uid) -> (Pieces, Vec<(Uid, Pieces)>) {
    let mut path = vec![hit];
    while let Some(parent) = path.last().and_then(|item| self.parent(item)).filter(|_| path.len() <= MAX_DEPTH) {
      path.push(parent);
    }
    let mut seen = path.iter().map(|item| item.id.clone()).collect::<HashSet<_>>();
    let mut placed = |renderer: &mut Self, item: &'a Item, max: usize| {
      let own_container_id = listing_placement(renderer.db, item).map(|(container, _)| container.id.clone());
      let places = renderer.backlink_places(&item.id, home_page_id, own_container_id.as_ref(), &seen);
      seen.extend(places.iter().take(max).map(|place| place.id.clone()));
      (!places.is_empty()).then(|| renderer.place_links(&places, max).unwrap_or_default())
    };
    let mut backlinks = Pieces::default();
    if let Some(links) = placed(self, subject, HIT_BACKLINKS_MAX) {
      backlinks.text(" · also linked from: ");
      backlinks.append(links);
    }
    let subject_index = path.iter().position(|item| item.id == subject.id).unwrap_or(0);
    let mut ancestor_backlinks = Vec::new();
    for ancestor in path.iter().skip(subject_index + 1) {
      if let Some(links) = placed(self, ancestor, HIT_ANCESTOR_BACKLINKS_MAX) {
        let mut pieces = Pieces::default();
        pieces.text(" (also linked from ");
        pieces.append(links);
        pieces.text(")");
        ancestor_backlinks.push((ancestor.id.clone(), pieces));
      }
    }
    (backlinks, ancestor_backlinks)
  }

  fn parent(&self, item: &Item) -> Option<&'a Item> {
    self.db.item.get(item.parent_id.as_ref().filter(|parent_id| !is_empty_uid(parent_id))?).ok()
  }

  /// The places that link to `target_id`, the most recently changed first and each once: the page or table listing
  /// each link, and each note linking to it with an infumap:// URL. Places on the page holding the target, in `seen`,
  /// outside the home tree (such as the trash, the dock or scope definitions) or that the chat cannot read are left
  /// out.
  fn backlink_places(
    &self,
    target_id: &Uid,
    home_page_id: &Uid,
    own_container_id: Option<&Uid>,
    seen: &HashSet<Uid>,
  ) -> Vec<&'a Item> {
    let mut sources = Vec::new();
    for source_id in self.db.item.get_linked_from_ids(target_id) {
      let Ok(source) = self.db.item.get(&source_id) else {
        continue;
      };
      if !self.access.can_read(self.db, source) || root_id(self.db, source) != Some(home_page_id) {
        continue;
      }
      let Some((container, _)) = listing_placement(self.db, source) else {
        continue;
      };
      if !self.access.can_read(self.db, container) || Some(&container.id) == own_container_id {
        continue;
      }
      let place = match source.item_type {
        ItemType::Link => container,
        ItemType::Note => source,
        _ => continue,
      };
      if !seen.contains(&place.id) {
        sources.push((source.last_modified_date, place));
      }
    }
    sources.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    let mut distinct = HashSet::new();
    sources.into_iter().map(|(_, place)| place).filter(|place| distinct.insert(&place.id)).collect()
  }

  /// Links to at most `max` of `places`, separated by "; ", then "; +N more" for the rest. A note is shown by its
  /// short label, anything else by its link.
  fn place_links(&mut self, places: &[&'a Item], max: usize) -> InfuResult<Pieces> {
    let mut pieces = Pieces::default();
    for (index, place) in places.iter().take(max).enumerate() {
      if index > 0 {
        pieces.text("; ");
      }
      if place.item_type == ItemType::Note {
        pieces.append(self.hit_label(place, NOTE_LABEL_MAX_CHARS, false)?);
      } else {
        pieces.text(&item_link(place));
      }
    }
    if places.len() > max {
      pieces.text(&format!("; +{} more", places.len() - max));
    }
    Ok(pieces)
  }

  /// A linked label. A note is its text, cut short with the number of fragments holding all of it. A search result's
  /// own note says it is one even when whole: a short note reads like a title, which a weak model takes for a page
  /// to open.
  fn hit_label(&mut self, content: &'a Item, note_max_chars: usize, is_result: bool) -> InfuResult<Pieces> {
    let mut pieces = Pieces::default();
    if content.item_type != ItemType::Note {
      self.label(content, &mut pieces)?;
      return Ok(pieces);
    }
    match note_label(content, note_max_chars) {
      None => pieces.text(&item_link(content)),
      Some((label, truncated)) => {
        pieces.text(&format!("[{}]({})", escape_label(&label), link_url(content)));
        if truncated {
          let count = note_fragments(content).len();
          pieces.text(&format!(" (note, {})", count_label(count, "fragment")));
        } else if is_result {
          pieces.text(" (note)");
        }
      }
    }
    Ok(pieces)
  }

  /// A linked title and what kind of item it is. Notes are rendered by their callers.
  fn label(&mut self, content: &'a Item, pieces: &mut Pieces) -> InfuResult<()> {
    if self.export.is_some() {
      pieces.text(&self.export_label(content));
      return Ok(());
    }
    match content.item_type {
      // A search result says how many reads a page or table takes. Its items or rows are given where it is read, and
      // where its parent lists it: never both counts on one line, which a weak model could mix up.
      ItemType::Page | ItemType::Table if self.search_labels => {
        self.container_item_ids.insert(content.id.clone());
        pieces.text(&format!("{} ({}", item_link(content), content.item_type.as_str()));
        pieces.fragment_count(&content.id);
        let columns = if is_tabular(content) && self.access.can_read_contents(self.db, content) {
          column_slots(content)
        } else {
          Vec::new()
        };
        if !columns.is_empty() {
          pieces.text(&format!("; columns: {}", columns.join(" | ")));
        }
        pieces.text(")");
      }
      // A page inside a granted page, outside the scope: its count would be 0, which reads as empty.
      ItemType::Page if !self.access.can_read_contents(self.db, content) => {
        pieces.text(&format!("{} (page, outside this chat's scope)", item_link(content)));
      }
      ItemType::Page => {
        let count = self.readable_child_count(content)?;
        pieces.text(&format!("{} (page, {count} item{})", item_link(content), if count == 1 { "" } else { "s" }));
      }
      ItemType::Table => {
        let count = self.readable_child_count(content)?;
        pieces.text(&format!("{} (table, {count} row{}", item_link(content), if count == 1 { "" } else { "s" }));
        let columns = column_slots(content);
        if !columns.is_empty() {
          pieces.text(&format!("; columns: {}", columns.join(" | ")));
        }
        pieces.text(")");
      }
      ItemType::Composite => {
        // The count says the members listed beneath are all of them, so the model need not read it again.
        let count = count_label(self.readable_child_count(content)?, "item");
        let repeated = if self.active.contains(&content.id) { ", shown above" } else { "" };
        pieces.text(&format!("[composite]({}) (composite, {count}{repeated})", link_url(content)));
      }
      ItemType::File | ItemType::Text | ItemType::Image | ItemType::Search => {
        self.data_item_ids.insert(content.id.clone());
        self.untold(content);
        let kind = if crate::ai::chat_transcripts::is_chat_item(content) { "chat" } else { content.item_type.as_str() };
        pieces.text(&format!("{} ({}", item_link(content), kind));
        if content.item_type == ItemType::File
          && let Some(mime_type) = content.mime_type.as_deref().filter(|mime_type| !mime_type.is_empty())
        {
          pieces.text(&format!(", {mime_type}"));
        }
        pieces.fragment_count(&content.id);
        pieces.text(")");
      }
      ItemType::Rating => pieces.text(&format!("rating {}", content.rating.unwrap_or(0))),
      ItemType::Divider => pieces.text("---"),
      ItemType::Placeholder => pieces.text("(empty)"),
      ItemType::Note => pieces.text(&item_link(content)),
      ItemType::Link | ItemType::Password => {
        pieces.text(&format!("{} ({})", item_link(content), content.item_type.as_str()))
      }
      // A work item is its answer, as a note is its text, with its state: an answer can be out of date, or an
      // earlier one kept after a failed run.
      ItemType::Work => {
        pieces.text(&work_heading(self.db, self.access, content));
        match answer(self.db, content) {
          Some(answer) if answer.item_type == ItemType::Note => {
            let (body, truncated) = excerpt(&note_text(answer), NOTE_INLINE_MAX_CHARS);
            pieces.text(&format!(": {body}"));
            if truncated {
              let count = work_fragments_with_access(self.db, self.access, content).len();
              pieces
                .text(&format!("… (truncated; full text in {count} fragment{})", if count == 1 { "" } else { "s" }));
            }
          }
          Some(answer) => {
            pieces.text(": ");
            self.label(answer, pieces)?;
          }
          None => {}
        }
      }
    }
    Ok(())
  }
}

impl<'a> Renderer<'a, '_> {
  /// An item in a page export, for a person rather than a model: an image is shown, a file linked, both carried in
  /// the export, and counts and kinds left out. Passwords are never readable here, so are never exported: an export
  /// file is copied around more carelessly than the instance it came from.
  fn export_label(&mut self, content: &'a Item) -> String {
    match content.item_type {
      ItemType::Password | ItemType::Placeholder => String::new(),
      ItemType::Rating => format!("rating {}", content.rating.unwrap_or(0)),
      ItemType::Divider => "---".to_owned(),
      // Only a composite inside itself gets here: others are expanded.
      ItemType::Composite => format!("[composite]({})", link_url(content)),
      // A work item is its answer. One without shows as itself, as any item the export can't carry does.
      ItemType::Work => match answer(self.db, content) {
        Some(answer) if answer.item_type == ItemType::Note => note_markdown_with_marks(answer),
        Some(answer) => self.export_label(answer),
        None => item_link(content),
      },
      _ if is_exported_data_item(content) => {
        if let Some(export) = self.export.as_mut()
          && export.seen.insert(content.id.clone())
        {
          export.ids.push(content.id.clone());
        }
        let link = item_link(content);
        if content.item_type == ItemType::Image { format!("!{link}") } else { link }
      }
      _ => item_link(content),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::web::routes::command::scope::test_db::TestDb;
  use infusdk::item::TableFlags;

  fn columns(names: &[&str]) -> Vec<TableColumn> {
    names.iter().map(|name| TableColumn { width_gr: 4 * GRID_SIZE, name: (*name).to_owned(), align: None }).collect()
  }

  fn page(arrange: ArrangeAlgorithm, order: &str, names: &[&str]) -> Item {
    Item::new_page(
      None,
      vec![],
      Vector { x: 0, y: 0 },
      GRID_SIZE,
      RelationshipToParent::Child,
      "page",
      order,
      0,
      0,
      0,
      2.0,
      60 * GRID_SIZE,
      arrange,
      1,
      1.5,
      36,
      7.0,
      1.0,
      columns(names),
      names.len() as i64,
    )
  }

  fn table(order: &str, names: &[&str]) -> Item {
    let parent = "0".repeat(32);
    let columns = columns(names);
    let count = columns.len() as i64;
    let flags = TableFlags::None;
    Item::new_table(
      &parent,
      vec![],
      Vector { x: 0, y: 0 },
      GRID_SIZE,
      GRID_SIZE,
      RelationshipToParent::Child,
      "t",
      flags,
      columns,
      count,
      order,
    )
  }

  #[test]
  fn sortable_containers_say_how_their_children_are_ordered() {
    let order = |item: &Item| children_order(item);
    assert_eq!(order(&page(ArrangeAlgorithm::List, "", &[])).as_deref(), Some("manual order"));
    assert_eq!(order(&page(ArrangeAlgorithm::Grid, "value[ASC]", &[])).as_deref(), Some("sorted by title A→Z"));
    assert_eq!(order(&page(ArrangeAlgorithm::Catalog, "value[DESC]", &[])).as_deref(), Some("sorted by title Z→A"));
    assert_eq!(order(&page(ArrangeAlgorithm::Justified, "type[ASC]", &[])).as_deref(), Some("sorted by type"));
    assert_eq!(
      order(&table("value@1[DESC]", &["Name", "Status"])).as_deref(),
      Some("sorted by column \"Status\" (1), descending")
    );
    assert_eq!(order(&table("value[ASC]", &["Name"])).as_deref(), Some("sorted by column \"Name\" (0), ascending"));
    assert_eq!(order(&table("value@1[ASC]", &["Name", ""])).as_deref(), Some("sorted by column 1, ascending"));
    let table_page = page(ArrangeAlgorithm::Table, "value@1[DESC]", &["Title", "Due"]);
    assert_eq!(order(&table_page).as_deref(), Some("sorted by column \"Due\" (1), descending"));
    // A position or date decides where children go on these, never a sort.
    for arrange in [ArrangeAlgorithm::SpatialStretch, ArrangeAlgorithm::Document, ArrangeAlgorithm::Calendar] {
      assert_eq!(order(&page(arrange, "value[ASC]", &[])), None, "{arrange:?}");
    }
  }

  impl TestDb {
    async fn arranged_page(&mut self, parent_id: &Uid, title: &str, arrange: ArrangeAlgorithm, order: &str) -> Uid {
      self.page_as(parent_id, title, arrange, order, RelationshipToParent::Child).await
    }

    async fn attached_page(&mut self, parent_id: &Uid, title: &str) -> Uid {
      self.page_as(parent_id, title, ArrangeAlgorithm::List, "", RelationshipToParent::Attachment).await
    }

    async fn page_as(
      &mut self,
      parent_id: &Uid,
      title: &str,
      arrange: ArrangeAlgorithm,
      order: &str,
      relationship: RelationshipToParent,
    ) -> Uid {
      let item = Item::new_page(
        Some(parent_id),
        vec![],
        Vector { x: 0, y: 0 },
        GRID_SIZE,
        relationship,
        title,
        order,
        0,
        0,
        0,
        2.0,
        60 * GRID_SIZE,
        arrange,
        1,
        1.5,
        36,
        7.0,
        1.0,
        vec![TableColumn { width_gr: 480, name: "Title".to_owned(), align: None }],
        1,
      );
      self.add(item).await
    }

    async fn table(&mut self, parent_id: &Uid, title: &str, columns: &[&str]) -> Uid {
      let columns = columns
        .iter()
        .map(|name| TableColumn { width_gr: 4 * GRID_SIZE, name: (*name).to_owned(), align: None })
        .collect::<Vec<_>>();
      let count = columns.len() as i64;
      let item = Item::new_table(
        parent_id,
        vec![],
        Vector { x: 0, y: 0 },
        8 * GRID_SIZE,
        8 * GRID_SIZE,
        RelationshipToParent::Child,
        title,
        TableFlags::None,
        columns,
        count,
        "",
      );
      self.add(item).await
    }

    async fn composite(&mut self, parent_id: &Uid) -> Uid {
      self
        .non_note(parent_id, "", |item| {
          item.item_type = ItemType::Composite;
          item.title = None;
        })
        .await
    }

    async fn placeholder(&mut self, parent_id: &Uid) -> Uid {
      self.add(Item::new_placeholder(parent_id, vec![])).await
    }

    fn outline(&self, container_id: &Uid) -> ContainerOutline {
      container_outline(&self.db, &Access { user_id: &self.user_id, scope: None, granted: None }, container_id).unwrap()
    }

    fn texts(&self, container_id: &Uid) -> Vec<String> {
      self
        .outline(container_id)
        .fragments(&HashMap::new(), false)
        .fragments
        .into_iter()
        .map(|fragment| fragment.text)
        .collect()
    }
  }

  fn body(text: &str) -> &str {
    text.split_once('\n').map_or("", |(_, body)| body)
  }

  #[tokio::test]
  async fn table_rows_are_packed_with_the_header_in_every_fragment() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let table = t.table(&home, "Tasks", &["Name", "Status", "Notes", "Due"]).await;
    let mut rows = Vec::new();
    for index in 0..120 {
      let row =
        t.note(&table, &format!("Row {index:03} with a reasonably long name"), RelationshipToParent::Child).await;
      let status = t.note(&row, "Active", RelationshipToParent::Attachment).await;
      t.set_field(&status, "Status").await;
      let due = t.note(&row, &format!("2026-01-{:02}", index % 28 + 1), RelationshipToParent::Attachment).await;
      t.set_field(&due, "Due").await;
      rows.push(row);
    }

    let fragments = t.outline(&table).fragments(&HashMap::new(), false).fragments;
    assert!(fragments.len() > 2, "120 rows do not fit one fragment");
    let last = fragments.len() - 1;
    let mut seen_rows = Vec::new();
    for (ordinal, fragment) in fragments.iter().enumerate() {
      let mut lines = fragment.text.lines();
      let heading = lines.next().unwrap();
      assert!(
        heading.starts_with(&format!("[Tasks](infumap://{table}) (table, manual order) in [test](infumap://{home})"))
      );
      assert!(heading.contains(&format!("fragment {ordinal} of 0–{last}")));
      assert!(heading.contains("of 120"));
      assert_eq!(lines.next(), Some("Columns: 0 \"Name\" (row item) | 1 \"Status\" | 2 \"Notes\" | 3 \"Due\""));
      let body = lines.collect::<Vec<_>>();
      assert!(body.join("\n").chars().count() <= FRAGMENT_MAX_CHARS);
      for line in body {
        assert!(
          line.contains(" | field \"Status\" — Active |  | field \"Due\" — 2026-01-") && !line.ends_with(' '),
          "{line}"
        );
        let row_id = line.split("(infumap://").nth(1).unwrap().split(')').next().unwrap();
        seen_rows.push(row_id.to_owned());
      }
    }
    assert_eq!(seen_rows, rows, "every row once, in order, with trailing empty cells dropped");
    assert!(fragments[0].text.lines().next().unwrap().contains("rows 1–"));
  }

  #[tokio::test]
  async fn children_sort_by_value_and_by_table_column() {
    fn rating(stars: i64, relationship: RelationshipToParent) -> impl FnOnce(&mut Item) {
      move |item| {
        item.item_type = ItemType::Rating;
        item.relationship_to_parent = relationship;
        item.title = None;
        item.rating = Some(stars);
        item.rating_type = Some(infusdk::item::RatingType::Star);
        item.spatial_width_gr = None;
        item.flags = None;
      }
    }
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();

    let page = t.arranged_page(&home, "Ratings", ArrangeAlgorithm::List, "").await;
    let two = t.non_note(&page, "", rating(2, RelationshipToParent::Child)).await;
    let untitled = t.note(&page, "", RelationshipToParent::Child).await;
    let five = t.non_note(&page, "", rating(5, RelationshipToParent::Child)).await;
    let text = t.note(&page, "a note", RelationshipToParent::Child).await;
    let ten = t.note(&page, "10", RelationshipToParent::Child).await;

    let table = t.table(&home, "Scores", &["Name", "Score"]).await;
    let mut rows = HashMap::new();
    for (name, score) in
      [("b", Some("3")), ("d", None), ("e", Some("10")), ("a", Some("3")), ("c", Some("")), ("f", Some("9"))]
    {
      let row = t.note(&table, name, RelationshipToParent::Child).await;
      if let Some(score) = score {
        let id = match score {
          "3" => t.non_note(&row, "", rating(3, RelationshipToParent::Attachment)).await,
          "" => t.placeholder(&row).await,
          _ => t.note(&row, score, RelationshipToParent::Attachment).await,
        };
        if !score.is_empty() {
          t.set_field(&id, "Score").await;
        }
      }
      rows.insert(row, name);
    }

    let access = Access { user_id: &t.user_id, scope: None, granted: None };
    let sorted = |container_id: &Uid, order: &str| {
      let mut container = t.db.item.get(container_id).unwrap().clone();
      container.order_children_by = Some(order.to_owned());
      readable_children_in_display_order(&t.db, &access, &container)
        .unwrap()
        .into_iter()
        .map(|item| item.id.clone())
        .collect::<Vec<_>>()
    };
    // Numbers before text, empty last in both directions.
    assert_eq!(sorted(&page, "value[ASC]"), [two.clone(), five.clone(), ten.clone(), text.clone(), untitled.clone()]);
    assert_eq!(sorted(&page, "value[DESC]"), [text, ten, five, two, untitled]);
    assert_eq!(sorted(&page, "title[ASC]"), sorted(&page, "value[ASC]"), "the key before item log v41");

    let names = |order: &str| sorted(&table, order).iter().map(|id| rows[id]).collect::<String>();
    assert_eq!(names("value[ASC]"), "abcdef");
    // Rows with the same score are in name order, whatever the direction. A placeholder or missing cell is empty.
    assert_eq!(names("value@1[ASC]"), "abfecd");
    assert_eq!(names("value@1[DESC]"), "efabcd");
    assert_eq!(names("type@1[ASC]"), "feabcd");
    assert_eq!(names("value@2[ASC]"), "abcdef", "no row has a cell there");
  }

  #[tokio::test]
  async fn composites_and_groups_are_never_split() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let list = t.arranged_page(&home, "List", ArrangeAlgorithm::List, "").await;
    let spatial = t.arranged_page(&home, "Spatial", ArrangeAlgorithm::SpatialStretch, "").await;
    let filler = "word ".repeat(30);
    let group_id = new_uid();
    for index in 0..60 {
      t.note(&list, &format!("{index} {filler}"), RelationshipToParent::Child).await;
      t.note_with(&spatial, &format!("{index} {filler}"), |item| {
        item.spatial_position_gr = Some(Vector { x: 0, y: index * 10 })
      })
      .await;
      if index == 30 {
        let composite = t.composite(&list).await;
        for member in ["first member", "second member", "third member"] {
          t.note(&composite, member, RelationshipToParent::Child).await;
        }
        for (member, y) in [("group a", 301), ("group b", 302), ("group c", 303)] {
          let group_id = group_id.clone();
          t.note_with(&spatial, member, |item| {
            item.spatial_position_gr = Some(Vector { x: 0, y });
            item.group_id = Some(group_id);
          })
          .await;
        }
      }
    }

    for (page, members) in
      [(&list, ["first member", "second member", "third member"]), (&spatial, ["group a", "group b", "group c"])]
    {
      let texts = t.texts(page);
      assert!(texts.len() > 1);
      let holding = texts.iter().filter(|text| members.iter().any(|member| text.contains(member))).collect::<Vec<_>>();
      assert_eq!(holding.len(), 1, "one fragment holds the whole unit");
      assert!(members.iter().all(|member| holding[0].contains(member)));
    }
    let note = "; nearby items may be in different fragments.";
    assert!(
      t.texts(&spatial).iter().all(|text| text.lines().nth(1).unwrap().ends_with(note)),
      "said in every fragment"
    );
    assert!(t.texts(&list).iter().all(|text| !text.contains(note)), "only on spatial pages");
    let group_text = t.texts(&spatial).into_iter().find(|text| text.contains("group a")).unwrap();
    assert!(
      group_text.contains(&format!("- [group](infumap://{group_id}) (group, 3 items)\n  - @0,5 1×~7 [group a]")),
      "{group_text}"
    );
    let composite_text = t.texts(&list).into_iter().find(|text| text.contains("first member")).unwrap();
    assert!(composite_text.contains("(composite, 3 items)\n  - [first member]"));
  }

  #[tokio::test]
  async fn groups_are_shown_in_every_layout_and_read_on_their_own() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let mut pages = Vec::new();
    for (title, arrange) in [
      ("List", ArrangeAlgorithm::List),
      ("Grid", ArrangeAlgorithm::Grid),
      ("Doc", ArrangeAlgorithm::Document),
      ("Tabular", ArrangeAlgorithm::Table),
    ] {
      let page = t.arranged_page(&home, title, arrange, "").await;
      let group_id = new_uid();
      t.note(&page, "solo", RelationshipToParent::Child).await;
      let mut members = Vec::new();
      for member in ["g one", "g two"] {
        let group_id = group_id.clone();
        members.push(t.note_with(&page, member, |item| item.group_id = Some(group_id)).await);
      }
      let stale = new_uid();
      let lone = t.note_with(&page, "lone", |item| item.group_id = Some(stale.clone())).await;
      pages.push((page, group_id, members, stale, lone));
    }
    let texts = pages.iter().map(|(page, ..)| t.texts(page)[0].clone()).collect::<Vec<_>>();
    let group_line = |index: usize| format!("[group](infumap://{}) (group, 2 items)", pages[index].1);
    let member_link =
      |index: usize, member: usize, title: &str| format!("[{title}](infumap://{})", pages[index].2[member]);
    for index in [0, 1] {
      // Group members are the page's own children, so their notes say what they are; table rows do not.
      let expected = format!(
        "\n- {}\n  - {} (note)\n  - {} (note)\n",
        group_line(index),
        member_link(index, 0, "g one"),
        member_link(index, 1, "g two")
      );
      assert!(texts[index].contains(&expected), "{}", texts[index]);
    }
    assert!(texts[2].contains(&format!("\n\n{}\n\ng one\n\ng two\n\n", group_line(2))), "{}", texts[2]);
    assert!(texts[3].contains(&format!(
      "\n{}\n  {}\n  {}\n",
      group_line(3),
      member_link(3, 0, "g one"),
      member_link(3, 1, "g two")
    )));
    assert!(texts[3].contains("rows 1–4 of 4"), "group members are still counted as rows: {}", texts[3]);
    for ((_, _, _, stale, _), text) in pages.iter().zip(&texts) {
      assert!(!text.contains(stale.as_str()) && text.contains("lone"), "a lone member is no group: {text}");
    }

    let (list, group_id, members, stale, lone) = &pages[0];
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let access = Access { user_id: &user_id, scope: None, granted: None };
    let group = group_fragments(&db, &access, group_id, false).await.unwrap();
    let text = &group.fragments[0].text;
    assert!(text.starts_with(&format!("[group](infumap://{group_id}) (group, 2 items) in ")), "{text}");
    let position = format!(" › [List](infumap://{list}) · items 1–2 of 2\n");
    assert!(text.contains(&position), "a single fragment has no position, but gives its items: {text}");
    assert!(
      text.ends_with(&format!(
        "\n- [g one](infumap://{}) (note)\n- [g two](infumap://{}) (note)",
        members[0], members[1]
      )),
      "{text}"
    );
    let tabular = group_fragments(&db, &access, &pages[3].1, false).await.unwrap();
    assert!(
      tabular.fragments[0].text.contains("· rows 1–2 of 2\nColumns: 0 \"Title\" (row item)\n"),
      "{}",
      tabular.fragments[0].text
    );
    assert_eq!(
      group_fragments(&db, &access, stale, false).await.err().map(|e| e.to_string()),
      Some("Item was not found.".to_owned())
    );

    let listings = hit_listings(&db, &access, &[members[0].clone(), lone.clone()], "").await;
    assert_eq!(listings[&members[0]].group_id.as_ref(), Some(group_id));
    assert_eq!(listings[lone].group_id, None);
  }

  #[tokio::test]
  async fn an_oversized_document_note_is_split_across_fragments() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let document = t.arranged_page(&home, "Doc", ArrangeAlgorithm::Document, "").await;
    let paragraph = (0..700).map(|index| format!("w{index}")).collect::<Vec<_>>().join(" ");
    t.note(&document, "Intro", RelationshipToParent::Child).await;
    t.note(&document, &paragraph, RelationshipToParent::Child).await;

    let texts = t.texts(&document);
    assert!(texts.len() >= 2);
    let rejoined = texts.iter().map(|text| body(text)).collect::<Vec<_>>().join(" ");
    assert_eq!(single_line(&rejoined), single_line(&format!("Intro {paragraph}")));
    // The split note is counted in every fragment holding part of it.
    let headers = texts.iter().map(|text| text.lines().next().unwrap()).collect::<Vec<_>>();
    assert!(headers.len() >= 3 && headers[0].ends_with(" · items 1–1 of 2"), "{headers:?}");
    assert!(headers[1..].iter().all(|header| header.ends_with(" · items 2–2 of 2")), "{headers:?}");
  }

  #[tokio::test]
  async fn document_notes_are_markdown_without_per_note_links() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let document = t.arranged_page(&home, "Doc", ArrangeAlgorithm::Document, "").await;
    t.note_with(&document, "Title", |item| item.flags = Some(NoteFlags::Heading1.bits())).await;
    t.note_with(&document, "see the docs here", |item| {
      item.urls = Some(vec![NoteUrl { start: 8, end: 12, url: "https://example.com".to_owned() }]);
    })
    .await;
    t.note_with(&document, "point", |item| item.flags = Some((NoteFlags::Bullet1 | NoteFlags::Indent1).bits())).await;
    t.note_with(&document, "deep", |item| {
      item.flags = Some((NoteFlags::Bullet1 | NoteFlags::Indent1 | NoteFlags::Indent2).bits());
    })
    .await;
    t.note_with(&document, "let x = 1;", |item| item.flags = Some(NoteFlags::Code.bits())).await;

    let texts = t.texts(&document);
    assert_eq!(texts.len(), 1);
    assert_eq!(
      body(&texts[0]),
      "# Title\n\nsee the [docs](https://example.com) here\n\n  - point\n\n      - deep\n\n```\nlet x = 1;\n```"
    );
  }

  #[tokio::test]
  async fn document_lists_nest_under_their_parents_text_and_code_fences_outrun_backticks() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let document = t.arranged_page(&home, "Doc", ArrangeAlgorithm::Document, "").await;
    let level = |flags: NoteFlags, level: i64| {
      let indent = match level {
        1 => NoteFlags::Indent1.bits(),
        2 => NoteFlags::Indent2.bits(),
        3 => (NoteFlags::Indent1 | NoteFlags::Indent2).bits(),
        _ => 0,
      };
      Some(flags.bits() | indent)
    };
    t.note_with(&document, "first", |item| item.flags = level(NoteFlags::Numbered, 0)).await;
    t.note_with(&document, "under it", |item| item.flags = level(NoteFlags::Bullet1, 1)).await;
    t.note_with(&document, "deeper", |item| item.flags = level(NoteFlags::Numbered, 2)).await;
    t.note_with(&document, "said under deeper", |item| item.flags = level(NoteFlags::None, 3)).await;
    t.note_with(&document, "a ``` b", |item| item.flags = level(NoteFlags::Code, 1)).await;
    t.note_with(&document, "Heading", |item| item.flags = level(NoteFlags::Heading2, 0)).await;
    t.note_with(&document, "orphan paragraph", |item| item.flags = level(NoteFlags::None, 2)).await;

    let texts = t.texts(&document);
    assert_eq!(
      body(&texts[0]),
      "1. first\n\n   - under it\n\n     1. deeper\n\n        said under deeper\n\n   ````\n   a ``` b\n   ````\n\n\
       ## Heading\n\norphan paragraph"
    );
  }

  #[tokio::test]
  async fn document_notes_keep_bold_and_italic_nested_with_their_links() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let document = t.arranged_page(&home, "Doc", ArrangeAlgorithm::Document, "").await;
    // "bold " ends in a space, which is moved outside the mark; "both" is bold and italic; the link covers "link it"
    // and the italic "it here" crosses its end.
    t.note_with(&document, "bold both plain link it here", |item| {
      item.inline_marks = Some(vec![0, 5, 1, 5, 9, 3, 21, 28, 2]);
      item.urls = Some(vec![NoteUrl { start: 16, end: 23, url: "https://example.com".to_owned() }]);
    })
    .await;

    let texts = t.texts(&document);
    assert_eq!(body(&texts[0]), "**bold** ***both*** plain [link *it*](https://example.com)* here*");
  }

  #[tokio::test]
  async fn document_tables_are_written_out_whole_and_repeat_their_header_when_split() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let document = t.arranged_page(&home, "Doc", ArrangeAlgorithm::Document, "").await;
    t.note(&document, "Intro", RelationshipToParent::Child).await;
    let small = t.table(&document, "Prices", &["Item", "Cost"]).await;
    let row = t.note_with(&small, "Tea", |item| item.inline_marks = Some(vec![0, 3, 1])).await;
    let value = t.note(&row, "a|b", RelationshipToParent::Attachment).await;
    t.set_field(&value, "Cost").await;
    let password = t
      .non_note(&document, "", |item| {
        item.item_type = ItemType::Password;
        item.title = None;
        item.text = Some("hunter2".to_owned());
      })
      .await;
    let large = t.table(&document, "Log", &["When", "What"]).await;
    let mut item = t.db.item.get(&large).unwrap().clone();
    item.flags = Some(TableFlags::HideTitle.bits());
    t.db.item.update(&item).await.unwrap();
    for index in 0..150 {
      let row = t.note(&large, &format!("2026-01-{:02} {index:03}", index % 28 + 1), RelationshipToParent::Child).await;
      let value = t.note(&row, "an entry long enough to need a few fragments", RelationshipToParent::Attachment).await;
      t.set_field(&value, "What").await;
    }

    let texts = t.texts(&document);
    let header = "| When | What |\n| --- | --- |";
    assert!(
      body(&texts[0]).starts_with(&format!(
        "Intro\n\n**Prices**\n\n| Item | Cost |\n| --- | --- |\n| **Tea** | a\\|b |\n\n{header}\n"
      )),
      "{}",
      texts[0]
    );
    // Passwords are never read into chats or exports, not even as a link.
    assert!(texts.len() >= 3 && !texts.iter().any(|text| text.contains("hunter2") || text.contains(password.as_str())));
    assert!(!texts.iter().any(|text| text.contains("**Log**")), "a hidden table title is left out");
    let mut rows = Vec::new();
    for text in &texts[1..] {
      // Each fragment after the first starts among the rows, so it repeats the header.
      assert!(body(text).starts_with(&format!("{header}\n| 2026-")), "{text}");
      assert!(body(text).chars().count() <= FRAGMENT_MAX_CHARS, "{text}");
    }
    for text in &texts {
      rows.extend(body(text).lines().filter(|line| line.starts_with("| 2026-")).map(str::to_owned));
    }
    assert_eq!(rows.len(), 150);
    assert!(rows.iter().enumerate().all(|(index, row)| row.contains(&format!(" {index:03} |"))));

    // A chat attachment and an export hold the same table, whole.
    let user_id = t.user_id.clone();
    let access = Access { user_id: &user_id, scope: None, granted: None };
    let exported = item_markdown(&t.db, &access, t.db.item.get(&document).unwrap(), 1 << 20, "too large").unwrap();
    assert_eq!(exported.matches("| 2026-").count(), 150);
    assert_eq!(exported.matches(header).count(), 1);
    let table_alone = item_markdown(&t.db, &access, t.db.item.get(&small).unwrap(), 1 << 20, "too large").unwrap();
    assert_eq!(table_alone, "| Item | Cost |\n| --- | --- |\n| **Tea** | a\\|b |");
    assert_eq!(
      item_markdown(&t.db, &access, t.db.item.get(&document).unwrap(), 100, "too large").unwrap_err().message(),
      "too large"
    );
    assert!(item_markdown(&t.db, &access, t.db.item.get(&home).unwrap(), 1 << 20, "too large").is_err());
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let (whole, _) = whole_container(&db, &access, &document).await.unwrap();
    assert_eq!(whole.matches("| 2026-").count(), 150);
  }

  #[tokio::test]
  async fn block_links_are_put_in_without_moving_fragment_boundaries() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let document = t.arranged_page(&home, "Doc", ArrangeAlgorithm::Document, "").await;
    let intro = t.note(&document, "Intro", RelationshipToParent::Child).await;
    let code = t.note_with(&document, "let x = 1;", |item| item.flags = Some(NoteFlags::Code.bits())).await;
    let divider = Item::new_divider(
      &document,
      vec![],
      Vector { x: 0, y: 0 },
      4 * GRID_SIZE,
      GRID_SIZE,
      RelationshipToParent::Child,
      infusdk::item::DividerDirection::Horizontal,
    );
    let divider = t.add(divider).await;
    let composite = t.composite(&document).await;
    let first = t.note(&composite, "First", RelationshipToParent::Child).await;
    let second = t.note(&composite, "Second", RelationshipToParent::Child).await;
    let prices = t.table(&document, "Prices", &["Item", "Cost"]).await;
    let tea = t.note(&prices, "Tea", RelationshipToParent::Child).await;
    let tea_cost = t.note(&tea, "3", RelationshipToParent::Attachment).await;
    t.set_field(&tea_cost, "Cost").await;
    let log = t.table(&document, "Log", &["When", "What"]).await;
    let mut item = t.db.item.get(&log).unwrap().clone();
    item.flags = Some(TableFlags::HideTitle.bits());
    t.db.item.update(&item).await.unwrap();
    let mut rows = Vec::new();
    let mut entries = Vec::new();
    for index in 0..150 {
      let row = t.note(&log, &format!("2026-01-{:02} {index:03}", index % 28 + 1), RelationshipToParent::Child).await;
      entries
        .push(t.note(&row, "an entry long enough to need a few fragments", RelationshipToParent::Attachment).await);
      t.set_field(entries.last().unwrap(), "What").await;
      rows.push(row);
    }

    let outline = t.outline(&document);
    let plain = outline.fragments(&HashMap::new(), false).fragments;
    let linked = outline.fragments(&HashMap::new(), true).fragments;
    assert!(plain.len() >= 3);
    assert_eq!(plain.len(), linked.len());
    let link = |id: &Uid| format!("[↗](infumap://{id})");
    assert!(
      body(&linked[0].text).starts_with(&format!(
        "Intro {}\n\n```\nlet x = 1;\n```\n{}\n\n---\n{}\n\n[↗ composite](infumap://{composite})\nFirst {}\n\n\
         Second {}\n\n**Prices** [↗ table](infumap://{prices})\n\n| Item | Cost |\n| --- | --- |\n| Tea {} | 3 {} |",
        link(&intro),
        link(&code),
        link(&divider),
        link(&first),
        link(&second),
        link(&tea),
        link(&tea_cost),
      )),
      "{}",
      linked[0].text
    );
    // A hidden title leaves the table's link on a line of its own; a row's is in its first cell.
    let log_start = format!(
      "[↗ table](infumap://{log})\n| When | What |\n| --- | --- |\n| 2026-01-01 000 {} | an entry long enough to need a \
       few fragments {} |",
      link(&rows[0]),
      link(&entries[0])
    );
    assert!(body(&linked[1].text).starts_with(&log_start), "{}", linked[1].text);
    for text in &linked[2..] {
      // A fragment starting among a table's rows repeats the table's link with its header.
      assert!(body(&text.text).starts_with(&format!("[↗ table](infumap://{log})\n| When | What |\n")), "{}", text.text);
    }
    let links =
      [&intro, &code, &divider, &first, &second, &tea, &tea_cost].into_iter().chain(&rows).chain(&entries).map(link);
    let removed = links
      .flat_map(|link| [format!(" {link}"), format!("\n{link}")])
      .chain([&prices, &log, &composite].into_iter().flat_map(|id| {
        [
          format!(" [↗ table](infumap://{id})"),
          format!("[↗ table](infumap://{id})\n"),
          format!("[↗ composite](infumap://{id})\n"),
        ]
      }))
      .collect::<Vec<_>>();
    for (plain, linked) in plain.iter().zip(&linked) {
      let mut text = linked.text.clone();
      for link in &removed {
        text = text.replace(link.as_str(), "");
      }
      assert_eq!(text, plain.text, "the same fragment, links aside");
      let units =
        |fragment: &ContainerFragment| fragment.units.iter().map(|unit| unit.item_ids.clone()).collect::<Vec<_>>();
      assert_eq!(units(plain), units(linked));
    }
    let user_id = t.user_id.clone();
    let access = Access { user_id: &user_id, scope: None, granted: None };
    let exported = item_markdown(&t.db, &access, t.db.item.get(&document).unwrap(), 1 << 20, "too large").unwrap();
    assert!(!exported.contains('↗'), "Markdown never has them");
  }

  #[tokio::test]
  async fn link_items_carry_their_own_links_wherever_they_are_shown() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let target = t.page(&home, "Target").await;
    let shown = format!("[Target](infumap://{target}) (page, 0 items)");
    let own = |id: &Uid| format!(" [↗ link](infumap://{id})");

    let list = t.arranged_page(&home, "List", ArrangeAlgorithm::List, "").await;
    let in_list = t.link(&list, &target).await;
    assert_eq!(body(&t.texts(&list)[0]), format!("- {shown}{}", own(&in_list)));

    let spatial = t.arranged_page(&home, "Spatial", ArrangeAlgorithm::SpatialStretch, "").await;
    let on_canvas = t.link(&spatial, &target).await;
    assert!(t.texts(&spatial)[0].ends_with(&format!("{shown}{}", own(&on_canvas))), "{}", t.texts(&spatial)[0]);

    let table = t.table(&home, "Places", &["Name", "See also"]).await;
    let row_link = t.link(&table, &target).await;
    let row = t.note(&table, "Paris", RelationshipToParent::Child).await;
    let cell_link = t
      .add(Item::new_link(
        &row,
        vec![],
        Vector { x: 0, y: 0 },
        GRID_SIZE,
        GRID_SIZE,
        RelationshipToParent::Attachment,
        &target,
      ))
      .await;
    t.set_field(&cell_link, "See also").await;
    let table_text = t.texts(&table)[0].clone();
    assert!(table_text.contains(&format!("\n{shown}{}\n", own(&row_link))), "a row: {table_text}");
    assert!(
      table_text.contains(&format!(" | field \"See also\" — {shown}{}", own(&cell_link))),
      "a cell: {table_text}"
    );

    // In a document page a link block has its own link without block links; with them, it is still the one link.
    let document = t.arranged_page(&home, "Doc", ArrangeAlgorithm::Document, "").await;
    t.note(&document, "Intro", RelationshipToParent::Child).await;
    let in_document = t.link(&document, &target).await;
    let outline = t.outline(&document);
    for linked in [false, true] {
      let text = outline.fragments(&HashMap::new(), linked).fragments[0].text.clone();
      assert!(text.ends_with(&format!("\n\n{shown}{}", own(&in_document))), "{text}");
      assert_eq!(text.matches(&in_document.to_string()).count(), 1, "{text}");
    }
    let user_id = t.user_id.clone();
    let access = Access { user_id: &user_id, scope: None, granted: None };
    let exported = item_markdown(&t.db, &access, t.db.item.get(&document).unwrap(), 1 << 20, "too large").unwrap();
    assert!(!exported.contains('↗'), "Markdown is for people: {exported}");
  }

  #[tokio::test]
  async fn cells_and_attachments_shown_as_text_get_their_links_on_request() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let list = t.arranged_page(&home, "List", ArrangeAlgorithm::List, "").await;
    let tagged = t.note(&list, "tagged", RelationshipToParent::Child).await;
    let urgent = t.note(&tagged, "urgent", RelationshipToParent::Attachment).await;
    let stars = t
      .non_note(&tagged, "", |item| {
        item.item_type = ItemType::Rating;
        item.relationship_to_parent = RelationshipToParent::Attachment;
        item.title = None;
        item.rating = Some(3);
        item.rating_type = Some(infusdk::item::RatingType::Star);
        item.spatial_width_gr = None;
        item.flags = None;
      })
      .await;
    let table = t.table(&home, "Inns", &["Name", "Website"]).await;
    let inn = t.note(&table, "Kyoto Inn", RelationshipToParent::Child).await;
    let website = t.note(&inn, "kyotoinn.example", RelationshipToParent::Attachment).await;
    t.set_field(&website, "Website").await;
    let link = |id: &Uid| format!(" [↗](infumap://{id})");

    let fragment =
      |t: &TestDb, id: &Uid, linked: bool| t.outline(id).fragments(&HashMap::new(), linked).fragments[0].text.clone();
    assert!(fragment(&t, &list, false).ends_with("\n  attached: urgent; rating 3"), "{}", fragment(&t, &list, false));
    let linked = fragment(&t, &list, true);
    assert!(linked.ends_with(&format!("\n  attached: urgent{}; rating 3{}", link(&urgent), link(&stars))), "{linked}");
    assert!(fragment(&t, &table, false).ends_with(" | field \"Website\" — kyotoinn.example"));
    let linked = fragment(&t, &table, true);
    assert!(linked.ends_with(&format!(" | field \"Website\" — kyotoinn.example{}", link(&website))), "{linked}");

    // Read on its own, an item's attachments follow block links too.
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let access = Access { user_id: &user_id, scope: None, granted: None };
    assert_eq!(attached_line(&db, &access, &tagged, false).await.unwrap(), "attached: urgent; rating 3");
    assert_eq!(
      attached_line(&db, &access, &tagged, true).await.unwrap(),
      format!("attached: urgent{}; rating 3{}", link(&urgent), link(&stars))
    );
  }

  #[tokio::test]
  async fn a_page_export_carries_the_images_and_files_the_page_shows() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.arranged_page(&home, "Holiday", ArrangeAlgorithm::Grid, "").await;
    let elsewhere = t.page(&home, "Elsewhere").await;
    let image = |item: &mut Item| {
      item.item_type = ItemType::Image;
      item.mime_type = Some("image/jpeg".to_owned());
    };
    let a = t.non_note(&page, "a.jpg", image).await;
    let b = t.non_note(&elsewhere, "b.jpg", image).await;
    t.link(&page, &b).await;
    // Shown twice, carried once.
    t.link(&page, &a).await;
    let pdf = t
      .non_note(&page, "plan.pdf", |item| {
        item.item_type = ItemType::File;
        item.mime_type = Some("application/pdf".to_owned());
      })
      .await;
    let note = t.note(&page, "Day one", RelationshipToParent::Child).await;
    let c = t
      .non_note(&note, "c.jpg", |item| {
        image(item);
        item.relationship_to_parent = RelationshipToParent::Attachment;
      })
      .await;
    let table = t.table(&page, "Receipts", &["What", "Scan"]).await;
    let row = t.note(&table, "Dinner", RelationshipToParent::Child).await;
    let d = t
      .non_note(&row, "d.jpg", |item| {
        image(item);
        item.relationship_to_parent = RelationshipToParent::Attachment;
      })
      .await;
    t.set_field(&d, "Scan").await;
    let child = t.page(&page, "Day two").await;
    t.non_note(&child, "e.jpg", image).await;
    t.non_note(&page, "", |item| {
      item.item_type = ItemType::Password;
      item.title = None;
      item.text = Some("hunter2".to_owned());
    })
    .await;

    let user_id = t.user_id.clone();
    let access = Access { user_id: &user_id, scope: None, granted: None };
    let (markdown, files) =
      page_export_markdown(&t.db, &access, t.db.item.get(&page).unwrap(), 1 << 20, "too large").unwrap();
    assert_eq!(files, vec![a.clone(), b.clone(), pdf.clone(), c.clone(), d.clone()]);
    assert_eq!(
      markdown,
      format!(
        "![a.jpg](infumap://{a})\n\n![b.jpg](infumap://{b})\n\n![a.jpg](infumap://{a})\n\n[plan.pdf](infumap://{pdf})\n\n\
         Day one\n\n![c.jpg](infumap://{c})\n\n**Receipts**\n\n| What | Scan |\n| --- | --- |\n\
         | Dinner | ![d.jpg](infumap://{d}) |\n\n[Day two](infumap://{child})"
      )
    );
    // Open as Markdown is unchanged: no attachments, and labels as before.
    let document = t.arranged_page(&home, "Doc", ArrangeAlgorithm::Document, "").await;
    t.link(&document, &note).await;
    let shown = item_markdown(&t.db, &access, t.db.item.get(&document).unwrap(), 1 << 20, "too large").unwrap();
    assert_eq!(shown, "Day one");
  }

  #[tokio::test]
  async fn a_composite_is_exported_as_its_notes() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let composite = t.composite(&home).await;
    t.note_with(&composite, "Steps", |item| item.flags = Some(NoteFlags::Heading3.bits())).await;
    t.note_with(&composite, "one", |item| item.flags = Some(NoteFlags::Bullet1.bits())).await;
    let user_id = t.user_id.clone();
    let access = Access { user_id: &user_id, scope: None, granted: None };
    let exported = item_markdown(&t.db, &access, t.db.item.get(&composite).unwrap(), 1 << 20, "too large").unwrap();
    assert_eq!(exported, "### Steps\n\n- one");
  }

  #[tokio::test]
  async fn spatial_children_start_with_their_position_and_size() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let spatial = t.arranged_page(&home, "Spatial", ArrangeAlgorithm::SpatialStretch, "").await;
    let at = |x: f64, y: f64| Some(Vector { x: (x * GRID_SIZE as f64) as i64, y: (y * GRID_SIZE as f64) as i64 });
    let page = t.page(&spatial, "Review").await;
    let mut item = t.db.item.get(&page).unwrap().clone();
    (item.spatial_position_gr, item.spatial_width_gr) = (at(2.0, 1.0), Some(10 * GRID_SIZE));
    t.db.item.update(&item).await.unwrap();
    t.non_note(&spatial, "photo.jpg", |item| {
      item.item_type = ItemType::Image;
      (item.spatial_position_gr, item.spatial_width_gr) = (at(14.0, 1.0), Some(6 * GRID_SIZE));
      item.image_size_px = Some(Dimensions { w: 400, h: 300 });
    })
    .await;
    // 40 characters on 27-character lines of a 10-block note: two lines, estimated.
    t.note_with(&spatial, &"x".repeat(40), |item| {
      (item.spatial_position_gr, item.spatial_width_gr) = (at(0.0, 8.5), Some(10 * GRID_SIZE));
    })
    .await;
    t.note_with(&spatial, "boxed", |item| {
      item.spatial_position_gr = at(4.0, 8.5);
      item.flags = Some(NoteFlags::ExplicitHeight.bits());
      item.spatial_height_gr = Some(3 * GRID_SIZE);
    })
    .await;
    let link = t.link(&spatial, &page).await;
    let mut item = t.db.item.get(&link).unwrap().clone();
    (item.spatial_position_gr, item.spatial_width_gr) = (at(21.0, 1.0), Some(4 * GRID_SIZE));
    t.db.item.update(&item).await.unwrap();
    // A heading (1.5) and two lines of text (2) with a gap (0.15) between: 3.65, rounded up to half a block.
    let composite = t.composite(&spatial).await;
    let mut item = t.db.item.get(&composite).unwrap().clone();
    (item.spatial_position_gr, item.spatial_width_gr) = (at(30.0, 1.0), Some(10 * GRID_SIZE));
    t.db.item.update(&item).await.unwrap();
    t.note_with(&composite, "Kyoto", |item| item.flags = Some(NoteFlags::Heading2.bits())).await;
    t.note_with(&composite, &"y".repeat(40), |_| {}).await;
    t.non_note(&spatial, "report.pdf", |item| {
      item.item_type = ItemType::File;
      (item.spatial_position_gr, item.spatial_width_gr) = (at(30.0, 8.5), Some(6 * GRID_SIZE));
    })
    .await;

    let text = &t.texts(&spatial)[0];
    let mut lines = text.lines().skip(1);
    assert_eq!(
      lines.next().unwrap(),
      "Page area 60×30 blocks. Items start with @x,y w×h in blocks from the top left. A height with ~ is estimated: \
       text sets it, laid out in the user's font. ? is unknown."
    );
    let prefixes =
      lines.filter(|line| line.starts_with("- ")).map(|line| line.split(" [").next().unwrap()).collect::<Vec<_>>();
    assert_eq!(
      prefixes,
      [
        "- @2,1 10×5",
        "- @14,1 6×4.5",
        "- @21,1 4×2",
        "- @30,1 10×~4",
        "- @0,8.5 10×~2",
        "- @4,8.5 1×3",
        "- @30,8.5 6×~1"
      ],
      "{text}"
    );
  }

  #[tokio::test]
  async fn hits_show_only_attachments_holding_a_search_word_and_an_attachment_is_its_own_result() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let doc = t.arranged_page(&home, "Doc", ArrangeAlgorithm::Document, "").await;
    let mut ids = Vec::new();
    for page in [&home, &doc] {
      let item = t.note(page, "Vendor review", RelationshipToParent::Child).await;
      let tag = t.note(&item, "fat cat", RelationshipToParent::Attachment).await;
      let long_text = "Notes from the call with the vendor about pricing and the renewal terms";
      let long = t.note(&item, long_text, RelationshipToParent::Attachment).await;
      let notes = t.attached_page(&item, "Notes").await;
      let mut matching = Vec::new();
      for extra in ["cats four", "cat five", "cat six"] {
        matching.push(t.note(&item, extra, RelationshipToParent::Attachment).await);
      }
      ids.push((item, tag, long, notes, matching));
    }
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let access = Access { user_id: &user_id, scope: None, granted: None };
    let hits = ids.iter().flat_map(|(item, tag, ..)| [item.clone(), tag.clone()]).collect::<Vec<_>>();
    let listings = hit_listings(&db, &access, &hits, "vendor cat").await;

    for (page, (item, tag, long, notes, matching)) in [&home, &doc].into_iter().zip(&ids) {
      // Only attachments holding a search word may be why the item matched: "Notes" holds none, and "cats" matches
      // by its stem.
      let expected = format!(
        "[Vendor review](infumap://{item}) (note) · attached: [fat cat](infumap://{tag}); [Notes from the call with the \
         vendor…](infumap://{long}) (note, 1 fragment); [cats four](infumap://{}); [cat five](infumap://{}); +1 more",
        matching[0], matching[1]
      );
      assert_eq!(listings[item].text, expected);
      assert!(!listings[item].text.contains(notes.as_str()));

      // An attachment is its own result, after its item, which the location marks.
      let attachment = &listings[tag];
      assert_eq!(
        (&attachment.subject_id, attachment.text.as_str()),
        (tag, format!("attached: [fat cat](infumap://{tag}) (note)").as_str())
      );
      assert_eq!(attachment.ancestor_marks.get(item).map(|mark| mark.suffix.as_str()), Some(" (note)"));
      assert_eq!(attachment.container_id.as_ref(), Some(page), "a document page's attachment is located by its item");
    }
  }

  #[tokio::test]
  async fn hits_show_where_their_item_is_linked_from() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let bookings = t.page(&home, "Bookings").await;
    let booking = t.note(&bookings, "Four Seasons booking", RelationshipToParent::Child).await;
    let mut modified = 1_000;
    let mut touch = async |t: &mut TestDb, item_id: &Uid| {
      let mut item = t.db.item.get(item_id).unwrap().clone();
      modified += 1;
      item.last_modified_date = modified;
      t.db.item.update(&item).await.unwrap();
    };
    let mut pages = Vec::new();
    for title in ["oldest", "older", "malaysia"] {
      let page = t.page(&home, title).await;
      for _ in 0..2 {
        // A page linking twice is listed once.
        let link = t.link(&page, &booking).await;
        touch(&mut t, &link).await;
      }
      pages.push(page);
    }
    let journal = t.page(&home, "Journal").await;
    let text = "Booked the hotel for three nights in April";
    let note = t
      .note_with(&journal, text, |item| {
        item.urls = Some(vec![NoteUrl { start: 0, end: 6, url: format!("infumap://{booking}") }])
      })
      .await;
    touch(&mut t, &note).await;
    for page in [&bookings, &t.trash_id.clone(), &t.dock_id.clone()] {
      let link = t.link(page, &booking).await;
      touch(&mut t, &link).await;
    }
    let lonely = t.note(&bookings, "not linked", RelationshipToParent::Child).await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let access = Access { user_id: &user_id, scope: None, granted: None };

    let listings = hit_listings(&db, &access, &[booking.clone(), lonely.clone()], "").await;
    let expected = format!(
      "[Four Seasons booking](infumap://{booking}) (note) · also linked from: [Booked the hotel for three nights in…](infumap://\
       {note}) (note, 1 fragment); [malaysia](infumap://{}); [older](infumap://{}); +1 more",
      pages[2], pages[1]
    );
    assert_eq!(listings[&booking].text, expected, "own page, trash and dock links are left out");
    assert_eq!(listings[&lonely].text, format!("[not linked](infumap://{lonely}) (note)"));
  }

  #[tokio::test]
  async fn hits_show_where_the_pages_above_them_are_linked_from() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let bookings = t.page(&home, "bookings").await;
    let dated = t.page(&bookings, "2025-02-27 -> 2025-03-01").await;
    let booking = t.note(&dated, "Mandarin Oriental", RelationshipToParent::Child).await;
    let receipt = t.note(&dated, "receipt", RelationshipToParent::Child).await;
    let malaysia = t.page(&home, "malaysia").await;
    let index = t.page(&home, "travel index").await;
    t.link(&malaysia, &dated).await;
    t.link(&malaysia, &receipt).await;
    t.link(&index, &bookings).await;
    // A link on the page directly above, or on a page the path already names, adds nothing.
    t.link(&bookings, &dated).await;
    t.link(&home, &dated).await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let access = Access { user_id: &user_id, scope: None, granted: None };

    let listings = hit_listings(&db, &access, &[booking.clone(), receipt.clone()], "").await;
    let booking_listing = &listings[&booking];
    assert_eq!(booking_listing.text, format!("[Mandarin Oriental](infumap://{booking}) (note)"));
    assert_eq!(
      booking_listing.ancestor_backlinks,
      HashMap::from([
        (dated.clone(), format!(" (also linked from [malaysia](infumap://{malaysia}))")),
        (bookings.clone(), format!(" (also linked from [travel index](infumap://{index}))")),
      ])
    );
    let receipt_listing = &listings[&receipt];
    assert_eq!(
      receipt_listing.text,
      format!("[receipt](infumap://{receipt}) (note) · also linked from: [malaysia](infumap://{malaysia})")
    );
    assert!(!receipt_listing.ancestor_backlinks.contains_key(&dated), "malaysia is given once on a line");
  }

  #[tokio::test]
  async fn hits_on_table_pages_are_shown_as_rows() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.arranged_page(&home, "Contacts", ArrangeAlgorithm::Table, "").await;
    let mut contacts = t.db.item.get(&page).unwrap().clone();
    contacts.table_columns = Some(columns(&["Name", "Email"]));
    contacts.number_of_visible_columns = Some(2);
    t.db.item.update(&contacts).await.unwrap();
    let row = t.note(&page, "Alice", RelationshipToParent::Child).await;
    let cell = t.note(&row, "alice@example.com", RelationshipToParent::Attachment).await;
    t.set_field(&cell, "Email").await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let access = Access { user_id: &user_id, scope: None, granted: None };

    let listings = hit_listings(&db, &access, &[row.clone(), cell.clone()], "").await;
    let row_text = format!("[Alice](infumap://{row}) | field \"Email\" — alice@example.com");
    for hit in [&row, &cell] {
      assert_eq!((&listings[hit].subject_id, &listings[hit].text), (&row, &row_text));
    }
  }

  #[tokio::test]
  async fn hits_on_calendar_pages_carry_their_day() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let calendar = t.arranged_page(&home, "Calendar", ArrangeAlgorithm::Calendar, "").await;
    // 2026-01-01 at 23:30, a Thursday: the time is left out, and the day is taken as stored.
    let dentist = t.note_with(&calendar, "dentist", |item| item.datetime = 1_767_310_200).await;
    let trip = t
      .note_with(&calendar, "trip", |item| {
        item.datetime = 1_767_225_600;
        item.end_datetime = Some(1_767_398_400);
      })
      .await;
    let composite = t.composite(&calendar).await;
    let mut item = t.db.item.get(&composite).unwrap().clone();
    item.datetime = 1_767_398_400;
    t.db.item.update(&item).await.unwrap();
    let member = t.note(&composite, "packing", RelationshipToParent::Child).await;
    let elsewhere = t.note_with(&home, "not on a calendar", |item| item.datetime = 1_767_225_600).await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let access = Access { user_id: &user_id, scope: None, granted: None };

    let listings =
      hit_listings(&db, &access, &[dentist.clone(), trip.clone(), member.clone(), elsewhere.clone()], "").await;
    assert_eq!(listings[&dentist].text, format!("2026-01-01 Thu: [dentist](infumap://{dentist}) (note)"));
    assert_eq!(listings[&trip].text, format!("2026-01-01 Thu – 2026-01-03 Sat: [trip](infumap://{trip}) (note)"));
    assert_eq!(
      listings[&member].text,
      format!("2026-01-03 Sat: [packing](infumap://{member}) (note)"),
      "the composite's day"
    );
    assert_eq!(listings[&elsewhere].text, format!("[not on a calendar](infumap://{elsewhere}) (note)"));
  }

  #[tokio::test]
  async fn children_follow_spatial_title_and_calendar_order() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let spatial = t.arranged_page(&home, "Spatial", ArrangeAlgorithm::SpatialStretch, "").await;
    for (title, x, y) in [("third", 0, 20), ("second", 50, 0), ("first", 10, 0)] {
      t.note_with(&spatial, title, |item| item.spatial_position_gr = Some(Vector { x, y })).await;
    }
    let sorted = t.arranged_page(&home, "Sorted", ArrangeAlgorithm::List, "value[DESC]").await;
    let broken = t.link(&sorted, &new_uid()).await;
    for title in ["b", "c", "a"] {
      t.note(&sorted, title, RelationshipToParent::Child).await;
    }
    let calendar = t.arranged_page(&home, "Calendar", ArrangeAlgorithm::Calendar, "").await;
    for (title, datetime) in [("later", 1_767_398_400), ("earlier", 1_767_225_600)] {
      t.note_with(&calendar, title, |item| item.datetime = datetime).await;
    }

    let titles = |text: &str| {
      body(text)
        .lines()
        .map(|line| line.split('[').nth(1).map_or(line, |rest| rest.split(']').next().unwrap()).to_owned())
        .collect::<Vec<_>>()
    };
    let spatial_text = &t.texts(&spatial)[0];
    assert_eq!(titles(spatial_text)[1..], ["first", "second", "third"], "after the geometry legend");
    let sorted_text = &t.texts(&sorted)[0];
    assert_eq!(titles(sorted_text), ["c", "b", "a", "↗ link"]);
    // A link to nothing still has its own link, so it can be moved or trashed.
    assert!(sorted_text.ends_with(&format!("\n- (unavailable link) [↗ link](infumap://{broken})")), "{sorted_text}");
    let calendar_text = &t.texts(&calendar)[0];
    assert!(calendar_text.lines().next().unwrap().contains("(page, calendar layout) in "));
    assert!(!calendar_text.contains("UTC"), "{calendar_text}");
    assert_eq!(body(calendar_text).lines().next().unwrap().split(": ").next().unwrap(), "- 2026-01-01 Thu");
    assert_eq!(titles(calendar_text), ["earlier", "later"]);

    let pinned = t.arranged_page(&home, "Pinned", ArrangeAlgorithm::List, "value[ASC]").await;
    // Added in ordering order, which the pinned ones keep against their titles.
    let (top, bottom) = (Some(PinnedTo::Top), Some(PinnedTo::Bottom));
    for (title, pinned_to) in [("m", None), ("top z", top), ("top a", top), ("a bottom", bottom), ("b", None)] {
      t.note_with(&pinned, title, |item| item.pinned_to = pinned_to).await;
    }
    assert_eq!(titles(&t.texts(&pinned)[0]), ["top z", "top a", "b", "m", "a bottom"]);

    let typed = t.arranged_page(&home, "Typed", ArrangeAlgorithm::List, "type[ASC]").await;
    for (title, item_type, mime_type) in [
      ("b.jpg", ItemType::Image, "image/jpeg"),
      ("a.cr2", ItemType::File, "image/x-canon-cr2"),
      ("a.jpg", ItemType::Image, "image/jpeg"),
      ("b.cr2", ItemType::Image, "image/x-canon-cr2"),
      ("z.zip", ItemType::File, "application/zip"),
    ] {
      t.non_note(&typed, title, |item| {
        item.item_type = item_type;
        item.mime_type = Some(mime_type.to_owned());
        item.file_size_bytes = Some(1);
        item.original_creation_date = Some(0);
      })
      .await;
    }
    t.note(&typed, "z note", RelationshipToParent::Child).await;
    assert_eq!(titles(&t.texts(&typed)[0]), ["z note", "z.zip", "a.jpg", "b.jpg", "a.cr2", "b.cr2"]);
  }

  #[tokio::test]
  async fn nested_pages_and_tables_are_references_and_long_notes_are_cut() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Project").await;
    let child = t.page(&page, "Archive").await;
    t.note(&child, "old", RelationshipToParent::Child).await;
    t.note(&child, "older", RelationshipToParent::Child).await;
    let table = t.table(&page, "Tasks", &["Name", "Status"]).await;
    for index in 0..3 {
      t.note(&table, &format!("hidden row {index}"), RelationshipToParent::Child).await;
    }
    let long = "x".repeat(2_000);
    let note = t.note(&page, &long, RelationshipToParent::Child).await;
    let tagged = t.note(&page, "tagged", RelationshipToParent::Child).await;
    t.note(&tagged, "urgent", RelationshipToParent::Attachment).await;
    let long_cell = t.note(&tagged, &"word ".repeat(60), RelationshipToParent::Attachment).await;

    let text = t.texts(&page).join("\n");
    assert!(text.contains(&format!("- [Archive](infumap://{child}) (page, 2 items)")));
    assert!(text.contains(&format!(
      "- [Tasks](infumap://{table}) (table, 3 rows; columns: 0 \"Name\" (row item) | 1 \"Status\")"
    )));
    assert!(!text.contains("hidden row"));
    assert!(text.contains(&format!(
      "](infumap://{note}) (note): {}… (truncated; full text in 1 fragment)",
      "x".repeat(NOTE_INLINE_MAX_CHARS)
    )));
    assert!(text.contains(&format!("- [tagged](infumap://{tagged}) (note)\n  attached: urgent; word word")));
    assert!(text.contains(&format!("word… [more](infumap://{long_cell})")));
  }

  #[tokio::test]
  async fn scope_hides_excluded_children_and_link_targets() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let work = t.page(&home, "Work").await;
    let visible = t.note(&work, "visible", RelationshipToParent::Child).await;
    let secret = t.page(&work, "Secret").await;
    let elsewhere = t.page(&home, "Elsewhere").await;
    t.link(&work, &elsewhere).await;
    let scope = t.scope_hiding(&[&work], &[&secret]).await;
    let access = Access { user_id: &t.user_id, scope: Some(&scope), granted: None };

    let outline = container_outline(&t.db, &access, &work).unwrap();
    let text = outline.fragments(&HashMap::new(), false).fragments.remove(0).text;
    assert!(text.contains(&format!("[visible](infumap://{visible})")));
    assert!(!text.contains("Secret"));
    assert!(!text.contains("Elsewhere"));
    assert!(text.contains("- (unavailable link)"));
    let header = text.lines().next().unwrap();
    assert!(header.ends_with(" in test · items 1–2 of 2"), "the out-of-scope parent is not linked: {text}");
    assert!(container_outline(&t.db, &access, &secret).is_err());
    assert!(container_outline(&t.db, &access, &home).is_err());
  }

  #[tokio::test]
  async fn a_composite_linked_inside_itself_is_not_expanded_again() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Page").await;
    let composite = t.composite(&page).await;
    let member = t.note(&composite, "member", RelationshipToParent::Child).await;
    let link = t.link(&composite, &composite).await;

    let text = t.texts(&page).join("\n");
    assert_eq!(text.matches("member").count(), 1);
    assert!(text.contains(&format!("\n  - [member](infumap://{member})\n")), "a member is left plain: {text}");
    // Read on its own, a composite is laid out as a document: its notes are their Markdown.
    let read_alone = t.texts(&composite).join("\n");
    assert!(read_alone.contains("\nmember\n\n"), "{read_alone}");
    assert!(
      read_alone.ends_with(&format!(
        "[composite](infumap://{composite}) (composite, 2 items, shown above) [↗ link](infumap://{link})"
      )),
      "{read_alone}"
    );
    assert!(
      text.contains(&format!(
        "\n  - [composite](infumap://{composite}) (composite, 2 items, shown above) [↗ link](infumap://{link})"
      )),
      "{text}"
    );
  }

  #[tokio::test]
  async fn attachment_steps_are_marked_in_locations() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let table = t.table(&home, "Trips", &["Name"]).await;
    let row = t.note(&table, "Acme onboarding", RelationshipToParent::Child).await;
    let in_row = t.attached_page(&row, "Toronto").await;
    let review = t.note(&in_row, "review", RelationshipToParent::Child).await;
    let notes = t.page(&home, "Notes").await;
    let plans = t.note(&notes, "Plans", RelationshipToParent::Child).await;
    let attached = t.attached_page(&plans, "Paris").await;
    let museum = t.note(&attached, "museum", RelationshipToParent::Child).await;
    let header = |id: &Uid| t.texts(id)[0].lines().next().unwrap().to_owned();

    // In a table an attachment is a cell of its row; elsewhere it is attached to an item that says what it is.
    let toronto = format!(
      "[Toronto](infumap://{in_row}) (page, list layout, manual order) in test › Trips › [Acme onboarding](infumap://{row}) (row)"
    );
    assert!(header(&in_row).starts_with(&toronto), "{}", header(&in_row));
    let paris = format!(
      "[Paris](infumap://{attached}) (page, list layout, manual order) attached to test › Notes › [Plans](infumap://{plans}) (note)"
    );
    assert!(header(&attached).starts_with(&paris), "{}", header(&attached));
    let access = Access { user_id: &t.user_id, scope: None, granted: None };
    let (_, location) = item_heading(&t.db, &access, t.db.item.get(&museum).unwrap());
    assert_eq!(location, format!(" in test › Notes › Plans (note) › attached: [Paris](infumap://{attached})"));

    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let access = Access { user_id: &user_id, scope: None, granted: None };
    let listings = hit_listings(&db, &access, &[review.clone(), museum.clone()], "").await;
    let mark = |prefix: &'static str, suffix: &str| PathMark { prefix, suffix: suffix.to_owned() };
    assert_eq!(listings[&review].ancestor_marks, HashMap::from([(row.clone(), mark("", " (row)"))]));
    assert_eq!(
      listings[&museum].ancestor_marks,
      HashMap::from([(plans.clone(), mark("", " (note)")), (attached.clone(), mark("attached: ", ""))])
    );

    // A note read on its own shows what is attached to it, as its listing does.
    let line = attached_line(&db, &access, &plans, false).await.unwrap();
    assert_eq!(line, format!("attached: [Paris](infumap://{attached}) (page, 1 item)"));
    assert_eq!(attached_line(&db, &access, &museum, false).await, None);
  }

  #[tokio::test]
  async fn data_items_show_stored_fragment_counts() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Files").await;
    let file = t
      .non_note(&page, "report.pdf", |item| {
        item.item_type = ItemType::File;
        item.mime_type = Some("application/pdf".to_owned());
        item.file_size_bytes = Some(1);
        item.original_creation_date = Some(0);
      })
      .await;

    let outline = t.outline(&page);
    assert!(outline.data_item_ids.contains(&file));
    let without = outline.fragments(&HashMap::new(), false);
    let with = outline.fragments(&HashMap::from([(file.clone(), 12)]), false);
    assert!(without.fragments[0].text.contains(&format!("[report.pdf](infumap://{file}) (file, application/pdf)")));
    assert!(with.fragments[0].text.contains("(file, application/pdf, 12 fragments)"));
    assert_eq!(without.fragments[0].units.iter().map(|unit| unit.item_ids.clone()).collect::<Vec<_>>(), [[file]]);
  }

  #[tokio::test]
  async fn hit_listings_point_at_the_fragment_listing_each_hit() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Project").await;
    let table = t.table(&page, "Tasks", &["Name", "Status"]).await;
    let (mut rows, mut cells) = (Vec::new(), Vec::new());
    for index in 0..120 {
      let row =
        t.note(&table, &format!("Row {index:03} with a reasonably long name"), RelationshipToParent::Child).await;
      cells.push(t.note(&row, &format!("status {index}"), RelationshipToParent::Attachment).await);
      t.set_field(cells.last().unwrap(), "Status").await;
      rows.push(row);
    }
    let composite = t.composite(&page).await;
    let member = t.note(&composite, "member one", RelationshipToParent::Child).await;
    t.note(&composite, "member two", RelationshipToParent::Child).await;
    let long_text = "Words in a sentence. ".repeat(140).trim_end().to_owned();
    let long = t.note(&page, &long_text, RelationshipToParent::Child).await;
    let child = t.page(&page, "Child").await;
    let attached = t.note(&child, "attached to child page", RelationshipToParent::Attachment).await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let access = Access { user_id: &user_id, scope: None, granted: None };

    let hits = [&cells[100], &rows[100], &table, &member, &long, &attached, &child, &composite, &new_uid()];
    let listings = hit_listings(&db, &access, &hits.map(Uid::clone), "attached").await;
    assert_eq!(listings.len(), 8, "a missing item has no listing");

    let table_fragments = container_fragments(&db, &access, &table, false).await.unwrap();
    let cell = &listings[&cells[100]];
    assert_eq!(cell.container_id.as_ref(), Some(&table));
    assert!(cell.container_fragment > 0);
    assert!(table_fragments.fragments[cell.container_fragment].text.contains(&rows[100]));
    let row_text =
      format!("[Row 100 with a reasonably long name](infumap://{}) | field \"Status\" — status 100", rows[100]);
    assert_eq!((&cell.subject_id, cell.text.as_str()), (&rows[100], row_text.as_str()), "a cell hit is its row");
    let row = &listings[&rows[100]];
    assert_eq!((row.container_fragment, &row.subject_id, &row.text), (cell.container_fragment, &rows[100], &cell.text));

    let in_page = |item_id: &Uid| {
      let listing = &listings[item_id];
      assert_eq!((listing.container_id.as_ref(), listing.subject_id == *item_id), (Some(&page), true));
      listing.text.as_str()
    };
    let count = table_fragments.fragments.len();
    let table_label =
      format!("[Tasks](infumap://{table}) (table, {count} fragments; columns: 0 \"Name\" (row item) | 1 \"Status\")");
    assert_eq!(in_page(&table), table_label, "a result says how many reads a table takes, not its rows");
    assert!(count > 1);
    let child_text = format!(
      "[Child](infumap://{child}) (page, 1 fragment) · attached: [attached to child page](infumap://{attached})"
    );
    assert_eq!(in_page(&child), child_text, "a page is listed by its parent");
    assert_eq!(in_page(&member), format!("[member one](infumap://{member}) (note)"), "a member is only itself");
    assert_eq!(in_page(&composite), format!("[composite](infumap://{composite}) (composite, 2 items)"));
    let long_listing = in_page(&long);
    assert!(long_listing.starts_with("[Words in a sentence."), "{long_listing}");
    assert!(long_listing.ends_with(&format!(" sentence.…](infumap://{long}) (note, 2 fragments)")), "{long_listing}");
    assert!(long_listing.chars().count() < HIT_NOTE_MAX_CHARS + 80, "{long_listing}");
    let attachment = &listings[&attached];
    assert_eq!(
      (&attachment.subject_id, attachment.text.as_str()),
      (&attached, format!("attached: [attached to child page](infumap://{attached}) (note)").as_str()),
      "an attachment is its own result"
    );
    assert_eq!(attachment.container_id.as_ref(), Some(&page), "located by the child page holding it");
  }

  #[tokio::test]
  async fn hit_listings_skip_containers_outside_the_scope() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Page").await;
    let note = t.note(&page, "included on its own", RelationshipToParent::Child).await;
    let scope = t.scope_hiding(&[&note], &[]).await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));

    let scoped = hit_listings(
      &db,
      &Access { user_id: &user_id, scope: Some(&scope), granted: None },
      std::slice::from_ref(&note),
      "",
    )
    .await;
    assert_eq!(scoped[&note].container_id, None);
    assert_eq!(scoped[&note].text, format!("[included on its own](infumap://{note}) (note)"));
    let unscoped =
      hit_listings(&db, &Access { user_id: &user_id, scope: None, granted: None }, std::slice::from_ref(&note), "")
        .await;
    assert_eq!(unscoped[&note].container_id.as_ref(), Some(&page));
  }

  #[test]
  fn split_text_prefers_paragraphs_then_lines_sentences_and_words() {
    let text = format!("{}\n{}", "a".repeat(8), "b".repeat(8));
    assert_eq!(split_text(&text, 12), ["aaaaaaaa", "bbbbbbbb"]);
    assert_eq!(split_text("aaaaaa\n\nbbb\ncccccc", 14), ["aaaaaa", "bbb\ncccccc"]);
    assert_eq!(split_text("One two. Three four five", 16), ["One two.", "Three four five"]);
    assert_eq!(split_text("aaaa bbbb cccc", 10), ["aaaa bbbb", "cccc"]);
    assert_eq!(split_text(&"z".repeat(25), 10), ["z".repeat(10), "z".repeat(10), "z".repeat(5)]);
    assert_eq!(split_text("short", 10), ["short"]);
  }

  #[test]
  fn labels_drop_markdown_but_keep_plain_text() {
    let booking = "####### [Mandarin Oriental, Kuala Lumpur](https://www.booking.com/mo.html)\n\n#### Reservation details\n\n\
      | Check-in | Thursday, 27 February 2025 |\n|----------|:---|\n| Check-out | Saturday, 1 March 2025 |\n\n\
      - **2 nights**, `Twin Towers View`\n> ![room](https://img/x.png) quiet\n1. first";
    let (label, urls) = plain_label(booking);
    assert_eq!(
      label,
      "Mandarin Oriental, Kuala Lumpur · Reservation details · Check-in · Thursday, 27 February 2025 · Check-out · \
       Saturday, 1 March 2025 · 2 nights, Twin Towers View · room quiet · first"
    );
    assert_eq!(urls, ["https://www.booking.com/mo.html"], "an image is not a link to keep");
    for plain in ["#1 priority", "C# tips", "snake_case_name and a*b", "a | b", "---", "see <https://example.com>"] {
      assert_eq!(plain_label(plain), (plain.to_owned(), vec![]), "{plain}");
    }
    assert_eq!(plain_label("Saturday PLAN:\nLittle India").0, "Saturday PLAN: · Little India");
  }

  #[tokio::test]
  async fn note_labels_in_containers_and_results_are_plain() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Page").await;
    let short = t.note(&page, "## [docs](https://example.com/docs) for **setup**", RelationshipToParent::Child).await;
    let long_text = format!("# [Mandarin Oriental](https://example.com/mo)\n\n{}", "Reservation details. ".repeat(10));
    let long = t.note(&page, &long_text, RelationshipToParent::Child).await;
    let table = t.table(&page, "Bookings", &["Name"]).await;
    let row = t.note(&table, "### [Four Seasons](https://example.com/fs)", RelationshipToParent::Child).await;

    let text = t.texts(&page)[0].clone();
    let short_line = format!("- [docs for setup](infumap://{short}) (note) <https://example.com/docs>\n");
    assert!(text.contains(&short_line), "{text}");
    assert!(
      text.contains(&format!("- [Mandarin Oriental · Reservation details.…](infumap://{long}) (note): # [Mandarin")),
      "{text}"
    );
    let table_text = t.texts(&table)[0].clone();
    assert!(table_text.ends_with(&format!("[Four Seasons](infumap://{row}) <https://example.com/fs>")), "{table_text}");

    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let access = Access { user_id: &user_id, scope: None, granted: None };
    let listings = hit_listings(&db, &access, std::slice::from_ref(&long), "").await;
    assert!(
      listings[&long].text.starts_with("[Mandarin Oriental · Reservation details. Reservation"),
      "{}",
      listings[&long].text
    );
  }

  #[test]
  fn excerpt_is_the_first_piece_split_text_cuts() {
    let long_link = format!("see [docs](https://example.com/{}) now", "a".repeat(60));
    let texts = [
      "short".to_owned(),
      "One two. Three four five".to_owned(),
      format!("{}\n{}", "a".repeat(8), "b".repeat(8)),
      format!("{}\n\nnext paragraph\nmore", "word ".repeat(9)),
      long_link.clone(),
      format!("{long_link}\n{}", "tail ".repeat(50)),
      "z".repeat(25),
      format!("{}\n", "x".repeat(10)),
    ];
    for text in &texts {
      for max_chars in [5, 10, 12, 16, 30, 40] {
        let pieces = split_text(text, max_chars);
        let expected = (pieces[0].clone(), pieces.len() > 1);
        assert_eq!(excerpt(text, max_chars), expected, "{text:?} at {max_chars}");
      }
    }
  }

  #[test]
  fn split_text_never_cuts_inside_a_link() {
    // A word break inside the link text is skipped for an earlier one.
    assert_eq!(
      split_text("see more of the [docs here](https://e.com) now", 30),
      ["see more of the", "[docs here](https://e.com) now"]
    );
    // With no usable break, the cut moves back to where the link starts.
    assert_eq!(
      split_text("see more of [the docs](https://e.com) now", 30),
      ["see more of", "[the docs](https://e.com) now"]
    );
    assert_eq!(split_text("abcdefgh<https://example.com/a/b> x", 30), ["abcdefgh", "<https://example.com/a/b> x"]);
    // A link longer than the budget has to be cut.
    assert_eq!(split_text("[docs](https://example.com/a)", 20), ["[docs](https://examp", "le.com/a)"]);
    assert_eq!(
      markdown_link_ranges(&r"a \[b] [c\]d](u) <e> [f] (g) <h i>".chars().collect::<Vec<_>>()),
      [(7, 16), (17, 20)]
    );
  }

  #[tokio::test]
  async fn notes_split_into_fragments_on_demand() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let paragraph = "A sentence. ".repeat(75).trim_end().to_owned();
    let long = [paragraph.as_str(); 5].join("\n\n");
    let note = t.note(&home, &long, RelationshipToParent::Child).await;
    let fragments = note_fragments(t.db.item.get(&note).unwrap());
    assert_eq!(fragments.len(), 3, "two 900-char paragraphs fit each fragment");
    assert!(fragments.iter().all(|fragment| fragment.chars().count() <= FRAGMENT_MAX_CHARS));
    assert_eq!(fragments.join("\n\n"), long);

    let linked = format!("{} link here", "word ".repeat(497));
    let start = linked.encode_utf16().count() as i64 - 9;
    let url = NoteUrl { start, end: start + 4, url: "https://example.com".to_owned() };
    let linked_note = t.note_with(&home, &linked, |item| item.urls = Some(vec![url])).await;
    let fragments = note_fragments(t.db.item.get(&linked_note).unwrap());
    assert_eq!(fragments.len(), 2);
    assert!(fragments[1].ends_with("[link](https://example.com) here"));

    let empty = t.note(&home, "  ", RelationshipToParent::Child).await;
    assert!(note_fragments(t.db.item.get(&empty).unwrap()).is_empty());
  }
}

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

//! What a work item reads. Its input references resolve to items, and the items to Markdown, which is all its request
//! is given: nothing else is taken from the scope, a page or the surrounding tree, which would gradually rebuild the
//! large context work items exist to avoid.

use std::collections::HashSet;
use std::sync::Arc;

use infusdk::item::work::WorkInput;
use infusdk::item::{Item, ItemType, RelationshipToParent, is_container_item_type};
use infusdk::util::uid::Uid;

use super::super::chat::{Access, item_full_text, item_label, item_link, readable_children_in_display_order};
use crate::storage::db::Db;
use crate::storage::object;

/// The input preview estimates token counts from characters.
const CHARS_PER_TOKEN: usize = 4;

pub fn estimated_tokens(text: &str) -> usize {
  text.chars().count().div_ceil(CHARS_PER_TOKEN)
}

/// An item an input reference resolved to.
#[derive(Clone, Debug, PartialEq)]
pub struct InputItem {
  pub id: Uid,
  /// For a table cell or other attachment read as part of a container: the item it is attached to, so the request
  /// says which row a cell belongs to.
  pub attached_to: Option<Uid>,
  /// For a table cell: its column's name.
  pub column: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedReference {
  pub reference: WorkInput,
  pub items: Vec<InputItem>,
  /// Why the reference resolved to nothing.
  pub error: Option<String>,
}

fn item(id: &Uid) -> InputItem {
  InputItem { id: id.clone(), attached_to: None, column: None }
}

/// The readable container `id` names.
fn container<'a>(db: &'a Db, access: &Access, id: &Uid) -> Result<&'a Item, String> {
  let container = db
    .item
    .get(id)
    .ok()
    .filter(|item| access.can_read_contents(db, item))
    .ok_or(format!("Container '{}' was not found.", id))?;
  if !is_container_item_type(container.item_type) {
    return Err(format!("'{}' is not a page, table or composite.", id));
  }
  Ok(container)
}

/// The cells of a row, in column order: attachment n is column n + 1. Empty cells are placeholders, which keep the
/// columns of the cells after them; their slot is None.
fn row_cells<'a>(db: &'a Db, row: &Item) -> Vec<Option<&'a Item>> {
  let mut attachments = db.item.get_attachments(&row.id).unwrap_or_default();
  attachments.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
  attachments.into_iter().map(|cell| (cell.item_type != ItemType::Placeholder).then_some(cell)).collect()
}

fn column_name(container: &Item, column: usize) -> Option<String> {
  container
    .table_columns
    .as_ref()
    .and_then(|columns| columns.get(column))
    .map(|column| column.name.trim().to_owned())
    .filter(|name| !name.is_empty())
}

fn resolve_one(db: &Db, access: &Access, work_item: &Item, reference: &WorkInput) -> Result<Vec<InputItem>, String> {
  let parent_id = work_item.parent_id.as_ref();
  match reference {
    WorkInput::Attached => match (&work_item.relationship_to_parent, parent_id) {
      (RelationshipToParent::Attachment, Some(parent_id)) => Ok(vec![item(parent_id)]),
      _ => Err("This work item isn't attached to an item.".to_owned()),
    },
    WorkInput::Parent => match (&work_item.relationship_to_parent, parent_id) {
      (RelationshipToParent::Child, Some(parent_id)) => Ok(vec![item(parent_id)]),
      _ => Err("This work item isn't in a container.".to_owned()),
    },
    WorkInput::Item(id) => {
      db.item.get(id).ok().filter(|found| access.can_read(db, found)).ok_or(format!("Item '{}' was not found.", id))?;
      Ok(vec![item(id)])
    }
    WorkInput::Children(id) => {
      let container = container(db, access, id)?;
      let mut items = Vec::new();
      for child in readable_children_in_display_order(db, access, container).map_err(|e| e.message().to_owned())? {
        items.push(item(&child.id));
        for (index, cell) in row_cells(db, child).into_iter().enumerate() {
          let Some(cell) = cell.filter(|cell| access.can_read(db, cell)) else { continue };
          items.push(InputItem {
            id: cell.id.clone(),
            attached_to: Some(child.id.clone()),
            column: column_name(container, index + 1),
          });
        }
      }
      Ok(items)
    }
    WorkInput::DeletedColumn { index, name, .. } => Err(match name.trim() {
      "" => format!("Column {index} of the table was deleted. Choose another column, or remove this input."),
      name => {
        format!("Column {index}, \"{name}\", of the table was deleted. Choose another column, or remove this input.")
      }
    }),
    WorkInput::Column { table_id, index } => {
      let container = container(db, access, table_id)?;
      let column = *index as usize;
      let name = column_name(container, column);
      let mut items = Vec::new();
      for row in readable_children_in_display_order(db, access, container).map_err(|e| e.message().to_owned())? {
        if column == 0 {
          items.push(InputItem { id: row.id.clone(), attached_to: None, column: name.clone() });
          continue;
        }
        let cell = row_cells(db, row).into_iter().nth(column - 1).flatten();
        if let Some(cell) = cell.filter(|cell| access.can_read(db, cell)) {
          items.push(InputItem { id: cell.id.clone(), attached_to: Some(row.id.clone()), column: name.clone() });
        }
      }
      Ok(items)
    }
  }
}

/// Each reference resolved to the items it names. A work item never reads itself, which a column or a container it is
/// in would otherwise include, and an item named twice is read once, where first named.
pub fn resolve_references(
  db: &Db,
  access: &Access,
  work_item: &Item,
  references: &[WorkInput],
) -> Vec<ResolvedReference> {
  let mut seen = HashSet::from([work_item.id.clone()]);
  references
    .iter()
    .map(|reference| match resolve_one(db, access, work_item, reference) {
      Ok(items) => ResolvedReference {
        reference: reference.clone(),
        items: items.into_iter().filter(|item| seen.insert(item.id.clone())).collect(),
        error: None,
      },
      Err(error) => ResolvedReference { reference: reference.clone(), items: Vec::new(), error: Some(error) },
    })
    .collect()
}

/// An item as it goes into the request, or why it was left out.
#[derive(Clone, Debug)]
pub struct InputSection {
  pub item: InputItem,
  pub title: String,
  /// The section's Markdown, heading included. Empty when left out.
  pub markdown: String,
  pub left_out: Option<String>,
}

#[derive(Clone, Debug)]
pub struct InputText {
  pub sections: Vec<InputSection>,
  /// What the request is given: the sections not left out.
  pub markdown: String,
  pub estimated_tokens: usize,
}

/// The Markdown of the items the references resolved to, in order. Items without text are left out and say why: a work
/// item not yet run, not relevant or failed has no result, and an image may not have had its text extracted.
pub async fn input_text(
  db: &Arc<tokio::sync::Mutex<Db>>,
  object_store: Arc<object::ObjectStore>,
  owner_id: &Uid,
  resolved: &[ResolvedReference],
) -> InputText {
  let access = Access { user_id: owner_id, scope: None, granted: None };
  let mut sections = Vec::new();
  for input in resolved.iter().flat_map(|reference| reference.items.iter()) {
    let context = {
      let db = db.lock().await;
      let label = |id: &Uid| db.item.get(id).ok().map(|row| item_link(row));
      match (&input.column, input.attached_to.as_ref().and_then(label)) {
        (Some(column), Some(row)) => format!(" (column \"{}\" of {})", column, row),
        (None, Some(row)) => format!(" (attached to {})", row),
        (Some(column), None) => format!(" (column \"{}\")", column),
        (None, None) => String::new(),
      }
    };
    match item_full_text(db, object_store.clone(), &access, &input.id).await {
      Ok(text) => {
        let heading = {
          let db = db.lock().await;
          db.item.get(&text.item_id).map(item_link).unwrap_or_else(|_| format!("infumap://{}", text.item_id))
        };
        sections.push(InputSection {
          item: input.clone(),
          markdown: format!("## {}{}\n\n{}", heading, context, text.text.trim()),
          title: text.title,
          left_out: None,
        })
      }
      Err(reason) => {
        let title = {
          let db = db.lock().await;
          db.item.get(&input.id).map(item_label).unwrap_or_else(|_| input.id.clone())
        };
        sections.push(InputSection { item: input.clone(), title, markdown: String::new(), left_out: Some(reason) });
      }
    }
  }
  let markdown = sections
    .iter()
    .filter(|section| section.left_out.is_none())
    .map(|section| section.markdown.as_str())
    .collect::<Vec<_>>()
    .join("\n\n");
  let estimated_tokens = estimated_tokens(&markdown);
  InputText { sections, markdown, estimated_tokens }
}

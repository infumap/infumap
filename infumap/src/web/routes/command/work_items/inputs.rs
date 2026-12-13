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

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infusdk::item::table_row::TableRow;
use infusdk::item::work::{WorkInput, WorkStatus};
use infusdk::item::{ArrangeAlgorithm, Item, ItemType, RelationshipToParent, is_container_item_type};
use infusdk::util::uid::Uid;

use super::super::chat::column::named_index;
use super::super::chat::{
  Access, item_full_text, item_label, item_link, mapped_row, readable_children_in_display_order,
};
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
  pub field: Option<FieldRead>,
}

impl InputItem {
  /// Only a missing field uses the row itself as a coverage marker.
  pub(super) fn missing_field(&self) -> bool {
    self.field.is_some() && self.attached_to.as_ref() == Some(&self.id)
  }
}

/// A missing field still contributes its row to coverage. Its id is the row's,
/// never a request to extract the whole row or any of its other attachments.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldRead {
  pub name: String,
  pub source: String,
  pub title: String,
  pub aggregate: bool,
  pub omitted: Option<&'static str>,
  pub previous: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedReference {
  pub reference: WorkInput,
  pub items: Vec<InputItem>,
  /// Why the reference resolved to nothing.
  pub error: Option<String>,
}

fn item(id: &Uid) -> InputItem {
  InputItem { id: id.clone(), attached_to: None, column: None, field: None }
}

/// The readable container `id` names.
fn container<'a>(db: &'a Db, access: &Access, id: &Uid) -> Result<&'a Item, String> {
  let container = db.item.get(id).ok().filter(|item| access.can_read_contents(db, item)).ok_or_else(|| {
    if access.restricted() { ACCESS_DENIED.to_owned() } else { format!("Container '{}' was not found.", id) }
  })?;
  if !is_container_item_type(container.item_type) {
    return Err(format!("'{}' is not a page, table or composite.", id));
  }
  Ok(container)
}

fn column_name(container: &Item, column: usize) -> Option<String> {
  container
    .table_columns
    .as_ref()
    .and_then(|columns| columns.get(column))
    .map(|column| column.name.trim().to_owned())
    .filter(|name| !name.is_empty())
}

/// An add may supply a table, its rows and their cells together, in any column order. Look up the
/// proposed siblings as well as stored cells without writing anything during preview or validation.
#[derive(Default)]
struct Placement<'a> {
  added: HashMap<&'a Uid, &'a Item>,
  attachments: HashMap<&'a Uid, Vec<&'a Item>>,
  replaced: HashSet<&'a Uid>,
}

impl Placement<'_> {
  fn field(&self, db: &Db, access: &Access, work: &Item, row: Option<&Item>, name: &str) -> Result<InputItem, String> {
    let holder = if let Some(child) = row {
      readable_content(db, access, child)?
    } else {
      let id = work
        .parent_id
        .as_ref()
        .filter(|_| work.relationship_to_parent == RelationshipToParent::Attachment)
        .ok_or("A field input needs a work item attached to an item.")?;
      self.added.get(id).copied().or_else(|| db.item.get(id).ok()).ok_or(ACCESS_DENIED)?
    };
    let planned = self.added.contains_key(&holder.id);
    if !planned && !access.can_read_contents(db, holder) {
      return Err(ACCESS_DENIED.to_owned());
    }
    let row_id = &row.unwrap_or(holder).id;
    let mut field = FieldRead {
      name: name.to_owned(),
      source: item_link(holder),
      title: item_label(holder),
      aggregate: row.is_some(),
      omitted: None,
      previous: false,
    };
    let existing = if planned { Vec::new() } else { db.item.get_attachments(&holder.id).map_err(|_| ACCESS_DENIED)? };
    let value = existing
      .into_iter()
      .filter(|a| !self.replaced.contains(&a.id))
      .chain(self.attachments.get(&holder.id).into_iter().flatten().copied())
      .find(|a| a.field.as_ref().is_some_and(|f| f.eq_ignore_ascii_case(name)));
    let Some(value) = value else {
      if row.is_none() {
        return Err(format!("Missing field “{name}” on {}.", field.title));
      }
      field.omitted = Some("missing field");
      return Ok(InputItem { id: row_id.clone(), attached_to: Some(row_id.clone()), column: None, field: Some(field) });
    };
    if let Some(stored) = &value.field {
      field.name.clone_from(stored);
    }
    // Match on the placement first. A link's target supplies content but does not own this field.
    let content = if self.added.contains_key(&value.id) {
      if value.item_type == ItemType::Link { access.content(db, value).ok_or(ACCESS_DENIED)? } else { value }
    } else {
      readable_content(db, access, value).map_err(|why| {
        if access.restricted() { why } else { format!("Cannot read field “{name}” on {}.", field.title) }
      })?
    };
    if content.id == work.id {
      return Err(format!("Field “{name}” refers to this work item. Choose a different input or output field."));
    }
    if content.item_type == ItemType::Work {
      let status = content.work.as_ref().and_then(|work| work.run.as_ref()).map(|run| run.status);
      if super::is_recipe(content) && row.is_none() {
        return Err(format!("Field “{name}” contains a recipe, which never has an answer."));
      }
      if super::work_answer(db, content).is_some() {
        field.previous = status == Some(WorkStatus::Failed);
      } else {
        field.omitted = Some(match status {
          Some(WorkStatus::Irrelevant) => "nothing relevant",
          Some(WorkStatus::Failed) => "failed without an answer",
          Some(WorkStatus::Queued | WorkStatus::Running) => "waiting for an answer",
          _ if super::is_recipe(content) => "recipe without an answer",
          _ => "no answer yet",
        });
      }
    }
    Ok(InputItem { id: value.id.clone(), attached_to: Some(row_id.clone()), column: None, field: Some(field) })
  }

  fn cell(&self, db: &Db, access: &Access, work: &Item, name: &str) -> Result<InputItem, String> {
    let parent = |item: &Item| {
      let id = item.parent_id.as_ref()?;
      self.added.get(id).copied().or_else(|| db.item.get(id).ok())
    };
    let misplaced = "A cell input needs a work item attached to a table row.";
    let row = parent(work)
      .filter(|row| {
        work.relationship_to_parent == RelationshipToParent::Attachment
          && row.relationship_to_parent == RelationshipToParent::Child
      })
      .ok_or(misplaced)?;
    let table = parent(row).filter(|table| super::fill::is_tabular(table)).ok_or(misplaced)?;
    if (!self.added.contains_key(&row.id) && !access.can_read(db, row))
      || (!self.added.contains_key(&table.id) && !access.can_read_contents(db, table))
    {
      return Err("The table row is not readable.".to_owned());
    }
    let columns = table.table_columns.as_deref().unwrap_or_default();
    let index = named_index(name, columns.iter().map(|column| column.name.as_str()))
      .map_err(|message| format!("{message} A same-row cell input needs a unique heading."))?;
    if index == 0 {
      return Ok(item(&row.id));
    }
    let mut cells = db.item.get_attachments(&row.id).unwrap_or_default();
    cells.retain(|cell| !self.replaced.contains(&cell.id));
    cells.extend(self.attachments.get(&row.id).into_iter().flatten().copied());
    cells.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
    let mapping = TableRow::from_items(table, row, row, &cells, 0)?;
    let missing = || format!("Column \"{name}\" has no readable cell in row infumap://{}.", row.id);
    let placement = mapping
      .attachment_id(index)
      .and_then(|id| self.added.get(id).copied().or_else(|| db.item.get(id).ok()))
      .filter(|cell| self.added.contains_key(&cell.id) || access.can_read(db, cell))
      .ok_or_else(missing)?;
    let cell = if self.added.contains_key(&placement.id) && placement.item_type != ItemType::Link {
      placement
    } else {
      access.content(db, placement).ok_or_else(missing)?
    };
    if super::is_recipe(cell) {
      return Err(format!("Column \"{name}\" contains a recipe, which never has an answer."));
    }
    if cell.id == work.id {
      return Err(format!("Column \"{name}\" is this work item's own cell. Choose another column."));
    }
    // The link placement owns the field, even though its target supplies the text.
    let id = if placement.field.is_some() || cell.field.is_some() { &placement.id } else { &cell.id };
    Ok(InputItem { id: id.clone(), attached_to: Some(row.id.clone()), column: column_name(table, index), field: None })
  }
}

pub(in crate::web::routes::command) const ACCESS_DENIED: &str =
  "This chat cannot access the whole recipe or all its inputs. Attach the required items or run it directly.";

pub(in crate::web::routes::command) fn readable_recipe(
  db: &Db,
  access: &Access,
  work: &Item,
) -> Result<super::recipe::Recipe, String> {
  let recipe = super::effective_recipe(db, work);
  if access.restricted()
    && (recipe.broken.is_some()
      || recipe.chain.iter().any(|id| !db.item.get(id).is_ok_and(|item| access.can_read(db, item))))
  {
    return Err(ACCESS_DENIED.to_owned());
  }
  if let Some(broken) = &recipe.broken {
    return Err(broken.message());
  }
  Ok(recipe)
}

pub(in crate::web::routes::command) fn run_inputs(
  db: &Db,
  access: &Access,
  work: &Item,
) -> Result<(super::recipe::Recipe, Vec<ResolvedReference>), String> {
  let recipe = readable_recipe(db, access, work)?;
  let resolved = resolve_references(db, access, work, recipe.inputs.as_ref().map_or(&[], |inputs| &inputs.value[..]));
  for reference in &resolved {
    if let Some(error) = &reference.error {
      return Err(if access.restricted() {
        ACCESS_DENIED.to_owned()
      } else {
        format!("Input {}: {error}", reference.reference.to_json())
      });
    }
  }
  Ok((recipe, resolved))
}

fn resolve_one(
  db: &Db,
  access: &Access,
  work: &Item,
  reference: &WorkInput,
  placement: &Placement,
) -> Result<Vec<InputItem>, String> {
  let items = expand(db, access, work, reference, placement)?;
  if access.restricted() {
    for input in &items {
      if let Some(id) = &input.attached_to
        && !placement.added.contains_key(id)
        && !db.item.get(id).is_ok_and(|row| access.can_read(db, row))
      {
        return Err(ACCESS_DENIED.to_owned());
      }
      // An omitted field sends only the checked holder label and its coverage status.
      if input.field.as_ref().is_some_and(|f| f.omitted.is_some()) {
        continue;
      }
      // New siblings are authorized by the add plan and aren't in the database yet.
      let content = match placement.added.get(&input.id) {
        Some(item) if item.item_type != ItemType::Link => Some(*item),
        Some(link) => access.content(db, link),
        None => {
          db.item.get(&input.id).ok().filter(|item| access.can_read(db, item)).and_then(|item| access.content(db, item))
        }
      }
      .ok_or(ACCESS_DENIED)?;
      if !placement.added.contains_key(&content.id) {
        check_content(db, access, content)?;
      }
    }
  }
  Ok(items)
}

// Validate the material a whole-item read expands. Nested pages in a listing are labels only.
// A work item contributes its answer, so there is no reason to traverse its recipe or sources.
fn check_content(db: &Db, access: &Access, content: &Item) -> Result<(), String> {
  let mut pending = vec![super::work_answer(db, content).unwrap_or(content)];
  let mut seen = HashSet::new();
  while let Some(container) = pending.pop() {
    if !is_container_item_type(container.item_type) || !seen.insert(&container.id) {
      continue;
    }
    if !access.can_read_contents(db, container) {
      return Err(ACCESS_DENIED.to_owned());
    }
    let document =
      container.item_type == ItemType::Composite || container.arrange_algorithm == Some(ArrangeAlgorithm::Document);
    for child in db.item.get_children(&container.id).map_err(|_| ACCESS_DENIED)? {
      let child = readable_content(db, access, child)?;
      if child.item_type == ItemType::Composite || (document && child.item_type == ItemType::Table) {
        pending.push(child);
      }
      for cell in db.item.get_attachments(&child.id).unwrap_or_default() {
        if cell.item_type != ItemType::Placeholder {
          readable_content(db, access, cell)?;
        }
      }
    }
  }
  Ok(())
}

fn readable_content<'a>(db: &'a Db, access: &Access, item: &'a Item) -> Result<&'a Item, String> {
  if !access.can_read(db, item) {
    return Err(ACCESS_DENIED.to_owned());
  }
  access.content(db, item).ok_or_else(|| ACCESS_DENIED.to_owned())
}

// The normal listing filters inaccessible rows. A column total or summary must fail instead
// of silently using a subset. Sort with the chat's access so private sort keys stay private.
fn input_rows<'a>(db: &'a Db, access: &Access, container: &Item) -> Result<Vec<&'a Item>, String> {
  if access.restricted() {
    for row in db.item.get_children(&container.id).map_err(|_| ACCESS_DENIED)? {
      readable_content(db, access, row)?;
    }
  }
  readable_children_in_display_order(db, access, container).map_err(|e| e.message().to_owned())
}

fn expand(
  db: &Db,
  access: &Access,
  work_item: &Item,
  reference: &WorkInput,
  placement: &Placement,
) -> Result<Vec<InputItem>, String> {
  let parent_id = work_item.parent_id.as_ref();
  // For chat runs, keep every selected cell until resolve_one checks its placement and target.
  // An owner preview retains its usual filtering of non-readable item types.
  let selected = |cell: &Item| access.restricted() || access.can_read(db, cell);
  match reference {
    WorkInput::Attached => match (&work_item.relationship_to_parent, parent_id) {
      (RelationshipToParent::Attachment, Some(parent_id)) => Ok(vec![item(parent_id)]),
      _ => Err("This work item isn't attached to an item.".to_owned()),
    },
    WorkInput::Parent => match (&work_item.relationship_to_parent, parent_id) {
      (RelationshipToParent::Child, Some(parent_id)) => Ok(vec![item(parent_id)]),
      _ => Err("This work item isn't in a container.".to_owned()),
    },
    WorkInput::Field(name) => placement.field(db, access, work_item, None, name).map(|value| vec![value]),
    WorkInput::ChildrenField { container_id, field } => {
      let container = container(db, access, container_id)?;
      input_rows(db, access, container)?
        .into_iter()
        .filter(|row| row.id != work_item.id && row.link_to.as_ref() != Some(&work_item.id))
        .map(|row| placement.field(db, access, work_item, Some(row), field))
        .collect()
    }
    WorkInput::Cell(name) => placement.cell(db, access, work_item, name).map(|cell| vec![cell]),
    WorkInput::Item(id) => {
      db.item.get(id).ok().filter(|found| access.can_read(db, found)).ok_or(format!("Item '{}' was not found.", id))?;
      Ok(vec![item(id)])
    }
    WorkInput::Children(id) => {
      let container = container(db, access, id)?;
      let mut items = Vec::new();
      for child in input_rows(db, access, container)? {
        items.push(item(&child.id));
        let mut add = |cell: &Item, column| {
          if cell.item_type != ItemType::Placeholder && selected(cell) {
            items.push(InputItem { id: cell.id.clone(), attached_to: Some(child.id.clone()), column, field: None });
          }
        };
        if super::fill::is_tabular(container) {
          let Some(holder) = access.content(db, child) else { continue };
          let mapping = mapped_row(db, container, child, holder, 0).map_err(|e| e.message().to_owned())?;
          for (column, id) in mapping.ordered_attachments() {
            add(db.item.get(id).map_err(|_| ACCESS_DENIED)?, column.and_then(|index| column_name(container, index)));
          }
        } else {
          let mut attachments = db.item.get_attachments(&child.id).unwrap_or_default();
          attachments.sort_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
          for cell in attachments {
            add(cell, None);
          }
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
      for row in input_rows(db, access, container)? {
        if column == 0 {
          items.push(InputItem { id: row.id.clone(), attached_to: None, column: name.clone(), field: None });
          continue;
        }
        let Some(holder) = access.content(db, row) else { continue };
        let mapping = mapped_row(db, container, row, holder, column).map_err(|e| e.message().to_owned())?;
        let Some(id) = mapping.attachment_id(column) else { continue };
        let cell = db.item.get(id).map_err(|_| ACCESS_DENIED)?;
        if selected(cell) {
          items.push(InputItem {
            id: cell.id.clone(),
            attached_to: Some(row.id.clone()),
            column: name.clone(),
            field: None,
          });
        }
      }
      Ok(items)
    }
  }
}

/// Each reference resolved to the items it names. A work item never reads itself, which a column or a container it is
/// in would otherwise include. Ordinary references share a single read. Field references
/// preserve each source so their required inputs and coverage can be checked independently.
pub fn resolve_references(
  db: &Db,
  access: &Access,
  work_item: &Item,
  references: &[WorkInput],
) -> Vec<ResolvedReference> {
  let placement = Placement::default();
  let mut seen = HashSet::from([work_item.id.clone()]);
  references
    .iter()
    .map(|reference| match resolve_one(db, access, work_item, reference, &placement) {
      Ok(items) => ResolvedReference {
        reference: reference.clone(),
        items: items
          .into_iter()
          .filter(|item| {
            // Count every direct child even if two rows link to the same holder. Missing
            // fields use the row id for tracking and must not suppress an explicit row read.
            if item.field.is_some() {
              return true;
            }
            // A linked row or cell can also point back at this work item.
            seen.insert(item.id.clone())
              && !db.item.get(&item.id).is_ok_and(|placement| {
                placement.item_type == ItemType::Link && placement.link_to.as_ref() == Some(&work_item.id)
              })
          })
          .collect(),
        error: None,
      },
      Err(error) => ResolvedReference { reference: reference.clone(), items: Vec::new(), error: Some(error) },
    })
    .collect()
}

/// A recipe describes future placements. Only its absolute references can be checked on the recipe itself.
/// Cache those across the batch so a whole-column input doesn't read the table once per row.
fn check_inputs(
  db: &Db,
  access: &Access,
  work: &Item,
  inputs: &[WorkInput],
  placement: &Placement,
  checked: &mut HashMap<WorkInput, Result<(), String>>,
) -> Result<(), String> {
  for input in inputs {
    let relative = matches!(input, WorkInput::Attached | WorkInput::Parent | WorkInput::Cell(_) | WorkInput::Field(_));
    if relative && super::is_recipe(work) {
      continue;
    }
    let check = || {
      if let WorkInput::Column { table_id, index } = input {
        let table = container(db, access, table_id)?;
        if !super::fill::is_tabular(table)
          || table.table_columns.as_ref().and_then(|cols| cols.get(*index as usize)).is_none()
        {
          return Err(format!("There is no column {index} in this table."));
        }
      }
      resolve_one(db, access, work, input, placement).map(|_| ())
    };
    let result = if relative { check() } else { checked.entry(input.clone()).or_insert_with(check).clone() };
    result.map_err(|why| {
      if access.restricted()
        && (why == ACCESS_DENIED || matches!(input, WorkInput::Item(_) | WorkInput::DeletedColumn { .. }))
      {
        return ACCESS_DENIED.to_owned();
      }
      let hint = if matches!(input, WorkInput::Parent)
        && work.relationship_to_parent == RelationshipToParent::Attachment
      {
        " Use {\"attached\":true} for the attached item or {\"cell\":\"column name\"} for another cell in the same row."
      } else {
        ""
      };
      format!("Input {}: {why}{hint}", input.to_json())
    })?;
  }
  Ok(())
}

/// An edit changes the recipe and only the instances that inherit its inputs.
pub(in crate::web::routes::command) fn validate_inputs(
  db: &Db,
  access: &Access,
  recipe: &Item,
  instances: &[&Item],
  inputs: &[WorkInput],
) -> Result<(), String> {
  let placement = Placement::default();
  let mut checked = HashMap::new();
  check_inputs(db, access, recipe, inputs, &placement, &mut checked)?;
  for item in instances {
    check_inputs(db, access, item, inputs, &placement, &mut checked)?;
  }
  Ok(())
}

pub(in crate::web::routes::command) fn validate_placements(
  db: &Db,
  access: &Access,
  items: &[Item],
  replaced: &[Uid],
) -> Result<(), String> {
  if !items.iter().any(|item| item.item_type == ItemType::Work) {
    return Ok(());
  }
  let mut placement = Placement::default();
  placement.replaced.extend(replaced);
  for item in items {
    placement.added.insert(&item.id, item);
    if item.relationship_to_parent == RelationshipToParent::Attachment
      && let Some(parent) = &item.parent_id
    {
      placement.attachments.entry(parent).or_default().push(item);
    }
  }
  let mut checked = HashMap::new();
  let mut failed = 0;
  let mut first = None;
  for work in items.iter().filter(|item| item.item_type == ItemType::Work) {
    let result = match readable_recipe(db, access, work) {
      Err(message) => Err(message),
      Ok(recipe) => check_inputs(
        db,
        access,
        work,
        recipe.inputs.as_ref().map_or(&[], |inputs| inputs.value.as_slice()),
        &placement,
        &mut checked,
      ),
    };
    if let Err(message) = result {
      failed += 1;
      first.get_or_insert(message);
    }
  }
  match first {
    Some(message) => {
      Err(format!("Nothing added. Inputs failed for {failed} target{}: {message}", if failed == 1 { "" } else { "s" }))
    }
    None => Ok(()),
  }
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
  input_text_with_access(db, object_store, &access, resolved).await
}

pub(super) async fn input_text_with_access(
  db: &Arc<tokio::sync::Mutex<Db>>,
  object_store: Arc<object::ObjectStore>,
  access: &Access<'_>,
  resolved: &[ResolvedReference],
) -> InputText {
  let mut sections = Vec::new();
  for input in resolved.iter().flat_map(|reference| reference.items.iter()) {
    let context = if let Some(field) = &input.field {
      if let Some(reason) = field.omitted {
        sections.push(InputSection {
          item: input.clone(),
          title: field.title.clone(),
          markdown: String::new(),
          left_out: Some(reason.to_owned()),
        });
        continue;
      }
      let earlier = if field.previous { ", previous answer retained after failure" } else { "" };
      format!(" (on {}{earlier})", field.source)
    } else {
      let db = db.lock().await;
      let label = |id: &Uid| {
        db.item
          .get(id)
          .ok()
          .filter(|row| access.can_read(&db, row))
          .and_then(|row| access.content(&db, row))
          .map(item_link)
      };
      match (&input.column, input.attached_to.as_ref().and_then(label)) {
        (Some(column), Some(row)) => format!(" (column {} of {})", serde_json::Value::from(column.as_str()), row),
        (None, Some(row)) => format!(" (attached to {})", row),
        (Some(column), None) => format!(" (column {})", serde_json::Value::from(column.as_str())),
        (None, None) => String::new(),
      }
    };
    match item_full_text(db, object_store.clone(), access, &input.id).await {
      Ok(text) => {
        let heading = {
          let db = db.lock().await;
          db.item
            .get(&text.item_id)
            .ok()
            .filter(|item| access.can_read(&db, item))
            .map(item_link)
            .unwrap_or_else(|| format!("infumap://{}", text.item_id))
        };
        sections.push(InputSection {
          item: input.clone(),
          markdown: format!("## {}{}{}\n\n{}", text.field_label, heading, context, text.text.trim()),
          title: text.title,
          left_out: None,
        })
      }
      Err(reason) => {
        let title = {
          let db = db.lock().await;
          db.item
            .get(&input.id)
            .ok()
            .filter(|item| access.can_read(&db, item))
            .map(item_label)
            .unwrap_or_else(|| input.id.clone())
        };
        sections.push(InputSection { item: input.clone(), title, markdown: String::new(), left_out: Some(reason) });
      }
    }
  }
  // Each aggregate reports its own denominator. Never substitute the holder's
  // text for a missing field, or silently present a retained answer as a fresh one.
  let mut parts: Vec<Cow<'_, str>> = Vec::new();
  let mut offset = 0;
  for reference in resolved {
    let end = offset + reference.items.len();
    let group = &sections[offset..end];
    offset = end;
    if reference.error.is_some() {
      continue;
    }
    if let WorkInput::ChildrenField { field, .. } = &reference.reference {
      let read = group.iter().filter(|s| s.left_out.is_none()).count();
      let previous =
        group.iter().filter(|s| s.left_out.is_none() && s.item.field.as_ref().is_some_and(|f| f.previous)).count();
      let total = group.len();
      let coverage = format!("Read {read} of {total} children. Earlier answers retained after failure: {previous}.");
      parts.push(format!("## Field {field:?} across children\n\n{coverage}").into());
      for section in group {
        if let (Some(reason), Some(source)) = (&section.left_out, &section.item.field) {
          parts.push(format!("- {} — {reason}", source.source).into());
        }
      }
    }
    parts.extend(
      group.iter().filter(|section| section.left_out.is_none()).map(|section| Cow::Borrowed(section.markdown.as_str())),
    );
  }
  let markdown = parts.join("\n\n");
  let estimated_tokens = estimated_tokens(&markdown);
  InputText { sections, markdown, estimated_tokens }
}

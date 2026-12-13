// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;
use crate::ai::search_eligibility::is_in_trash;
use infusdk::item::work::WorkInput;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
  pub(super) table_id: Uid,
  pub(super) column: usize,
  pub(super) from: String,
  pub(super) to: String,
  pub(super) include_links: bool,
  // Only a second request confirming the exact preview can write.
  pub(super) confirm: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Preview {
  direct_rows: usize,
  pub(super) linked_rows: usize,
  pub(super) excluded_links: usize,
  linked_targets: Vec<String>,
  pub(super) conflicts: Vec<String>,
  pub(super) other_views: BTreeSet<String>,
  pub(super) references: BTreeSet<String>,
  pub(super) existing: usize,
  pub(super) values: Vec<Uid>,
  pub(super) token: String,
  applied: bool,
}

fn label(item: &Item) -> String {
  let title = item.title.as_deref().filter(|s| !s.is_empty()).unwrap_or("Untitled");
  format!("{} ({})", title.chars().take(80).collect::<String>(), item.id)
}

fn protected(db: &Db, item: &Item) -> bool {
  is_in_trash(db, item) || is_queries_subpage_item(item) || work_items::answer_refusal(db, item).is_some()
}

fn table_view(item: &Item) -> bool {
  item.item_type == ItemType::Table
    || (item.item_type == ItemType::Page && item.arrange_algorithm == Some(ArrangeAlgorithm::Table))
}

pub(super) fn plan(
  db: &Db,
  owner: &Uid,
  request: &Request,
  can_edit: impl Fn(&Item) -> bool,
  can_read: impl Fn(&Item) -> bool,
) -> InfuResult<(Preview, Vec<(Item, Item)>)> {
  let table = db.item.get(&request.table_id)?;
  if &table.owner_id != owner || !table_view(table) || protected(db, table) {
    return Err("Choose an editable table in your account.".into());
  }
  let mut updated = table.clone();
  let column =
    updated.table_columns.as_mut().and_then(|cols| cols.get_mut(request.column)).ok_or("Unknown field column.")?;
  if request.column == 0
    || column.name != request.from
    || request.to == request.from
    || request.to.contains(['\n', '\r'])
  {
    return Err("Choose a field column and a different name.".into());
  }
  column.name = request.to.clone();
  updated.validate_fields()?;
  let mut changes = vec![(table.clone(), updated)];
  let mut report = Preview::default();
  let mut holders = BTreeMap::new();
  let mut placements = BTreeSet::new();
  let mut linked = BTreeSet::new();
  // Use persisted direct rows only. Expanded descendants belong to another container.
  for row in db.item.get_children(&table.id)? {
    if &row.owner_id != owner {
      return Err("Unexpected row owner.".into());
    }
    if row.item_type == ItemType::Link {
      report.linked_rows += 1;
      let target = row.link_to.as_ref().and_then(|id| db.item.get(id).ok()).filter(|target| {
        &target.owner_id == owner && is_attachments_item_type(target.item_type) && !protected(db, target)
      });
      let Some(target) = target else {
        report.excluded_links += 1;
        continue;
      };
      placements.insert((row.id.clone(), target.id.clone()));
      linked.insert(target.id.clone());
      if request.include_links {
        holders.insert(target.id.clone(), target);
      }
    } else {
      report.direct_rows += 1;
      placements.insert((row.id.clone(), row.id.clone()));
      if is_attachments_item_type(row.item_type) {
        holders.insert(row.id.clone(), row);
      }
    }
  }
  for id in linked {
    let target = db.item.get(&id)?;
    if can_read(target) {
      report.linked_targets.push(label(target));
    }
  }
  let mut affected = BTreeSet::new();
  let mut sources = BTreeMap::new();
  let matches = |name: &str| name.eq_ignore_ascii_case(&request.from) || name.eq_ignore_ascii_case(&request.to);
  for (id, holder) in holders {
    if !can_edit(holder) {
      return Err("Row outside the write grant.".into());
    }
    if protected(db, holder) {
      report.conflicts.push(format!("Read-only row {}", label(holder)));
      continue;
    }
    let attachments = db.item.get_attachments(&id)?;
    let find =
      |name: &str| attachments.iter().copied().find(|a| a.field.as_ref().is_some_and(|f| f.eq_ignore_ascii_case(name)));
    let existing = find(&request.to);
    let original = find(&request.from);
    if original.into_iter().chain(existing).any(|value| !can_edit(value)) {
      return Err("Attachment outside the write grant.".into());
    }
    // Bind confirmation to the holder as well as the value. Moving the same value
    // between two direct rows can leave the counts and list of value IDs unchanged.
    sources.insert(id.clone(), (original.map(|v| &v.id), existing.map(|v| &v.id)));
    let Some(value) = original else {
      if existing.is_some() {
        report.existing += 1;
      }
      continue;
    };
    if existing.is_some_and(|other| other.id != value.id) {
      report.conflicts.push(format!("{} already has both fields.", label(holder)));
      continue;
    }
    if &value.owner_id != owner || protected(db, value) {
      report.conflicts.push(format!("Read-only value on {}", label(holder)));
      continue;
    }
    if value.field.as_ref() == Some(&request.to) {
      continue;
    }
    let mut renamed = value.clone();
    renamed.field = Some(request.to.clone());
    if let Some(reason) = work_items::recipe_change_refusal(db, Some(value), &renamed) {
      report.conflicts.push(format!("{} — {reason}", label(holder)));
      continue;
    }
    report.values.push(value.id.clone());
    if work_items::is_recipe(value) {
      report.references.insert(format!("Recipe attachment changing field — {}", label(value)));
    }
    // A table attached to an item can itself display that item via a link.
    if value.id == table.id {
      changes[0].1.field = renamed.field;
    } else {
      changes.push((value.clone(), renamed));
    }
    affected.insert(id);
  }

  // A holder can appear both in its own container and through one or more links.
  // Only report this account's views and definitions, including unloaded ones.
  let mut containers = BTreeSet::new();
  for row in db.item.user_items(owner) {
    if row.relationship_to_parent != RelationshipToParent::Child {
      continue;
    }
    if affected.contains(&row.id) || row.link_to.as_ref().is_some_and(|target| affected.contains(target)) {
      if let Some(parent) = &row.parent_id
        && can_read(row)
      {
        containers.insert(parent.clone());
      }
    }
  }
  for item in db.item.user_items(owner) {
    if item.id != table.id
      && containers.contains(&item.id)
      && table_view(item)
      && item.table_columns.iter().flatten().skip(1).any(|col| matches(&col.name))
      && can_read(item)
    {
      report.other_views.insert(label(item));
    }
    let Some(work) = &item.work else { continue };
    let references = work.inputs.iter().flatten().any(|input| match input {
      WorkInput::Field(field) | WorkInput::Cell(field) => {
        matches(field) && (work.recipe || item.parent_id.as_ref().is_some_and(|id| affected.contains(id)))
      }
      WorkInput::ChildrenField { container_id, field } => containers.contains(container_id) && matches(field),
      WorkInput::Column { table_id, index } => table_id == &table.id && *index == request.column as i64,
      _ => false,
    });
    if references && can_read(item) {
      let kind = if work.recipe { "Recipe" } else { "Work" };
      report.references.insert(format!("{kind} — {}", label(item)));
    }
  }
  db.item.validate_field_writes(changes.iter().map(|(_, item)| item))?;
  let scope =
    (&table.id, request.column, &request.from, &request.to, request.include_links, placements, sources, &report);
  report.token = format!("{:x}", Sha256::digest(serde_json::to_vec(&scope)?));
  Ok((report, changes))
}

pub(super) async fn handle(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json: &str,
  session: &Option<Session>,
) -> InfuResult<Option<String>> {
  let owner = &session.as_ref().ok_or("Sign in to rename a field.")?.user_id;
  let request: Request = serde_json::from_str(json)?;
  let mut db = db.lock().await;
  let (mut preview, mut changes) = plan(&db, owner, &request, |_| true, |_| true)?;
  if request.confirm.as_ref() != Some(&preview.token) || !preview.conflicts.is_empty() {
    return Ok(Some(serde_json::to_string(&preview)?));
  }
  let now = unix_now_secs_i64()?;
  for (_, item) in &mut changes {
    item.last_modified_date = now;
  }
  let watch = work_items::StalenessWatch::before_fields(&db, owner, changes.iter().map(|(old, _)| old));
  db.item.rename_fields(owner, &changes).await?;
  let mut deltas = HashMap::new();
  let mut follow = Vec::new();
  for (old, new) in &changes {
    follow.push(item_ops::after_item_update(&db, old, new, false, &mut deltas)?);
  }
  // Leave the initiating client subscribed to these changes too.
  flush_container_sync_changes(&mut db, owner, deltas, HashSet::new());
  watch.send_changes(&mut db);
  drop(db);
  for action in follow {
    action.queue();
  }
  preview.applied = true;
  Ok(Some(serde_json::to_string(&preview)?))
}

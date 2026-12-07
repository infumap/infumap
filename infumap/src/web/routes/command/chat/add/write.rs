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

//! An `infumap_add` call planned and written under one database lock, with the container sync deltas the add-item
//! command records, so open views pick up the new items.

use std::collections::{HashMap, HashSet};

use infusdk::item::{ItemType, RelationshipToParent};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use tokio::sync::MutexGuard;

use super::plan::{AddPlan, Grant, plan};
use super::spec::{AddCall, Problem};
use crate::ai::fragment_indexing::enqueue_item_search_index_removal;
use crate::ai::title_indexing::enqueue_item_title_index_update;
use crate::storage::db::Db;
use crate::web::routes::command::{
  ContainerSyncAck, add_attachment_snapshot_delta_for_parent, build_child_upsert_delta, flush_container_sync_changes,
  maybe_container_id_for_attachment_parent, merge_container_delta,
};

/// A call written.
pub struct Done {
  pub plan: AddPlan,
  /// The versions of the containers whose views changed, as a command's response carries them.
  pub sync_ack: Option<ContainerSyncAck>,
  user_id: Uid,
  /// Items whose titles are to be indexed: those added, and the existing items given attachments, whose cells and
  /// attachments are part of what search matches.
  indexed: Vec<Uid>,
}

impl Done {
  /// Queues the search index updates. Call once the database lock is released, as the commands do: the indexers
  /// take the lock themselves.
  pub fn queue_indexing(&self) {
    for id in &self.plan.replaced {
      enqueue_item_search_index_removal(&self.user_id, id);
    }
    for id in &self.indexed {
      enqueue_item_title_index_update(&self.user_id, id);
    }
  }
}

/// Plans a call and, if it has no problems, writes it. With problems nothing is written.
///
/// Planning and writing happen under the one lock the caller holds, so nothing changes between the checks and the
/// writes. A failure part way through the writes leaves the items written so far: there is no transaction to roll
/// back. That is the experiment's rule; a real feature needs durable batches.
pub async fn execute(
  db: &mut MutexGuard<'_, Db>,
  grant: &Grant<'_>,
  call: &AddCall,
) -> InfuResult<Result<Done, Vec<Problem>>> {
  let plan = match plan(db, grant, call) {
    Ok(plan) => plan,
    Err(problems) => return Ok(Err(problems)),
  };
  for id in &plan.replaced {
    db.item.remove(id).await?;
  }
  for item in &plan.items {
    db.item.add(item.clone()).await?;
  }

  // Deltas are built once everything is written, so the attachment snapshots they carry are complete. Items inside
  // new containers need none: the container arrives with the delta for its own parent, and its children load when it
  // is opened.
  let new_ids = plan.items.iter().map(|item| &item.id).collect::<HashSet<_>>();
  let mut deltas = HashMap::new();
  let mut given_attachments = Vec::<&Uid>::new();
  for item in &plan.items {
    let Some(parent_id) = item.parent_id.as_ref().filter(|parent_id| !new_ids.contains(parent_id)) else {
      continue;
    };
    match item.relationship_to_parent {
      RelationshipToParent::Child => merge_container_delta(&mut deltas, parent_id, build_child_upsert_delta(db, item)?),
      RelationshipToParent::Attachment if !given_attachments.contains(&parent_id) => given_attachments.push(parent_id),
      _ => {}
    }
  }
  // A replaced placeholder's item is given an attachment too, so it is listed.
  for parent_id in &given_attachments {
    if let Some(container_id) = maybe_container_id_for_attachment_parent(db, parent_id)? {
      let mut delta = Default::default();
      add_attachment_snapshot_delta_for_parent(db, &mut delta, parent_id)?;
      merge_container_delta(&mut deltas, &container_id, delta);
    }
  }
  let sync_ack = flush_container_sync_changes(db, &grant.user_id.to_owned(), deltas, HashSet::new());

  let indexed = plan
    .items
    .iter()
    .filter(|item| item.item_type != ItemType::Placeholder)
    .map(|item| item.id.clone())
    .chain(given_attachments.into_iter().cloned())
    .collect();
  Ok(Ok(Done { plan, sync_ack, user_id: grant.user_id.to_owned(), indexed }))
}

#[cfg(test)]
mod tests {
  use super::super::spec::parse_call;
  use super::*;
  use crate::storage::db::container_sync::ContainerSyncLookup;
  use crate::web::routes::command::scope::test_db::TestDb;
  use infusdk::item::{Item, TableColumn, TableFlags};
  use infusdk::util::geometry::{GRID_SIZE, Vector};
  use serde_json::{Value, json};

  fn link(id: &Uid) -> String {
    format!("infumap://{id}")
  }

  async fn run(db: &tokio::sync::Mutex<Db>, user_id: &Uid, call: Value) -> Result<Done, Vec<Problem>> {
    let call = parse_call(&call).unwrap_or_else(|problems| panic!("{problems:?}"));
    let attached = HashSet::new();
    let grant = Grant { user_id, scope: None, attached: &attached };
    execute(&mut db.lock().await, &grant, &call).await.unwrap()
  }

  /// The delta recorded for a container since `version`, which a client that has it open would be sent.
  fn delta_since(
    db: &mut Db,
    user_id: &Uid,
    container_id: &Uid,
    version: u64,
  ) -> crate::storage::db::container_sync::ContainerSyncDelta {
    let epoch = db.container_sync.epoch_for_user(user_id);
    match db.container_sync.sync_lookup(user_id, container_id, Some(epoch), Some(version)) {
      ContainerSyncLookup::Delta { delta, .. } => delta,
      ContainerSyncLookup::UpToDate => panic!("no change recorded"),
      ContainerSyncLookup::Snapshot { .. } => panic!("a snapshot was required"),
    }
  }

  /// Sorted: a delta keeps its items in no particular order.
  fn ids(json: &[serde_json::Map<String, Value>]) -> Vec<String> {
    let mut ids = json.iter().map(|item| item["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    ids.sort();
    ids
  }

  /// A table on the home page with a row whose first cell is empty, and the database moved behind a lock.
  async fn setup() -> (tokio::sync::Mutex<Db>, Uid, Uid, Uid, Uid, Uid, impl Drop) {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let columns = ["Name", "Rating", "Website"]
      .iter()
      .map(|name| TableColumn { width_gr: 4 * GRID_SIZE, name: (*name).to_owned(), align: None })
      .collect::<Vec<_>>();
    let table = t
      .add(Item::new_table(
        &home,
        vec![],
        Vector { x: 0, y: 0 },
        12 * GRID_SIZE,
        6 * GRID_SIZE,
        RelationshipToParent::Child,
        "Hotels",
        TableFlags::None,
        columns,
        3,
        "",
      ))
      .await;
    let row = t.note(&table, "Kyoto Inn", RelationshipToParent::Child).await;
    let placeholder = t.add(Item::new_placeholder(&row, vec![])).await;
    for container in [&home, &table] {
      t.db.container_sync.mark_client_access(&t.user_id, container);
    }
    let TestDb { db, user_id, dir, .. } = t;
    (tokio::sync::Mutex::new(db), user_id, home, table, row, placeholder, dir)
  }

  #[tokio::test]
  async fn a_call_is_written_and_open_views_are_told() {
    let (db, user_id, home, table, row, placeholder, _dir) = setup().await;
    let (home_version, table_version) = {
      let db = db.lock().await;
      (
        db.container_sync.version_for_container(&user_id, &home),
        db.container_sync.version_for_container(&user_id, &table),
      )
    };
    let done = run(
      &db,
      &user_id,
      json!({"additions": [
        {"at": {"into": link(&home)}, "items": [
          {"type": "note", "text": "Summary", "x": 20, "y": 2},
          {"type": "table", "title": "Inns", "x": 20, "y": 5, "columns": [{"name": "Inn"}, {"name": "Rating"}],
            "items": [{"type": "note", "text": "Gion House", "attachments": [{"type": "rating", "value": 4}]}]}]},
        {"at": {"attachTo": link(&row), "index": 0}, "items": [{"type": "rating", "value": 5}]}]}),
    )
    .await
    .unwrap_or_else(|problems| panic!("{problems:?}"));
    let created = |path: &str| done.plan.created.iter().find(|created| created.path == path).unwrap().item_id.clone();
    let (summary, inns, gion, cell) = (
      created("additions[0].items[0]"),
      created("additions[0].items[1]"),
      created("additions[0].items[1].items[0]"),
      created("additions[1].items[0]"),
    );

    let mut db = db.lock().await;
    for id in done.plan.items.iter().map(|item| &item.id) {
      assert_eq!(db.item.get(id).unwrap().owner_id, user_id);
    }
    assert!(db.item.get(&placeholder).is_err(), "the filled cell's placeholder is gone");
    let mut acked =
      done.sync_ack.as_ref().unwrap().containers.iter().map(|container| container.id.clone()).collect::<Vec<_>>();
    acked.sort();
    let mut expected = vec![home.clone(), table.clone()];
    expected.sort();
    assert_eq!(acked, expected);

    // The page is told of its new children, with the new table's rows left to load when it is shown.
    let delta = delta_since(&mut db, &user_id, &home, home_version);
    let mut expected = vec![summary.clone(), inns.clone()];
    expected.sort();
    assert_eq!(ids(&delta.child_upserts()), expected);
    assert!(delta.child_deletes().is_empty());
    // The table is told of its row's new attachments, the rating in place of the placeholder.
    let delta = delta_since(&mut db, &user_id, &table, table_version);
    assert!(delta.child_upserts().is_empty());
    let snapshot = delta.attachment_snapshots_json();
    let cells = snapshot[&row].as_array().unwrap().iter().map(|cell| cell["id"].as_str().unwrap()).collect::<Vec<_>>();
    assert_eq!(cells, [cell.as_str()]);

    // Everything added is indexed, and so is the row given a cell; the new table's own rows are indexed as added.
    for id in [&summary, &inns, &gion, &cell, &row] {
      assert!(done.indexed.contains(id), "{id}");
    }
    assert_eq!(done.plan.replaced, [placeholder]);
  }

  #[tokio::test]
  async fn a_call_with_any_problem_writes_nothing() {
    let (db, user_id, home, table, row, placeholder, _dir) = setup().await;
    let count = |db: &Db| db.item.get_children(&home).unwrap().len() + db.item.get_attachments(&row).unwrap().len();
    let (before, version) = {
      let db = db.lock().await;
      (count(&db), db.container_sync.version_for_container(&user_id, &table))
    };
    let problems = run(
      &db,
      &user_id,
      json!({"additions": [
        {"at": {"into": link(&home)}, "items": [{"type": "note", "text": "Fine", "x": 1, "y": 1}]},
        {"at": {"attachTo": link(&row), "index": 0}, "items": [{"type": "rating", "value": 5}]},
        {"at": {"into": link(&row)}, "items": [{"type": "note", "text": "A row is not a container"}]}]}),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(problems.len(), 1, "{problems:?}");
    let db = db.lock().await;
    assert_eq!(count(&db), before);
    assert!(db.item.get(&placeholder).is_ok());
    assert_eq!(db.container_sync.version_for_container(&user_id, &table), version);
  }
}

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
//! command records, so open views pick up the new items. Text and file objects are stored first, outside the lock,
//! as in the add-item command. Items with "fromUrl" are downloaded before storage.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[cfg(test)]
use infusdk::item::ItemType;
use infusdk::item::{RelationshipToParent, is_data_item_type};
use infusdk::util::infu::{InfuError, InfuResult};
use infusdk::util::uid::Uid;
use log::warn;
use tokio::sync::{Mutex, MutexGuard};
use tokio::task::JoinSet;

use super::download::{Downloader, download_all};
use super::plan::{AddPlan, Grant, plan};
use super::spec::{AddCall, Problem, ProblemCode, SpecKind};
use crate::ai::title_indexing::enqueue_item_title_index_update;
use crate::storage::db::Db;
use crate::storage::object::{self, ObjectStore};
use crate::web::routes::command::item_ops::{UpdateFollowUp, item_added, write_item_update};
use crate::web::routes::command::{
  add_attachment_snapshot_delta_for_parent, build_child_upsert_delta, flush_container_sync_changes,
  maybe_container_id_for_attachment_parent, merge_container_delta,
};

/// How many objects are stored at once.
const CONCURRENT_PUTS: usize = 8;

/// A call written.
pub struct Done {
  pub plan: AddPlan,
  user_id: Uid,
  data_dir: String,
  /// Items whose titles are to be indexed: those added, and the existing items given attachments, whose cells and
  /// attachments are part of what search matches.
  indexed: Vec<Uid>,
  /// The text of each text item added, by id, for its local copy.
  texts: HashMap<Uid, String>,
  /// What moving items into composites made for items added below them leaves to do.
  follow_ups: Vec<UpdateFollowUp>,
}

impl Done {
  /// Runs upload follow-ups for new data items and queues title updates for other affected items.
  /// Call once the database lock is released, as the background workers take the lock themselves.
  pub async fn finish(&mut self) {
    for follow_up in std::mem::take(&mut self.follow_ups) {
      follow_up.queue();
    }
    let data_items = self
      .plan
      .items
      .iter()
      .filter(|item| is_data_item_type(item.item_type))
      .map(|item| (&item.id, item))
      .collect::<HashMap<_, _>>();
    for id in &self.indexed {
      if let Some(item) = data_items.get(id) {
        // A destination in the trash is refused, so nothing added is in it.
        let local_text_copy = self.texts.get(id).map(String::as_bytes);
        item_added(&self.data_dir, item, local_text_copy, false).await;
      } else {
        enqueue_item_title_index_update(&self.user_id, id);
      }
    }
  }
}

/// Why a call wasn't written, or not all of it.
pub enum Failed {
  /// Nothing was written.
  Problems(Vec<Problem>),
  /// An item's data couldn't be stored, so nothing was written.
  NotStored(InfuError),
  /// Writing failed part way, so some of the call may have been written.
  PartWay(InfuError),
}

/// Writes a call as `execute` does, downloading and storing data objects first.
///
/// The call is planned before any I/O and planned again under the lock that writes it. Data objects are stored under
/// the IDs chosen when the call was parsed. A failed download leaves out its item and its attachments, and the second
/// plan reports the failure. After writing, all staged objects without a corresponding item are deleted.
pub async fn write(
  db: &Arc<Mutex<Db>>,
  object_store: Option<&Arc<ObjectStore>>,
  downloader: Option<&Downloader>,
  grant: &Grant<'_>,
  call: &mut AddCall,
) -> Result<Done, Failed> {
  let downloads = call.downloads();
  let has_files = downloads.iter().any(|spec| matches!(spec.kind, SpecKind::File(_)));
  let downloads = !downloads.is_empty();
  let outcome = |result: InfuResult<Result<Done, Vec<Problem>>>| match result {
    Ok(Ok(done)) => Ok(done),
    Ok(Err(problems)) => Err(Failed::Problems(problems)),
    Err(e) => Err(Failed::PartWay(e)),
  };
  if !downloads && call.texts().is_empty() {
    return outcome(execute(&mut db.lock().await, grant, call).await);
  }
  let Some(object_store) = object_store else {
    return Err(Failed::Problems(vec![Problem {
      code: ProblemCode::InvalidInput,
      path: String::new(),
      message: if has_files { "File items can't be added here." } else { "Text items can't be added here." }.to_owned(),
    }]));
  };
  if downloads && downloader.is_none() {
    return Err(Failed::Problems(vec![Problem {
      code: ProblemCode::InvalidInput,
      path: String::new(),
      message: if has_files {
        "\"fromUrl\" isn't available: no download service is set up."
      } else {
        "\"fromUrl\" isn't available: no download service is set up. Give text items their \"text\"."
      }
      .to_owned(),
    }]));
  }
  let key = {
    let db = db.lock().await;
    if let Err(problems) = plan(&db, grant, call) {
      return Err(Failed::Problems(problems));
    }
    match db.user.get(&grant.user_id.to_owned()) {
      Some(user) => user.object_encryption_key.clone(),
      None => return Err(Failed::NotStored("The user was not found.".into())),
    }
  };
  if let (true, Some(downloader)) = (downloads, downloader) {
    download_all(downloader, call).await;
  }
  let data = call
    .specs_to_write()
    .into_iter()
    .filter(|spec| matches!(spec.kind, SpecKind::Text(_) | SpecKind::File(_)))
    .collect::<Vec<_>>();
  let user_id = grant.user_id.to_owned();
  let mut stored = Vec::new();
  for chunk in data.chunks(CONCURRENT_PUTS) {
    let mut puts = JoinSet::new();
    for spec in chunk {
      let (id, bytes) = match &spec.kind {
        SpecKind::Text(text) => (text.id.clone(), Arc::new(text.text.as_bytes().to_vec())),
        SpecKind::File(file) => {
          let downloaded = file.downloaded.as_ref().expect("files without content were left out by download_all");
          (file.id.clone(), downloaded.bytes.clone())
        }
        _ => unreachable!("only data items are staged"),
      };
      let (object_store, user_id, key) = (object_store.clone(), user_id.clone(), key.clone());
      puts.spawn(async move {
        object::put(object_store, &user_id, &id, &bytes, &key).await.map(|()| id).map_err(|e| e.to_string())
      });
    }
    let mut failure = None;
    while let Some(put) = puts.join_next().await {
      match put.map_err(|e| e.to_string()).and_then(|put| put) {
        Ok(id) => stored.push(id),
        Err(e) => {
          failure.get_or_insert(e);
        }
      }
    }
    if let Some(e) = failure {
      discard(object_store, &user_id, &stored).await;
      return Err(Failed::NotStored(e.into()));
    }
  }

  let mut db = db.lock().await;
  let result = execute(&mut db, grant, call).await;
  let unwritten = stored.into_iter().filter(|id| db.item.get(id).is_err()).collect::<Vec<_>>();
  drop(db);
  discard(object_store, &user_id, &unwritten).await;
  outcome(result)
}

/// Deletes the objects of items that weren't written. One that can't be deleted is left behind: nothing refers to
/// it, and the call's result is the same.
async fn discard(object_store: &Arc<ObjectStore>, user_id: &Uid, ids: &[Uid]) {
  for id in ids {
    if let Err(e) = object::delete(object_store.clone(), user_id, id).await {
      warn!("Could not delete the object of item '{id}', which wasn't added: {e}");
    }
  }
}

/// Plans a call and, if it has no problems, writes it. With problems nothing is written.
///
/// Planning and writing happen under the one lock the caller holds, so nothing changes between the checks and the
/// writes. A failure part way through the writes leaves the items written so far: there is no transaction to roll
/// back. That is the experiment's rule; a real feature needs durable batches.
async fn execute(
  db: &mut MutexGuard<'_, Db>,
  grant: &Grant<'_>,
  call: &AddCall,
) -> InfuResult<Result<Done, Vec<Problem>>> {
  let plan = match plan(db, grant, call) {
    Ok(plan) => plan,
    Err(problems) => return Ok(Err(problems)),
  };
  let staleness = crate::web::routes::command::work_items::StalenessWatch::before_fields(
    db,
    &grant.user_id.to_owned(),
    plan.items.iter().chain(plan.moved.iter().flat_map(|(a, b)| [a, b])),
  );
  for item in &plan.items {
    db.item.add(item.clone()).await?;
  }
  let mut deltas = HashMap::new();
  let mut follow_ups = Vec::new();
  for (old, item) in &plan.moved {
    follow_ups.push(write_item_update(db, old, item, &mut deltas).await?);
  }

  // Deltas are built once everything is written, so the attachment snapshots they carry are complete. Items inside
  // new containers need none: the container arrives with the delta for its own parent, and its children load when it
  // is opened.
  let new_ids = plan.items.iter().map(|item| &item.id).collect::<HashSet<_>>();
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
  for parent_id in &given_attachments {
    if let Some(container_id) = maybe_container_id_for_attachment_parent(db, parent_id)? {
      let mut delta = Default::default();
      add_attachment_snapshot_delta_for_parent(db, &mut delta, parent_id)?;
      merge_container_delta(&mut deltas, &container_id, delta);
    }
  }
  // A command returns the ack so the client that sent it knows it already has these versions. Here no client sent the
  // write: the chat's client asks for a container sync when the tool finishes, and gets the deltas like any other view.
  let _ = flush_container_sync_changes(db, &grant.user_id.to_owned(), deltas, HashSet::new());
  staleness.send_changes(db);

  let indexed = plan.items.iter().map(|item| item.id.clone()).chain(given_attachments.into_iter().cloned()).collect();
  let texts = call
    .texts()
    .into_iter()
    .filter(|text| text.failed.is_none())
    .map(|text| (text.id.clone(), text.text.clone()))
    .collect();
  let data_dir = db.item.data_dir().to_owned();
  Ok(Ok(Done { plan, user_id: grant.user_id.to_owned(), data_dir, indexed, texts, follow_ups }))
}

#[cfg(test)]
mod tests {
  use super::super::spec::parse_call;
  use super::*;
  use crate::storage::db::container_sync::ContainerSyncLookup;
  use crate::web::routes::command::chat::grant::pages_below;
  use crate::web::routes::command::scope::test_db::TestDb;
  use crate::web::routes::command::scope::{ResolvedScope, resolve_item_scope};
  use infusdk::item::{Item, NoteFlags, TableColumn, TableFlags};
  use infusdk::util::geometry::{GRID_SIZE, Vector};
  use infusdk::web::WebApiJsonSerializable;
  use serde_json::{Value, json};

  fn link(id: &Uid) -> String {
    format!("infumap://{id}")
  }

  /// A scope of the home page, so everything below it, with every page below it granted, so the chat may write
  /// anywhere below it.
  fn home_scope(db: &Db, user_id: &Uid) -> (ResolvedScope, HashSet<Uid>) {
    let home = db.user.get(user_id).unwrap().home_page_id.clone();
    (resolve_item_scope(db, user_id, std::slice::from_ref(&home)).unwrap(), pages_below(db, &home))
  }

  async fn run(db: &tokio::sync::Mutex<Db>, user_id: &Uid, call: Value) -> Result<Done, Vec<Problem>> {
    let call = parse_call(&call).unwrap_or_else(|problems| panic!("{problems:?}"));
    let mut db = db.lock().await;
    let (scope, granted) = home_scope(&db, user_id);
    let grant = Grant { user_id, scope: Some(&scope), granted: &granted };
    execute(&mut db, &grant, &call).await.unwrap()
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
    let comment = t.note(&row, "Existing comment", RelationshipToParent::Attachment).await;
    for container in [&home, &table] {
      t.db.container_sync.mark_client_access(&t.user_id, container);
    }
    let TestDb { db, user_id, dir, .. } = t;
    (tokio::sync::Mutex::new(db), user_id, home, table, row, comment, dir)
  }

  #[tokio::test]
  async fn a_call_is_written_and_open_views_are_told() {
    let (db, user_id, home, table, row, comment, _dir) = setup().await;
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
      json!({"version": 2, "additions": [
        {"at": {"into": link(&home)}, "items": [
          {"type": "note", "text": "Summary", "x": 20, "y": 2},
          {"type": "table", "title": "Inns", "x": 20, "y": 5, "columns": [{"name": "Inn"}, {"name": "Rating"}],
            "items": [{"type": "note", "text": "Gion House", "attachments": [{"type": "rating", "field": "Rating", "value": 4}]}]}]},
        {"at": {"attachTo": link(&row), "field": "Rating"}, "items": [{"type": "rating", "value": 5}]}]}),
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
    assert_eq!(db.item.get(&cell).unwrap().field.as_deref(), Some("Rating"));

    // The page is told of its new children, with the new table's rows left to load when it is shown.
    let delta = delta_since(&mut db, &user_id, &home, home_version);
    let mut expected = vec![summary.clone(), inns.clone()];
    expected.sort();
    assert_eq!(ids(&delta.child_upserts()), expected);
    assert!(delta.child_deletes().is_empty());
    // The table is told of its row's new attachments, including the existing comment.
    let delta = delta_since(&mut db, &user_id, &table, table_version);
    assert!(delta.child_upserts().is_empty());
    let snapshot = delta.attachment_snapshots_json();
    let cells = snapshot[&row].as_array().unwrap().iter().map(|cell| cell["id"].as_str().unwrap()).collect::<Vec<_>>();
    assert_eq!(cells, [comment.as_str(), cell.as_str()]);

    // Everything added is indexed, and so is the row given a cell; the new table's own rows are indexed as added.
    for id in [&summary, &inns, &gion, &cell, &row] {
      assert!(done.indexed.contains(id), "{id}");
    }
  }

  #[tokio::test]
  async fn a_call_with_any_problem_writes_nothing() {
    let (db, user_id, home, table, row, comment, _dir) = setup().await;
    let count = |db: &Db| db.item.get_children(&home).unwrap().len();
    let (before, version) = {
      let db = db.lock().await;
      (count(&db), db.container_sync.version_for_container(&user_id, &table))
    };
    let problems = run(
      &db,
      &user_id,
      json!({"version": 2, "additions": [
        {"at": {"into": link(&home)}, "items": [{"type": "note", "text": "Fine", "x": 1, "y": 1}]},
        {"at": {"attachTo": link(&row), "field": "Rating"}, "items": [{"type": "rating", "value": 5}]},
        {"at": {"into": link(&row)}, "items": [{"type": "note", "text": "A row is not a container"}]}]}),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(problems.len(), 1, "{problems:?}");
    let db = db.lock().await;
    assert_eq!(count(&db), before);
    let remaining = db.item.get_attachments(&row).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, comment);
    assert_eq!(db.container_sync.version_for_container(&user_id, &table), version);
  }

  fn local_object_store(db: &Db) -> Arc<ObjectStore> {
    let data_dir = db.item.data_dir().to_owned();
    object::new(&data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None)
      .unwrap()
  }

  async fn write_call(
    db: &Arc<Mutex<Db>>,
    object_store: Option<&Arc<ObjectStore>>,
    user_id: &Uid,
    call: &mut AddCall,
  ) -> Result<Done, Failed> {
    write_with(db, object_store, None, user_id, call).await
  }

  async fn write_with(
    db: &Arc<Mutex<Db>>,
    object_store: Option<&Arc<ObjectStore>>,
    downloader: Option<&Downloader>,
    user_id: &Uid,
    call: &mut AddCall,
  ) -> Result<Done, Failed> {
    let (scope, granted) = home_scope(&*db.lock().await, user_id);
    let grant = Grant { user_id, scope: Some(&scope), granted: &granted };
    write(db, object_store, downloader, &grant, call).await
  }

  #[tokio::test]
  async fn text_items_are_stored_then_written_with_a_local_copy() {
    let (db, user_id, home, _, row, _, _dir) = setup().await;
    let db = Arc::new(db);
    let object_store = local_object_store(&*db.lock().await);
    let mut call = parse_call(&json!({"version": 2, "additions": [
      {"at": {"into": link(&home)}, "items": [
        {"type": "text", "title": "Report.md", "text": "# Findings\n\nAll good.", "x": 2, "y": 2,
          "attachments": [{"type": "rating", "value": 3}]}]},
      {"at": {"attachTo": link(&row), "field": "Notes"}, "items": [{"type": "text", "title": "notes.txt", "text": "plain"}]}]}))
    .unwrap();
    let texts = call.texts().into_iter().map(|text| (text.id.clone(), text.text.clone())).collect::<Vec<_>>();
    let mut done = match write_call(&db, Some(&object_store), &user_id, &mut call).await {
      Ok(done) => done,
      Err(Failed::Problems(problems)) => panic!("{problems:?}"),
      Err(Failed::NotStored(e) | Failed::PartWay(e)) => panic!("{e}"),
    };
    done.finish().await;

    let db = db.lock().await;
    let key = db.user.get(&user_id).unwrap().object_encryption_key.clone();
    for ((id, text), mime_type) in texts.iter().zip(["text/markdown", "text/plain"]) {
      let item = db.item.get(id).unwrap();
      assert_eq!(item.item_type, ItemType::Text);
      assert_eq!(item.mime_type.as_deref(), Some(mime_type));
      assert_eq!(item.file_size_bytes, Some(text.len() as i64));
      // The item serializes as one the client sent would, so the store and clients accept it.
      Item::from_api_json(&item.to_api_json().unwrap()).unwrap();
      let stored = object::get(object_store.clone(), user_id.clone(), id.clone(), &key).await.unwrap();
      assert_eq!(stored, text.as_bytes());
      let copy = crate::ai::fragment::sources::read_local_text_copy(db.item.data_dir(), item).await.unwrap();
      assert_eq!(copy.as_deref(), Some(text.as_bytes()));
    }
    let report = db.item.get(&texts[0].0).unwrap();
    assert_eq!(report.parent_id.as_ref(), Some(&home));
    assert_eq!(report.spatial_position_gr, Some(Vector { x: 2 * GRID_SIZE, y: 2 * GRID_SIZE }));
    assert_eq!(db.item.get_attachments(&texts[0].0).unwrap().len(), 1);
  }

  #[tokio::test]
  async fn a_call_with_problems_stores_no_text() {
    let (db, user_id, _, table, _, _, _dir) = setup().await;
    let db = Arc::new(db);
    let object_store = local_object_store(&*db.lock().await);
    // A table's rows have no position, which only the database knows this table is.
    let mut call = parse_call(&json!({"version": 2, "additions": [{"at": {"into": link(&table)}, "items": [
      {"type": "text", "title": "a.md", "text": "a", "x": 1, "y": 1}]}]}))
    .unwrap();
    let id = call.texts()[0].id.clone();
    let Err(Failed::Problems(problems)) = write_call(&db, Some(&object_store), &user_id, &mut call).await else {
      panic!("written")
    };
    assert!(!problems.is_empty());
    let key = db.lock().await.user.get(&user_id).unwrap().object_encryption_key.clone();
    assert!(object::get(object_store.clone(), user_id.clone(), id.clone(), &key).await.is_err());
    assert!(db.lock().await.item.get(&id).is_err());

    // Without an object store, as when testing the tools, text items are refused and the rest isn't affected.
    let mut call = parse_call(&json!({"version": 2, "additions": [{"at": {"into": link(&table)}, "items": [
      {"type": "text", "title": "a.md", "text": "a"}]}]}))
    .unwrap();
    let Err(Failed::Problems(problems)) = write_call(&db, None, &user_id, &mut call).await else { panic!("written") };
    assert_eq!(problems[0].message, "Text items can't be added here.");
    let mut call = parse_call(&json!({"version": 2, "additions": [{"at": {"into": link(&table)}, "items": [
      {"type": "note", "text": "a"}]}]}))
    .unwrap();
    assert!(write_call(&db, None, &user_id, &mut call).await.is_ok());
  }

  fn written(result: Result<Done, Failed>) -> Done {
    match result {
      Ok(done) => done,
      Err(Failed::Problems(problems)) => panic!("{problems:?}"),
      Err(Failed::NotStored(e) | Failed::PartWay(e)) => panic!("{e}"),
    }
  }

  /// Ordered as shown: a row's cells are its attachments in order.
  fn attachments_in_order(db: &Db, id: &Uid) -> Vec<Item> {
    let mut attachments = db.item.get_attachments(id).unwrap().into_iter().cloned().collect::<Vec<_>>();
    attachments.sort_by(|a, b| crate::util::ordering::compare_orderings(&a.ordering, &b.ordering).cmp(&0));
    attachments
  }

  #[tokio::test]
  async fn a_failed_download_leaves_out_only_its_item() {
    let (db, user_id, _, table, row, comment, _dir) = setup().await;
    let db = Arc::new(db);
    let object_store = local_object_store(&*db.lock().await);
    let downloader = super::super::download::tests::downloader(super::super::download::tests::fake_service().await);
    let download = |title: &str, path: &str| json!({"type": "text", "title": title, "fromUrl": format!("https://news.example{path}")});
    let mut call = parse_call(&json!({"version": 2, "additions": [
      {"at": {"into": link(&table)}, "items": [
        {"type": "note", "text": "20240312_A", "attachments": [download("a.md", "/ok/a"), {"type": "rating", "field": "Rating", "value": 4}]},
        {"type": "note", "text": "B", "attachments": [download("b.md", "/missing"), {"type": "rating", "field": "Rating", "value": 2}]},
        {"type": "note", "text": "C", "attachments": [{"type": "rating", "value": 3}, download("e.md", "/missing")]},
        {"type": "text", "title": "c.md", "fromUrl": "https://news.example/missing", "attachments": [{"type": "rating", "value": 1}]}]},
      {"at": {"attachTo": link(&row), "field": "Rating"}, "items": [download("d.md", "/missing")]}]}))
    .unwrap();
    let ids = call.texts().into_iter().map(|text| text.id.clone()).collect::<Vec<_>>();
    let mut done = written(write_with(&db, Some(&object_store), Some(&downloader), &user_id, &mut call).await);
    done.finish().await;

    let result = done.plan.result_json();
    assert_eq!(
      result["notAdded"],
      json!([
        {"path": "additions[0].items[1].attachments[0]", "reason": "Not added: Failed to fetch URL: HTTP 404."},
        {"path": "additions[0].items[2].attachments[1]", "reason": "Not added: Failed to fetch URL: HTTP 404."},
        {"path": "additions[0].items[3]", "reason": "Not added: Failed to fetch URL: HTTP 404."},
        {"path": "additions[1].items[0]", "reason": "Not added: Failed to fetch URL: HTTP 404."},
      ])
    );
    assert!(
      result["summary"]
        .as_str()
        .unwrap()
        .ends_with(" 4 text items not added: their download failed, as notAdded says."),
      "{result}"
    );
    let downloaded = result["created"]
      .as_array()
      .unwrap()
      .iter()
      .find(|created| created["path"] == "additions[0].items[0].attachments[0]")
      .unwrap();
    assert_eq!(downloaded["source"], "https://news.example/ok/a");
    assert_eq!(downloaded["start"], "# a\n\nText of a.");

    let db = db.lock().await;
    let key = db.user.get(&user_id).unwrap().object_encryption_key.clone();
    let stored = object::get(object_store.clone(), user_id.clone(), ids[0].clone(), &key).await.unwrap();
    assert_eq!(stored, b"# a\n\nText of a.");
    assert_eq!(db.item.get(&ids[0]).unwrap().file_size_bytes, Some(stored.len() as i64));
    for id in &ids[1..] {
      assert!(db.item.get(id).is_err());
      assert!(object::get(object_store.clone(), user_id.clone(), id.clone(), &key).await.is_err(), "{id}");
    }
    // A failed download leaves the other field intact.
    let rows = db.item.get_children(&table).unwrap();
    let b = rows.iter().find(|item| item.title.as_deref() == Some("B")).unwrap();
    let cells = attachments_in_order(&db, &b.id).into_iter().map(|item| item.item_type).collect::<Vec<_>>();
    assert_eq!(cells, [ItemType::Rating]);
    assert_eq!(db.item.get_attachments(&b.id).unwrap()[0].field.as_deref(), Some("Rating"));
    // A failed last cell leaves no empty cell behind.
    let c = rows.iter().find(|item| item.title.as_deref() == Some("C")).unwrap();
    let cells = attachments_in_order(&db, &c.id).into_iter().map(|item| item.item_type).collect::<Vec<_>>();
    assert_eq!(cells, [ItemType::Rating]);
    // The text item that failed was a row: neither it nor its rating was added.
    assert_eq!(rows.len(), 4);
    // The failed download leaves only the existing comment on this row.
    let remaining = db.item.get_attachments(&row).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, comment);
  }

  #[tokio::test]
  async fn after_a_failed_attachment_the_rest_close_the_gap() {
    let (db, user_id, home, _, _, _, _dir) = setup().await;
    let note = {
      let mut db = db.lock().await;
      let item = Item::new_note(
        &home,
        vec![],
        Vector { x: 0, y: 10 * GRID_SIZE },
        6 * GRID_SIZE,
        RelationshipToParent::Child,
        "Releases",
        NoteFlags::None,
        None,
      );
      let mut item = item;
      item.owner_id = user_id.clone();
      let id = item.id.clone();
      db.item.add(item).await.unwrap();
      id
    };
    let db = Arc::new(db);
    let object_store = local_object_store(&*db.lock().await);
    let downloader = super::super::download::tests::downloader(super::super::download::tests::fake_service().await);
    let mut call = parse_call(&json!({"version": 2, "additions": [{"at": {"attachTo": link(&note)}, "items": [
      {"type": "text", "title": "x.md", "fromUrl": "https://news.example/missing"},
      {"type": "text", "title": "y.md", "fromUrl": "https://news.example/ok/y"}]}]}))
    .unwrap();
    let done = written(write_with(&db, Some(&object_store), Some(&downloader), &user_id, &mut call).await);
    assert_eq!(done.plan.not_added.len(), 1);
    let db = db.lock().await;
    let attachments = attachments_in_order(&db, &note);
    assert_eq!(attachments.iter().map(|item| item.title.as_deref()).collect::<Vec<_>>(), [Some("y.md")]);
  }

  #[tokio::test]
  async fn with_every_download_failed_nothing_is_made() {
    let (db, user_id, home, _, _, _, _dir) = setup().await;
    let kyoto = {
      let mut db = db.lock().await;
      let mut item = Item::new_note(
        &home,
        vec![],
        Vector { x: 0, y: 10 * GRID_SIZE },
        6 * GRID_SIZE,
        RelationshipToParent::Child,
        "Kyoto",
        NoteFlags::None,
        None,
      );
      item.owner_id = user_id.clone();
      let id = item.id.clone();
      db.item.add(item).await.unwrap();
      id
    };
    let db = Arc::new(db);
    let object_store = local_object_store(&*db.lock().await);
    let downloader = super::super::download::tests::downloader(super::super::download::tests::fake_service().await);
    let before = db.lock().await.item.get_children(&home).unwrap().len();
    let mut call = parse_call(&json!({"version": 2, "additions": [{"at": {"below": link(&kyoto)}, "items": [
      {"type": "text", "title": "x.md", "fromUrl": "https://news.example/missing"}]}]}))
    .unwrap();
    let done = written(write_with(&db, Some(&object_store), Some(&downloader), &user_id, &mut call).await);
    assert_eq!(done.plan.summary, "Nothing was added. 1 text item not added: its download failed, as notAdded says.");
    let db = db.lock().await;
    // No composite was made for it: the note is where it was.
    assert_eq!(db.item.get(&kyoto).unwrap().parent_id.as_ref(), Some(&home));
    assert_eq!(db.item.get_children(&home).unwrap().len(), before);
  }

  #[tokio::test]
  async fn without_a_download_service_from_url_is_refused() {
    let (db, user_id, _, table, _, _, _dir) = setup().await;
    let db = Arc::new(db);
    let object_store = local_object_store(&*db.lock().await);
    let mut call = parse_call(&json!({"version": 2, "additions": [{"at": {"into": link(&table)}, "items": [
      {"type": "text", "title": "x.md", "fromUrl": "https://news.example/ok/x"}]}]}))
    .unwrap();
    let Err(Failed::Problems(problems)) = write_call(&db, Some(&object_store), &user_id, &mut call).await else {
      panic!("written")
    };
    assert!(problems[0].message.starts_with("\"fromUrl\" isn't available"), "{problems:?}");
  }

  #[tokio::test]
  async fn items_added_below_an_item_stack_with_it_in_a_composite() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let canvas = t.page(&home, "Canvas").await;
    let mut page = t.db.item.get(&canvas).unwrap().clone();
    page.arrange_algorithm = Some(infusdk::item::ArrangeAlgorithm::SpatialStretch);
    t.db.item.update(&page).await.unwrap();
    let kyoto = t
      .note_with(&canvas, "Kyoto", |item| {
        item.spatial_position_gr = Some(Vector { x: 2 * GRID_SIZE, y: 3 * GRID_SIZE });
        item.spatial_width_gr = Some(8 * GRID_SIZE);
      })
      .await;
    t.db.container_sync.mark_client_access(&t.user_id, &canvas);
    let version = t.db.container_sync.version_for_container(&t.user_id, &canvas);
    let TestDb { db, user_id, dir: _dir, .. } = t;
    let db = tokio::sync::Mutex::new(db);

    let note = |text: &str| json!({"type": "note", "text": text});
    let mut done = run(
      &db,
      &user_id,
      json!({"version": 2, "additions": [
        {"at": {"below": link(&kyoto)}, "items": [note("Gion"), note("Arashiyama")]},
        {"at": {"below": link(&kyoto)}, "items": [note("Fushimi")]}]}),
    )
    .await
    .unwrap_or_else(|problems| panic!("{problems:?}"));
    done.finish().await;
    assert_eq!(done.plan.summary, format!("Added 3 items below [Kyoto]({}).", link(&kyoto)));
    let mut guard = db.lock().await;
    let composite = guard.item.get(&kyoto).unwrap().parent_id.clone().unwrap();
    let made = guard.item.get(&composite).unwrap().clone();
    assert_eq!(made.item_type, ItemType::Composite);
    assert_eq!(made.parent_id, Some(canvas.clone()));
    assert_eq!(made.spatial_position_gr, Some(Vector { x: 2 * GRID_SIZE, y: 3 * GRID_SIZE }));
    assert_eq!(made.spatial_width_gr, Some(8 * GRID_SIZE));
    let mut members = guard.item.get_children(&composite).unwrap();
    members.sort_by(|a, b| crate::util::ordering::compare_orderings(&a.ordering, &b.ordering).cmp(&0));
    let titles = members.iter().map(|item| item.title.clone().unwrap()).collect::<Vec<_>>();
    // Each addition goes directly below the item, so the later one goes above the earlier.
    assert_eq!(titles, ["Kyoto", "Fushimi", "Gion", "Arashiyama"]);
    assert!(members.iter().all(|item| item.spatial_width_gr == Some(8 * GRID_SIZE)));
    assert_eq!(guard.item.get(&kyoto).unwrap().spatial_position_gr, Some(Vector { x: 0, y: 0 }));
    assert!(done.plan.created.iter().all(|created| created.in_id == composite));

    // Open views of the page are told the item left and the composite came.
    let delta = delta_since(&mut guard, &user_id, &canvas, version);
    assert_eq!(delta.child_deletes(), [kyoto.clone()]);
    assert_eq!(ids(&delta.child_upserts()), [composite.clone()]);
    drop(guard);

    // Below an item already in a composite, items join that composite.
    let gion = done.plan.created[0].item_id.clone();
    let below_gion = json!({"version": 2, "additions": [{"at": {"below": link(&gion)}, "items": [note("Uji")]}]});
    let result = run(&db, &user_id, below_gion).await.unwrap_or_else(|problems| panic!("{problems:?}"));
    assert_eq!(result.plan.created[0].in_id, composite);
    assert!(result.plan.moved.is_empty());
    let guard = db.lock().await;
    let mut members = guard.item.get_children(&composite).unwrap();
    members.sort_by(|a, b| crate::util::ordering::compare_orderings(&a.ordering, &b.ordering).cmp(&0));
    let titles = members.iter().map(|item| item.title.clone().unwrap()).collect::<Vec<_>>();
    assert_eq!(titles, ["Kyoto", "Fushimi", "Gion", "Uji", "Arashiyama"]);
    drop(guard);
    let found = run(
      &db,
      &user_id,
      json!({"version": 2, "additions": [{"at": {"below": link(&composite)}, "items": [note("x")]}]}),
    )
    .await
    .err()
    .unwrap();
    assert!(found[0].message.contains("is a composite"), "{found:?}");
    // What goes below an item goes in a composite, so the call is read as for one.
    let found = parse_call(
      &json!({"version": 2, "additions": [{"at": {"below": link(&kyoto)}, "items": [{"type": "note", "text": "x", "x": 1, "y": 1}]}]}),
    )
    .err()
    .unwrap();
    assert_eq!(found[0].path, "additions[0].items[0].x");
  }
}

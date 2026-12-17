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

//! Staleness, from runs recorded as the runner records them.

use infusdk::item::work::{WorkFields, WorkRead, WorkRun, WorkStatus};
use infusdk::item::{Item, RelationshipToParent, TableColumn, TableFlags};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::uid::new_uid;
use infusdk::web::WebApiJsonSerializable;

use super::super::item_to_api_json_map_with_capabilities;
use super::super::scope::test_db::TestDb;
use super::stale::{ran_with, recipe_stamp};
use super::test_answers::give_note;
use super::*;

async fn work(t: &mut TestDb, parent_id: &Uid, relationship: RelationshipToParent, fields: WorkFields) -> Uid {
  let item = Item::new_work(parent_id, vec![], Vector { x: 0, y: 0 }, 6 * GRID_SIZE, relationship, fields);
  t.add(item).await
}

fn asks(text: &str, inputs: Vec<WorkInput>) -> WorkFields {
  WorkFields { instruction: Some(text.to_owned()), inputs: Some(inputs), ..WorkFields::default() }
}

/// Gives the work item a note answer in place of any it had, recording what it read as a run would.
pub(super) async fn answer(db: &mut Db, id: &Uid, text: &str) {
  if let Some(old) = work_answer(db, db.item.get(id).unwrap()).map(|answer| answer.id.clone()) {
    db.item.remove(&old).await.unwrap();
  }
  give_note(db, id, text).await;
  let mut item = db.item.get(id).unwrap().clone();
  let recipe = definition_item(db, &item).unwrap().work.as_ref().unwrap();
  let access = Access { user_id: &item.owner_id, scope: None, granted: None };
  let inputs = recipe.inputs.as_deref().unwrap_or_default();
  let read = ran_with(db, &access, id, &resolve_references(db, &access, &item, inputs));
  item.work.as_mut().unwrap().run = Some(WorkRun {
    status: WorkStatus::Done,
    error: None,
    ran_at: Some(1),
    ran_with: Some(read),
    recipe: Some(recipe_stamp(recipe)),
    model: None,
  });
  // As the runner does on a new answer.
  item.last_modified_date += 1;
  db.item.update(&item).await.unwrap();
}

/// Changes an item as a client update does: lastModifiedDate stays as it was.
async fn edit(db: &mut Db, id: &Uid, change: impl FnOnce(&mut Item)) {
  let mut item = db.item.get(id).unwrap().clone();
  change(&mut item);
  db.item.update(&item).await.unwrap();
}

fn stale(db: &Db, id: &Uid) -> bool {
  is_stale(db, db.item.get(id).unwrap())
}

#[tokio::test]
async fn an_edit_to_an_input_makes_the_answer_stale_and_a_move_does_not() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let filing = t.note(&home, "Revenue grew 12%.", RelationshipToParent::Child).await;
  let cell = work(&mut t, &filing, RelationshipToParent::Attachment, asks("Ask.", vec![WorkInput::Attached])).await;
  assert!(!stale(&t.db, &cell), "never run");
  answer(&mut t.db, &cell, "Why?").await;
  assert!(!stale(&t.db, &cell));

  edit(&mut t.db, &filing, |item| item.spatial_position_gr = Some(Vector { x: 5 * GRID_SIZE, y: GRID_SIZE })).await;
  assert!(!stale(&t.db, &cell), "moved");

  edit(&mut t.db, &filing, |item| item.title = Some("Revenue grew 15%.".to_owned())).await;
  assert!(stale(&t.db, &cell), "edited");

  // Sent to clients, with attachments too, and with the answer, which the client draws in the work item's place.
  let answer_id = work_answer(&t.db, t.db.item.get(&cell).unwrap()).unwrap().id.clone();
  let db = tokio::sync::Mutex::new(t.db);
  let db = db.lock().await;
  let json = item_to_api_json_map_with_capabilities(&db, db.item.get(&cell).unwrap()).unwrap();
  assert_eq!(json.get("workStale"), Some(&Value::Bool(true)));
  assert_eq!(json["answer"]["id"], Value::String(answer_id.clone()));
  assert_eq!(json["answer"]["parentId"], Value::String(cell.clone()));
  let json = item_to_api_json_map_with_capabilities(&db, db.item.get(&filing).unwrap()).unwrap();
  assert_eq!(json.get("workStale"), None);
  assert_eq!(json.get("answer"), None);
  let attachments = super::super::attachments_to_api_json(&db, db.item.get_attachments(&filing).unwrap()).unwrap();
  assert_eq!(attachments[0].get("workStale"), Some(&Value::Bool(true)));
  assert_eq!(attachments[0]["answer"]["id"], Value::String(answer_id));
}

#[tokio::test]
async fn a_recipe_edit_makes_instances_stale_and_leaves_independent_work_current() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let second = t.note(&home, "Second filing.", RelationshipToParent::Child).await;
  let third = t.note(&home, "Third filing.", RelationshipToParent::Child).await;
  let recipe = WorkFields { recipe: true, ..asks("Ask.", vec![WorkInput::Attached]) };
  let recipe = work(&mut t, &home, RelationshipToParent::Attachment, recipe).await;
  let inherits = WorkFields { archetype_id: Some(recipe.clone()), ..WorkFields::default() };
  let inheritor = work(&mut t, &second, RelationshipToParent::Attachment, inherits).await;
  let own = asks("Summarize.", vec![WorkInput::Attached]);
  let independent = work(&mut t, &third, RelationshipToParent::Attachment, own).await;
  for id in [&inheritor, &independent] {
    answer(&mut t.db, id, "an answer").await;
  }
  assert!(!stale(&t.db, &recipe), "a recipe never runs, so it is never out of date");

  edit(&mut t.db, &recipe, |item| item.work.as_mut().unwrap().instruction = Some("Ask more.".to_owned())).await;
  assert!(stale(&t.db, &inheritor), "inherits the instruction");
  assert!(!stale(&t.db, &independent), "sets its own instruction");
  assert!(!stale(&t.db, &recipe));

  edit(&mut t.db, &independent, |item| item.work.as_mut().unwrap().instruction = Some("Summarize briefly.".to_owned()))
    .await;
  assert!(stale(&t.db, &independent), "its own recipe changed");
}

#[tokio::test]
async fn a_row_added_to_a_column_input_makes_the_answer_stale() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let columns = vec![TableColumn { width_gr: 240, name: "Filing".to_owned(), align: None }];
  let table = Item::new_table(
    &home,
    vec![],
    Vector { x: 0, y: 0 },
    12 * GRID_SIZE,
    8 * GRID_SIZE,
    RelationshipToParent::Child,
    "Filings",
    TableFlags::None,
    columns,
    1,
    "",
  );
  let table = t.add(table).await;
  let first = t.note(&table, "First filing.", RelationshipToParent::Child).await;
  let value = t.note(&first, "First", RelationshipToParent::Attachment).await;
  t.set_field(&value, "Summary").await;
  let column = WorkInput::ChildrenField { container_id: table.clone(), field: "Summary".to_owned() };
  let summary = work(&mut t, &home, RelationshipToParent::Child, asks("Summarize.", vec![column])).await;
  answer(&mut t.db, &summary, "One filing.").await;
  assert!(!stale(&t.db, &summary));

  t.note(&table, "Second filing.", RelationshipToParent::Child).await;
  assert!(stale(&t.db, &summary));
}

#[tokio::test]
async fn work_items_reading_their_page_leave_each_other_as_they_are() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let page = t.page(&home, "Filing").await;
  let note = t.note(&page, "Revenue grew 12%.", RelationshipToParent::Child).await;
  let a = work(&mut t, &page, RelationshipToParent::Child, asks("Ask.", vec![WorkInput::Parent])).await;
  let b = work(&mut t, &page, RelationshipToParent::Child, asks("Summarize.", vec![WorkInput::Parent])).await;
  answer(&mut t.db, &a, "Why?").await;
  answer(&mut t.db, &b, "Growth.").await;
  answer(&mut t.db, &a, "How?").await;
  assert!(!stale(&t.db, &a));
  assert!(!stale(&t.db, &b), "a's new answer doesn't count");

  edit(&mut t.db, &note, |item| item.title = Some("Revenue grew 15%.".to_owned())).await;
  assert!(stale(&t.db, &a));
  assert!(stale(&t.db, &b));
}

#[tokio::test]
async fn a_work_item_read_as_an_input_counts_with_its_answer() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let question = work(&mut t, &home, RelationshipToParent::Child, asks("Answer.", vec![])).await;
  let summary =
    work(&mut t, &home, RelationshipToParent::Child, asks("Summarize.", vec![WorkInput::Item(question.clone())])).await;
  answer(&mut t.db, &question, "the answer").await;
  answer(&mut t.db, &summary, "summary").await;
  assert!(!stale(&t.db, &summary));
  answer(&mut t.db, &question, "another answer").await;
  assert!(stale(&t.db, &summary));
  answer(&mut t.db, &summary, "summary").await;
  // A re-run that gives the same answer makes new items, with new ids, and changes nothing that reads it.
  answer(&mut t.db, &question, "another answer").await;
  assert!(!stale(&t.db, &summary));
}

#[tokio::test]
async fn a_deleted_input_makes_the_answer_stale() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let note = t.note(&home, "Revenue grew 12%.", RelationshipToParent::Child).await;
  let summary =
    work(&mut t, &home, RelationshipToParent::Child, asks("Summarize.", vec![WorkInput::Item(note.clone())])).await;
  answer(&mut t.db, &summary, "Growth.").await;
  t.db.item.remove(&note).await.unwrap();
  assert!(stale(&t.db, &summary));
}

#[tokio::test]
async fn a_run_recorded_before_stamps_is_stale_only_once_something_it_read_is_gone() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let note = t.note(&home, "Revenue grew 12%.", RelationshipToParent::Child).await;
  let mut fields = asks("Summarize.", vec![WorkInput::Item(note.clone())]);
  fields.run = Some(WorkRun {
    status: WorkStatus::Done,
    error: None,
    ran_at: Some(1),
    ran_with: Some(vec![WorkRead { id: note.clone(), stamp: None }]),
    recipe: None,
    model: None,
  });
  let summary = work(&mut t, &home, RelationshipToParent::Child, fields).await;
  edit(&mut t.db, &note, |item| item.title = Some("Revenue grew 15%.".to_owned())).await;
  assert!(!stale(&t.db, &summary));
  t.db.item.remove(&note).await.unwrap();
  assert!(stale(&t.db, &summary));

  // As such a run was stored.
  let old = serde_json::json!({ "status": "done", "ranWith": [{ "id": note, "lastModifiedDate": 3 }] });
  let run: WorkRun = serde_json::from_value(old).unwrap();
  assert_eq!(run.ran_with, Some(vec![WorkRead { id: note, stamp: None }]));
}

#[tokio::test]
async fn an_edit_sends_the_work_items_it_makes_stale_after_what_its_response_acknowledges() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let user_id = t.user_id.clone();
  let filing = t.note(&home, "Revenue grew 12%.", RelationshipToParent::Child).await;
  let cell = work(&mut t, &filing, RelationshipToParent::Attachment, asks("Ask.", vec![WorkInput::Attached])).await;
  answer(&mut t.db, &cell, "Why?").await;
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let session = Some(Session {
    id: new_uid(),
    user_id: user_id.clone(),
    expires: i64::MAX,
    issued_at: 0,
    username: "test".to_owned(),
    successor_id: None,
    predecessor_id: None,
  });
  let update = async |change: &dyn Fn(&mut Item)| -> (u64, u64) {
    let mut item = db.lock().await.item.get(&filing).unwrap().clone();
    change(&mut item);
    let json = Value::Object(item.to_api_json().unwrap()).to_string();
    let response = super::super::item_ops::handle_update_item(&db, &json, &session).await.unwrap().unwrap();
    let response: Value = serde_json::from_str(&response).unwrap();
    let acked = response["syncAck"]["containers"]
      .as_array()
      .unwrap()
      .iter()
      .find(|container| container["id"] == home.as_str())
      .unwrap()["version"]
      .as_u64()
      .unwrap();
    (acked, db.lock().await.container_sync.version_for_container(&user_id, &home))
  };

  let (acked, now) = update(&|item| item.spatial_position_gr = Some(Vector { x: GRID_SIZE, y: GRID_SIZE })).await;
  assert_eq!(acked, now, "a move leaves the work item as it was: nothing more to send");
  let (acked, now) = update(&|item| item.title = Some("Revenue grew 15%.".to_owned())).await;
  assert_eq!(now, acked + 1, "the work item, now stale, is sent after what was acknowledged");
  let (acked, now) = update(&|item| item.title = Some("Revenue grew 16%.".to_owned())).await;
  assert_eq!(acked, now, "already stale");
}

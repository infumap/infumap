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

//! Column inputs following their cells, as the client's Insert column and Delete column ask for it.

use infusdk::item::work::WorkFields;
use infusdk::item::{Item, RelationshipToParent, TableColumn, TableFlags};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use serde_json::json;

use super::super::scope::test_db::TestDb;
use super::stale_tests::answer;
use super::*;
use crate::util::ordering::new_ordering_within;

async fn work(t: &mut TestDb, parent_id: &Uid, relationship: RelationshipToParent, fields: WorkFields) -> Uid {
  let item = Item::new_work(parent_id, vec![], Vector { x: 0, y: 0 }, 6 * GRID_SIZE, relationship, fields);
  t.add(item).await
}

fn reads(inputs: Vec<WorkInput>) -> WorkFields {
  WorkFields { instruction: Some("Ask.".to_owned()), inputs: Some(inputs), ..WorkFields::default() }
}

fn inputs(db: &Db, id: &Uid) -> Vec<WorkInput> {
  db.item.get(id).unwrap().work.as_ref().unwrap().inputs.clone().unwrap()
}

fn stale(db: &Db, id: &Uid) -> bool {
  is_stale(db, db.item.get(id).unwrap())
}

fn session(user_id: &Uid) -> Option<Session> {
  Some(Session {
    id: infusdk::util::uid::new_uid(),
    user_id: user_id.clone(),
    expires: i64::MAX,
    issued_at: 0,
    username: "test".to_owned(),
    successor_id: None,
    predecessor_id: None,
  })
}

/// As the client's column menu moves cells: a placeholder in each row at attachment `slot`, or each row's attachment
/// `slot` deleted.
async fn insert_cells(db: &mut Db, rows: &[Uid], slot: usize) {
  for row in rows {
    let mut cells =
      db.item.get_attachments(row).unwrap().into_iter().map(|cell| cell.ordering.clone()).collect::<Vec<_>>();
    cells.sort();
    let before = if slot == 0 { None } else { cells.get(slot - 1) };
    let ordering = new_ordering_within(before, cells.get(slot));
    let mut placeholder = Item::new_placeholder(row, ordering);
    placeholder.owner_id = db.item.get(row).unwrap().owner_id.clone();
    db.item.add(placeholder).await.unwrap();
  }
}

async fn delete_cells(db: &mut Db, rows: &[Uid], slot: usize) {
  for row in rows {
    let mut cells = db
      .item
      .get_attachments(row)
      .unwrap()
      .into_iter()
      .map(|cell| (cell.ordering.clone(), cell.id.clone()))
      .collect::<Vec<_>>();
    cells.sort();
    db.item.remove(&cells[slot].1).await.unwrap();
  }
}

async fn remap(db: &Arc<tokio::sync::Mutex<Db>>, user_id: &Uid, request: serde_json::Value) -> String {
  handle_remap_column_inputs(db, &request.to_string(), &session(user_id)).await.unwrap().unwrap()
}

/// Filing | Notes | Questions, with two rows, read by a work item of its own and by a recipe's instance.
#[tokio::test]
async fn work_items_reading_a_column_follow_its_cells_and_stay_up_to_date() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let columns = ["Filing", "Notes", "Questions"].iter().map(|name| TableColumn {
    width_gr: 240,
    name: (*name).to_owned(),
    field: None,
    align: None,
  });
  let table = Item::new_table(
    &home,
    vec![],
    Vector { x: 0, y: 0 },
    12 * GRID_SIZE,
    8 * GRID_SIZE,
    RelationshipToParent::Child,
    "Filings",
    TableFlags::None,
    columns.collect(),
    3,
    "",
  );
  let table = t.add(table).await;
  let mut rows = Vec::new();
  for name in ["A", "B"] {
    let row = t.note(&table, name, RelationshipToParent::Child).await;
    t.note(&row, &format!("Notes on {name}"), RelationshipToParent::Attachment).await;
    t.note(&row, &format!("Questions on {name}"), RelationshipToParent::Attachment).await;
    rows.push(row);
  }
  let column = |index| WorkInput::Column { table_id: table.clone(), index };
  let reader = work(&mut t, &home, RelationshipToParent::Child, reads(vec![column(2)])).await;
  let recipe =
    work(&mut t, &table, RelationshipToParent::Attachment, WorkFields { recipe: true, ..reads(vec![column(2)]) }).await;
  let instance = work(
    &mut t,
    &home,
    RelationshipToParent::Child,
    WorkFields { archetype_id: Some(recipe.clone()), ..WorkFields::default() },
  )
  .await;
  answer(&mut t.db, &reader, "Read.").await;
  answer(&mut t.db, &instance, "Read.").await;
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let _dir = t.dir;

  // A column inserted before Notes: Questions is column 3 now, the same cells, so nothing is out of date.
  insert_cells(&mut *db.lock().await, &rows, 0).await;
  let response = remap(&db, &user_id, json!({"tableId": table, "inserted": 1})).await;
  assert!(response.starts_with(r#"{"count":3"#), "the reader, the recipe and its instance: {response}");
  {
    let db = db.lock().await;
    assert_eq!(inputs(&db, &reader), vec![column(3)]);
    assert_eq!(inputs(&db, &recipe), vec![column(3)]);
    assert!(!stale(&db, &reader) && !stale(&db, &instance));
  }

  // That column deleted again: Questions is back at 2.
  delete_cells(&mut *db.lock().await, &rows, 0).await;
  remap(&db, &user_id, json!({"tableId": table, "deleted": 1, "deletedName": "col 1"})).await;
  {
    let db = db.lock().await;
    assert_eq!(inputs(&db, &reader), vec![column(2)]);
    assert!(!stale(&db, &reader) && !stale(&db, &instance));
  }

  // Questions itself deleted: what reads it says so, reads nothing, and is out of date; a run fails naming the column.
  delete_cells(&mut *db.lock().await, &rows, 1).await;
  remap(&db, &user_id, json!({"tableId": table, "deleted": 2, "deletedName": "Questions"})).await;
  let db = db.lock().await;
  let deleted = WorkInput::DeletedColumn { table_id: table.clone(), index: 2, name: "Questions".to_owned() };
  assert_eq!(inputs(&db, &reader), vec![deleted.clone()]);
  assert_eq!(inputs(&db, &recipe), vec![deleted.clone()]);
  assert!(stale(&db, &reader) && stale(&db, &instance));
  let access = Access { user_id: &user_id, scope: None, granted: None };
  let resolved = resolve_references(&db, &access, db.item.get(&reader).unwrap(), &[deleted]);
  assert_eq!(
    resolved[0].error.as_deref(),
    Some("Column 2, \"Questions\", of the table was deleted. Choose another column, or remove this input.")
  );
}

#[tokio::test]
async fn a_remap_names_one_change_to_a_table_of_the_user() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let page = t.page(&home, "Not a table, but read as one").await;
  let reader = work(
    &mut t,
    &home,
    RelationshipToParent::Child,
    reads(vec![WorkInput::Column { table_id: page.clone(), index: 1 }]),
  )
  .await;
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let _dir = t.dir;
  let refused = |request: serde_json::Value| {
    let db = db.clone();
    let user_id = user_id.clone();
    async move {
      handle_remap_column_inputs(&db, &request.to_string(), &session(&user_id)).await.unwrap_err().message().to_owned()
    }
  };
  assert!(
    refused(json!({"tableId": page, "inserted": 1, "deleted": 2})).await.contains("Give 'inserted' or 'deleted'")
  );
  assert!(refused(json!({"tableId": page, "deleted": 0})).await.contains("1 or more"));
  assert!(refused(json!({"tableId": reader, "inserted": 1})).await.contains("was not found"));
  // Without a deleted name given, the table's own heading is used, unnamed here.
  remap(&db, &user_id, json!({"tableId": page, "deleted": 1})).await;
  assert_eq!(
    inputs(&*db.lock().await, &reader),
    vec![WorkInput::DeletedColumn { table_id: page, index: 1, name: String::new() }]
  );
}

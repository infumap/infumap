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

use infusdk::item::work::{WorkAnswerType, WorkFields, WorkRun, WorkStatus};
use infusdk::item::{Item, ItemType, RelationshipToParent};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use serde_json::json;

use super::super::scope::test_db::TestDb;
use super::detach::detach;
use super::test_answers::{give_answer, give_note};
use super::*;

fn ran(status: WorkStatus) -> WorkFields {
  WorkFields {
    instruction: Some("Ask.".to_owned()),
    run: Some(WorkRun { status, error: None, ran_at: Some(1), ran_with: None, recipe: None, model: None }),
    ..WorkFields::default()
  }
}

fn bullets(entries: &[&str]) -> serde_json::Value {
  json!({ "notes": entries.iter().map(|text| json!({ "text": text, "style": "bullet" })).collect::<Vec<_>>() })
}

async fn work(t: &mut TestDb, parent_id: &Uid, relationship: RelationshipToParent, fields: WorkFields) -> Uid {
  let item = Item::new_work(
    parent_id,
    vec![],
    Vector { x: 3 * GRID_SIZE, y: 4 * GRID_SIZE },
    7 * GRID_SIZE,
    relationship,
    fields,
  );
  t.add(item).await
}

/// The children of a container in order, as their titles.
fn titles(db: &Db, parent_id: &Uid) -> Vec<String> {
  let mut children = db.item.get_children(parent_id).unwrap();
  children.sort_by(|a, b| a.ordering.cmp(&b.ordering));
  children.iter().map(|child| child.title.clone().unwrap_or_default()).collect()
}

#[tokio::test]
async fn a_note_answer_takes_the_work_items_id_and_place_and_links_to_it_follow() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let id = work(&mut t, &home, RelationshipToParent::Child, ran(WorkStatus::Done)).await;
  let answer = give_note(&mut t.db, &id, "Revenue grew; margins fell.").await;
  let link =
    Item::new_link(&home, vec![], Vector { x: 0, y: 0 }, GRID_SIZE, GRID_SIZE, RelationshipToParent::Child, &answer);
  let link = t.add(link).await;
  let before = t.db.item.get(&id).unwrap().clone();
  // The database is moved out but the rest of `t`, its directory included, lives to the end of the test.
  let user_id = t.user_id.clone();
  let db = tokio::sync::Mutex::new(t.db);
  let mut db = db.lock().await;

  let response = detach(&mut db, &user_id, &id).await.unwrap();
  assert_eq!(response["item"]["itemType"], "note");
  assert_eq!(response["children"], json!([]));
  let note = db.item.get(&id).unwrap();
  assert_eq!(note.item_type, ItemType::Note);
  assert_eq!(note.title.as_deref(), Some("Revenue grew; margins fell."));
  assert!(note.work.is_none());
  assert_eq!(note.spatial_position_gr, before.spatial_position_gr);
  assert_eq!(note.spatial_width_gr, before.spatial_width_gr);
  assert_eq!(note.ordering, before.ordering);
  assert!(note.last_modified_date > before.last_modified_date);
  assert!(db.item.get(&answer).is_err());
  assert_eq!(db.item.get(&link).unwrap().link_to.as_ref(), Some(&id));
}

#[tokio::test]
async fn a_composite_answer_becomes_a_composite_on_a_page_and_in_a_table_cell() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let on_page = work(&mut t, &home, RelationshipToParent::Child, ran(WorkStatus::Done)).await;
  give_answer(&mut t.db, &on_page, WorkAnswerType::Composite, bullets(&["One?", "Two?"])).await;
  let row = t.note(&home, "Filing", RelationshipToParent::Child).await;
  // A failed re-run keeps the earlier answer, and that is what's kept.
  let in_cell = work(&mut t, &row, RelationshipToParent::Attachment, ran(WorkStatus::Failed)).await;
  give_answer(&mut t.db, &in_cell, WorkAnswerType::Composite, bullets(&["Kept?"])).await;
  let user_id = t.user_id.clone();
  let db = tokio::sync::Mutex::new(t.db);
  let mut db = db.lock().await;

  let response = detach(&mut db, &user_id, &on_page).await.unwrap();
  assert_eq!(response["children"].as_array().unwrap().len(), 2);
  assert_eq!(db.item.get(&on_page).unwrap().item_type, ItemType::Composite);
  assert_eq!(titles(&db, &on_page), vec!["One?", "Two?"]);

  detach(&mut db, &user_id, &in_cell).await.unwrap();
  let cell = db.item.get(&in_cell).unwrap();
  assert_eq!(
    (cell.item_type, cell.relationship_to_parent.clone()),
    (ItemType::Composite, RelationshipToParent::Attachment)
  );
  assert_eq!(titles(&db, &in_cell), vec!["Kept?"]);
}

#[tokio::test]
async fn a_table_answer_becomes_a_table_with_its_rows_and_cells() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let id = work(&mut t, &home, RelationshipToParent::Child, ran(WorkStatus::Done)).await;
  let rows = json!({ "columns": ["Veg", "Colour"], "rows": [["Carrot", "orange"], ["Leek", "green"]] });
  give_answer(&mut t.db, &id, WorkAnswerType::Table, rows).await;
  let user_id = t.user_id.clone();
  let db = tokio::sync::Mutex::new(t.db);
  let mut db = db.lock().await;

  detach(&mut db, &user_id, &id).await.unwrap();
  let table = db.item.get(&id).unwrap();
  assert_eq!(table.item_type, ItemType::Table);
  assert_eq!(
    table.table_columns.as_ref().unwrap().iter().map(|column| column.name.as_str()).collect::<Vec<_>>(),
    ["Veg", "Colour"]
  );
  assert_eq!(titles(&db, &id), vec!["Carrot", "Leek"]);
  let carrot =
    db.item.get_children(&id).unwrap().into_iter().find(|row| row.title.as_deref() == Some("Carrot")).unwrap();
  let cells = db.item.get_attachments(&carrot.id).unwrap();
  assert_eq!(cells.iter().map(|cell| cell.title.clone().unwrap_or_default()).collect::<Vec<_>>(), ["orange"]);
}

#[tokio::test]
async fn a_composite_answer_inside_a_composite_becomes_notes_in_its_place() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let composite =
    t.add(Item::new_composite(&home, vec![], Vector { x: 0, y: 0 }, 8 * GRID_SIZE, RelationshipToParent::Child)).await;
  t.note(&composite, "Before", RelationshipToParent::Child).await;
  let id = work(&mut t, &composite, RelationshipToParent::Child, ran(WorkStatus::Done)).await;
  let answer = give_answer(&mut t.db, &id, WorkAnswerType::Composite, bullets(&["A", "B", "C"])).await;
  t.note(&composite, "After", RelationshipToParent::Child).await;
  let user_id = t.user_id.clone();
  let db = tokio::sync::Mutex::new(t.db);
  let mut db = db.lock().await;

  let response = detach(&mut db, &user_id, &id).await.unwrap();
  assert_eq!(response["siblings"].as_array().unwrap().len(), 2);
  assert_eq!(titles(&db, &composite), vec!["Before", "A", "B", "C", "After"]);
  assert_eq!(db.item.get(&id).unwrap().title.as_deref(), Some("A"));
  assert!(db.item.get(&answer).is_err());
}

#[tokio::test]
async fn nothing_is_detached_without_an_answer_while_running_or_while_inherited_from() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let unrun = work(&mut t, &home, RelationshipToParent::Child, WorkFields::default()).await;
  let irrelevant = work(&mut t, &home, RelationshipToParent::Child, ran(WorkStatus::Irrelevant)).await;
  let running = work(&mut t, &home, RelationshipToParent::Child, ran(WorkStatus::Running)).await;
  give_note(&mut t.db, &running, "Old").await;
  let archetype = work(&mut t, &home, RelationshipToParent::Child, ran(WorkStatus::Done)).await;
  give_note(&mut t.db, &archetype, "Q").await;
  let inheriting = WorkFields { archetype_id: Some(archetype.clone()), ..WorkFields::default() };
  work(&mut t, &home, RelationshipToParent::Child, inheriting).await;
  let note = t.note(&home, "Not a work item", RelationshipToParent::Child).await;
  let user_id = t.user_id.clone();
  let db = tokio::sync::Mutex::new(t.db);
  let mut db = db.lock().await;

  let refusal = async |db: &mut tokio::sync::MutexGuard<'_, Db>, id: &Uid| {
    detach(db, &user_id, id).await.unwrap()["refused"].as_str().unwrap().to_owned()
  };
  assert!(refusal(&mut db, &unrun).await.contains("no answer"));
  assert!(refusal(&mut db, &irrelevant).await.contains("no answer"));
  assert!(refusal(&mut db, &running).await.contains("running"));
  assert!(refusal(&mut db, &archetype).await.contains("1 work item inherits"));
  assert!(detach(&mut db, &user_id, &note).await.unwrap_err().message().contains("not found"));
  for id in [&unrun, &irrelevant, &running, &archetype] {
    assert_eq!(db.item.get(id).unwrap().item_type, ItemType::Work);
  }
}

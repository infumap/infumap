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

use infusdk::item::work::WorkFields;
use infusdk::item::{Item, ItemType, RelationshipToParent, TableColumn, TableFlags};
use infusdk::util::geometry::{GRID_SIZE, Vector};

use super::super::scope::test_db::TestDb;
use super::fill::{FillResponse, fill};
use super::*;

async fn work(t: &mut TestDb, parent_id: &Uid, relationship: RelationshipToParent, fields: WorkFields) -> Uid {
  let item = Item::new_work(parent_id, vec![], Vector { x: 0, y: 0 }, 6 * GRID_SIZE, relationship, fields);
  t.add(item).await
}

fn asks(text: &str) -> WorkFields {
  WorkFields { instruction: Some(text.to_owned()), ..WorkFields::default() }
}

fn inherits(archetype_id: &Uid) -> WorkFields {
  WorkFields { archetype_id: Some(archetype_id.clone()), ..WorkFields::default() }
}

async fn placeholder(t: &mut TestDb, row: &Uid) -> Uid {
  t.add(Item::new_placeholder(row, vec![])).await
}

async fn table(t: &mut TestDb) -> Uid {
  let home = t.home_id.clone();
  let columns = ["Filing", "Questions", "Answer"]
    .iter()
    .map(|name| TableColumn { width_gr: 240, name: (*name).to_owned(), align: None })
    .collect();
  let item = Item::new_table(
    &home,
    vec![],
    Vector { x: 0, y: 0 },
    12 * GRID_SIZE,
    8 * GRID_SIZE,
    RelationshipToParent::Child,
    "Filings",
    TableFlags::None,
    columns,
    3,
    "",
  );
  t.add(item).await
}

/// A row's attachments in order, as (type, archetype, own instruction).
fn cells(db: &Db, row: &Uid) -> Vec<(ItemType, Option<Uid>, Option<String>)> {
  let mut attachments = db.item.get_attachments(row).unwrap();
  attachments.sort_by(|a, b| a.ordering.cmp(&b.ordering));
  attachments
    .iter()
    .map(|item| {
      let work = item.work.as_ref();
      (item.item_type, work.and_then(|work| work.archetype_id.clone()), work.and_then(|work| work.instruction.clone()))
    })
    .collect()
}

fn asking(text: &str) -> (ItemType, Option<Uid>, Option<String>) {
  (ItemType::Work, None, Some(text.to_owned()))
}

async fn run(
  t: TestDb,
  source: &Uid,
  container: Option<&Uid>,
) -> (Arc<tokio::sync::Mutex<Db>>, InfuResult<FillResponse>) {
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let result = {
    let mut guard = db.lock().await;
    fill(&mut guard, &user_id, source, container).await
  };
  (db, result)
}

#[tokio::test]
async fn a_cell_fills_the_empty_cells_of_its_column() {
  let mut t = TestDb::new().await;
  let table = table(&mut t).await;
  let has_source = t.note(&table, "Filing A", RelationshipToParent::Child).await;
  let empty = t.note(&table, "Filing B", RelationshipToParent::Child).await;
  let with_placeholder = t.note(&table, "Filing C", RelationshipToParent::Child).await;
  let occupied = t.note(&table, "Filing D", RelationshipToParent::Child).await;
  let source = work(&mut t, &has_source, RelationshipToParent::Attachment, asks("Ask.")).await;
  let replaced = placeholder(&mut t, &with_placeholder).await;
  t.note(&occupied, "Already answered", RelationshipToParent::Attachment).await;

  let (db, result) = run(t, &source, None).await;
  // The source's own cell isn't counted as skipped: it is where the fill comes from.
  assert_eq!(result.unwrap(), FillResponse { count: 2, skipped: 1 });
  let db = db.lock().await;
  // Only a recipe can be inherited from: a source with its own recipe gives copies of it, and stays as it was.
  assert_eq!(cells(&db, &empty), vec![asking("Ask.")]);
  assert_eq!(cells(&db, &with_placeholder), vec![asking("Ask.")]);
  assert!(db.item.get(&replaced).is_err());
  assert_eq!(cells(&db, &occupied), vec![(ItemType::Note, None, None)]);
  assert_eq!(cells(&db, &has_source), vec![asking("Ask.")]);
  assert!(!db.item.get(&source).unwrap().work.as_ref().unwrap().recipe);
}

#[tokio::test]
async fn a_later_column_gets_placeholders_before_it_and_inherits_from_the_source_archetype() {
  let mut t = TestDb::new().await;
  let table = table(&mut t).await;
  let home = t.home_id.clone();
  let archetype = work(&mut t, &home, RelationshipToParent::Child, WorkFields { recipe: true, ..asks("Ask.") }).await;
  let has_source = t.note(&table, "Filing A", RelationshipToParent::Child).await;
  let empty = t.note(&table, "Filing B", RelationshipToParent::Child).await;
  placeholder(&mut t, &has_source).await;
  // What the source sets itself is particular to its cell, and isn't copied.
  let source = work(
    &mut t,
    &has_source,
    RelationshipToParent::Attachment,
    WorkFields { instruction: Some("Own.".to_owned()), ..inherits(&archetype) },
  )
  .await;

  let (db, result) = run(t, &source, None).await;
  assert_eq!(result.unwrap(), FillResponse { count: 1, skipped: 0 });
  let db = db.lock().await;
  assert_eq!(cells(&db, &empty), vec![(ItemType::Placeholder, None, None), (ItemType::Work, Some(archetype), None)]);
}

#[tokio::test]
async fn an_attached_work_item_fills_every_item_in_its_container_once() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let filings = t.page(&home, "Filings").await;
  let first = t.note(&filings, "Filing A", RelationshipToParent::Child).await;
  let second = t.note(&filings, "Filing B", RelationshipToParent::Child).await;
  let third = t.note(&filings, "Filing C", RelationshipToParent::Child).await;
  t.note(&second, "A comment", RelationshipToParent::Attachment).await;
  let loose = work(&mut t, &filings, RelationshipToParent::Child, asks("Unrelated.")).await;
  t.link(&filings, &first).await;
  let source = work(&mut t, &first, RelationshipToParent::Attachment, asks("Ask.")).await;
  work(&mut t, &third, RelationshipToParent::Attachment, asks("Ask.")).await;

  let (db, result) = run(t, &source, None).await;
  // The first has the source, which isn't counted, and the third a copy already; the work item and the link get none.
  assert_eq!(result.unwrap(), FillResponse { count: 1, skipped: 1 });
  {
    let db = db.lock().await;
    assert_eq!(cells(&db, &second), vec![(ItemType::Note, None, None), asking("Ask.")]);
    assert!(db.item.get_attachments(&loose).unwrap().is_empty());
  }
  // A second fill finds everything filled.
  let user_id = db.lock().await.item.get(&source).unwrap().owner_id.clone();
  let again = fill(&mut db.lock().await, &user_id, &source, None).await.unwrap();
  assert_eq!(again, FillResponse { count: 0, skipped: 2 });
}

#[tokio::test]
async fn a_named_container_is_filled_from_a_work_item_anywhere_but_a_table_needs_a_cell() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let filings = t.page(&home, "Filings").await;
  let filing = t.note(&filings, "Filing A", RelationshipToParent::Child).await;
  let table = table(&mut t).await;
  t.note(&table, "Row", RelationshipToParent::Child).await;
  let source = work(&mut t, &home, RelationshipToParent::Child, asks("Ask.")).await;
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let mut guard = db.lock().await;

  let error = fill(&mut guard, &user_id, &source, None).await.unwrap_err();
  assert!(error.message().contains("Attach the work item"));
  let error = fill(&mut guard, &user_id, &source, Some(&table)).await.unwrap_err();
  assert!(error.message().contains("put the work item in a cell"));
  assert_eq!(fill(&mut guard, &user_id, &source, Some(&filings)).await.unwrap(), FillResponse { count: 1, skipped: 0 });
  assert_eq!(cells(&guard, &filing), vec![asking("Ask.")]);
  let error = fill(&mut guard, &user_id, &filing, None).await.unwrap_err();
  assert!(error.message().contains("not found"));

  let recipe = Item::new_work(
    &table,
    vec![],
    Vector { x: 0, y: 0 },
    GRID_SIZE,
    RelationshipToParent::Attachment,
    WorkFields { recipe: true, ..asks("Ask.") },
  );
  let recipe = Item { owner_id: user_id.clone(), ..recipe };
  let recipe_id = recipe.id.clone();
  guard.item.add(recipe).await.unwrap();
  let error = fill(&mut guard, &user_id, &recipe_id, None).await.unwrap_err();
  assert!(error.message().contains("is a recipe"), "{}", error.message());
}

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

use super::super::scope::test_db::{TempDir, TestDb};
use serde_json::json;

use super::fill::{ApplyTo, Made, fill_like, handle_apply_recipe, handle_fill_like, make_instances, preview_apply};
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
fn recipe_fields(text: &str) -> WorkFields {
  WorkFields { recipe: true, ..asks(text) }
}

fn using(recipe: &Uid) -> (ItemType, Option<Uid>, Option<String>) {
  (ItemType::Work, Some(recipe.clone()), None)
}

/// The database behind a lock, as the commands hold it, the user, and its directory, removed when dropped.
fn locked(t: TestDb) -> (Arc<tokio::sync::Mutex<Db>>, Uid, TempDir) {
  let user_id = t.user_id.clone();
  (Arc::new(tokio::sync::Mutex::new(t.db)), user_id, t.dir)
}

async fn fill_from(t: TestDb, source: &Uid) -> (Arc<tokio::sync::Mutex<Db>>, InfuResult<Made>, TempDir) {
  let (db, user_id, dir) = locked(t);
  let result = fill_like(&mut db.lock().await, &user_id, source, None).await;
  (db, result, dir)
}

fn counts(made: InfuResult<Made>) -> (usize, usize) {
  let made = made.unwrap_or_else(|e| panic!("{}", e.message()));
  (made.ids.len(), made.skipped)
}

#[tokio::test]
async fn a_cell_fills_like_itself_into_the_empty_cells_of_its_column() {
  let mut t = TestDb::new().await;
  let table = table(&mut t).await;
  let has_source = t.note(&table, "Filing A", RelationshipToParent::Child).await;
  let empty = t.note(&table, "Filing B", RelationshipToParent::Child).await;
  let with_comment = t.note(&table, "Filing C", RelationshipToParent::Child).await;
  let occupied = t.note(&table, "Filing D", RelationshipToParent::Child).await;
  let source = work(&mut t, &has_source, RelationshipToParent::Attachment, asks("Ask.")).await;
  t.set_field(&source, "Questions").await;
  let comment = t.note(&with_comment, "Comment", RelationshipToParent::Attachment).await;
  let existing = t.note(&occupied, "Already answered", RelationshipToParent::Attachment).await;
  t.set_field(&existing, "questions").await;

  let (db, result, _dir) = fill_from(t, &source).await;
  // The source's own cell isn't counted as skipped: it is where the fill comes from.
  assert_eq!(counts(result), (2, 1));
  let db = db.lock().await;
  // The source is never made an archetype: its copies get what it sets, and it stays as it was.
  assert_eq!(cells(&db, &empty), vec![asking("Ask.")]);
  assert_eq!(cells(&db, &with_comment), vec![(ItemType::Note, None, None), asking("Ask.")]);
  assert!(db.item.get(&comment).is_ok());
  assert_eq!(db.item.get_attachments(&empty).unwrap()[0].field.as_deref(), Some("Questions"));
  assert_eq!(cells(&db, &occupied), vec![(ItemType::Note, None, None)]);
  assert_eq!(cells(&db, &has_source), vec![asking("Ask.")]);
  assert!(!db.item.get(&source).unwrap().work.as_ref().unwrap().recipe);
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
  t.set_field(&source, "Questions").await;
  let existing = work(&mut t, &third, RelationshipToParent::Attachment, asks("Ask.")).await;
  t.set_field(&existing, "Questions").await;

  let (db, result, _dir) = fill_from(t, &source).await;
  // The first has the source, which isn't counted, and the third a copy already; the work item and the link get none.
  assert_eq!(counts(result), (1, 1));
  {
    let db = db.lock().await;
    assert_eq!(cells(&db, &second), vec![(ItemType::Note, None, None), asking("Ask.")]);
    assert!(db.item.get_attachments(&loose).unwrap().is_empty());
  }
  // A second fill finds everything filled.
  let user_id = db.lock().await.item.get(&source).unwrap().owner_id.clone();
  assert_eq!(counts(fill_like(&mut db.lock().await, &user_id, &source, None).await), (0, 2));
}

#[tokio::test]
async fn a_page_laid_out_as_a_table_fills_a_column_too() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let page = t.page(&home, "Filings").await;
  {
    let mut item = t.db.item.get(&page).unwrap().clone();
    item.arrange_algorithm = Some(infusdk::item::ArrangeAlgorithm::Table);
    item.table_columns = Some(
      ["Filing", "Notes", "Questions"]
        .iter()
        .map(|name| TableColumn { width_gr: 240, name: (*name).to_owned(), align: None })
        .collect(),
    );
    t.db.item.update(&item).await.unwrap();
  }
  let has_source = t.note(&page, "Filing A", RelationshipToParent::Child).await;
  let other = t.note(&page, "Filing B", RelationshipToParent::Child).await;
  let source = work(&mut t, &has_source, RelationshipToParent::Attachment, asks("Ask.")).await;

  t.set_field(&source, "Questions").await;
  let (db, result, _dir) = fill_from(t, &source).await;
  assert_eq!(counts(result), (1, 0));
  let db = db.lock().await;
  assert_eq!(cells(&db, &other), vec![asking("Ask.")]);
  assert_eq!(db.item.get_attachments(&other).unwrap()[0].field.as_deref(), Some("Questions"));
}

#[tokio::test]
async fn fill_needs_a_placed_work_item_and_not_a_recipe() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let table = table(&mut t).await;
  let filing = t.note(&table, "Row", RelationshipToParent::Child).await;
  let source = work(&mut t, &home, RelationshipToParent::Child, asks("Ask.")).await;
  let recipe = work(&mut t, &table, RelationshipToParent::Attachment, recipe_fields("Ask.")).await;
  let (db, user_id, _dir) = locked(t);
  let mut guard = db.lock().await;

  let error = fill_like(&mut guard, &user_id, &source, None).await.unwrap_err();
  assert!(error.message().contains("Attach the work item"), "{}", error.message());
  let error = fill_like(&mut guard, &user_id, &filing, None).await.unwrap_err();
  assert!(error.message().contains("not found"), "{}", error.message());
  let error = fill_like(&mut guard, &user_id, &recipe, None).await.unwrap_err();
  assert!(error.message().contains("is a recipe"), "{}", error.message());
}

struct Applied {
  table: Uid,
  recipe: Uid,
  rows: Vec<Uid>,
}

async fn recipe_on_a_table(t: &mut TestDb) -> Applied {
  let table = table(t).await;
  let recipe = work(
    t,
    &table,
    RelationshipToParent::Attachment,
    WorkFields { inputs: Some(vec![infusdk::item::work::WorkInput::Attached]), ..recipe_fields("Ask.") },
  )
  .await;
  let mut rows = Vec::new();
  for name in ["Empty", "Inline", "Result", "Note", "Short"] {
    rows.push(t.note(&table, name, RelationshipToParent::Child).await);
  }
  for row in &rows[1..4] {
    t.note(row, "Filing", RelationshipToParent::Attachment).await;
  }
  for (row, text) in [(&rows[2], "A detached answer"), (&rows[3], "Something else")] {
    let answer = t.note(row, text, RelationshipToParent::Attachment).await;
    t.set_field(&answer, "Answer").await;
  }
  Applied { table, recipe, rows }
}

#[tokio::test]
async fn a_recipe_fills_only_rows_missing_the_named_field() {
  let mut t = TestDb::new().await;
  let Applied { table, recipe, rows } = recipe_on_a_table(&mut t).await;
  let (db, user_id, _dir) = locked(t);
  let to = ApplyTo::ContainerField { container_id: table.clone(), field: "Answer".to_owned() };

  let preview = preview_apply(&*db.lock().await, &user_id, &recipe, &to).unwrap();
  assert_eq!((preview.added, preview.skipped, preview.field.as_str()), (3, 2, "Answer"));
  let made = make_instances(&mut db.lock().await, &user_id, &recipe, &to).await.unwrap();
  assert_eq!((made.ids.len(), made.skipped), (3, 2));

  let db = db.lock().await;
  let filing = (ItemType::Note, None, None);
  assert_eq!(cells(&db, &rows[0]), vec![using(&recipe)]);
  assert_eq!(cells(&db, &rows[1]), vec![filing.clone(), using(&recipe)]);
  assert_eq!(cells(&db, &rows[2]), vec![filing.clone(), filing.clone()]);
  assert_eq!(cells(&db, &rows[3]), vec![filing.clone(), filing.clone()]);
  assert_eq!(cells(&db, &rows[4]), vec![using(&recipe)]);
  for id in &made.ids {
    let instance = db.item.get(id).unwrap();
    assert_eq!(instance.field.as_deref(), Some("Answer"));
    assert!(instance.work.as_ref().unwrap().run.is_none());
  }

  // The recipe's own {"attached": true} is for the work items using it: each reads its row, and the recipe, attached
  // to the table, reads nothing and is never out of date.
  let access = Access { user_id: &user_id, scope: None, granted: None };
  let instance = db.item.get(&made.ids[0]).unwrap();
  let inputs = definition_item(&db, instance).unwrap().work.as_ref().unwrap().inputs.as_ref().unwrap();
  let resolved = resolve_references(&db, &access, instance, inputs);
  assert_eq!(resolved[0].items.iter().map(|item| item.id.clone()).collect::<Vec<_>>(), vec![rows[0].clone()]);
  assert!(!is_stale(&db, db.item.get(&recipe).unwrap()));
}

#[tokio::test]
async fn a_recipe_applied_to_rows_fills_only_their_cells() {
  let mut t = TestDb::new().await;
  let Applied { table, recipe, rows } = recipe_on_a_table(&mut t).await;
  let (db, user_id, _dir) = locked(t);
  let mut db = db.lock().await;

  let to = |rows: Vec<Uid>| ApplyTo::ItemsField { item_ids: rows, field: "Answer".to_owned() };
  let made = make_instances(&mut db, &user_id, &recipe, &to(vec![rows[1].clone(), rows[2].clone()])).await.unwrap();
  assert_eq!((made.ids.len(), made.skipped), (1, 1));
  assert_eq!(cells(&db, &rows[0]), vec![]);
  assert_eq!(cells(&db, &rows[1]).last(), Some(&using(&recipe)));

  let blank = ApplyTo::ContainerField { container_id: table, field: " ".to_owned() };
  let error = make_instances(&mut db, &user_id, &recipe, &blank).await.unwrap_err();
  assert!(error.message().contains("nonempty"));
  assert!(make_instances(&mut db, &user_id, &recipe, &to(vec![])).await.is_err());
  let error = make_instances(&mut db, &user_id, &rows[0], &to(vec![])).await.unwrap_err();
  assert!(error.message().contains("is not a recipe"), "{}", error.message());
}

#[tokio::test]
async fn a_recipe_applied_to_a_container_or_items_attaches_one_to_each_without_one() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let filings = t.page(&home, "Filings").await;
  let recipe = work(&mut t, &filings, RelationshipToParent::Attachment, recipe_fields("Ask.")).await;
  let standalone = work(&mut t, &home, RelationshipToParent::Child, asks("Ask.")).await;
  let first = t.note(&filings, "Filing A", RelationshipToParent::Child).await;
  let second = t.note(&filings, "Filing B", RelationshipToParent::Child).await;
  let third = t.note(&filings, "Filing C", RelationshipToParent::Child).await;
  let existing = work(&mut t, &third, RelationshipToParent::Attachment, inherits(&recipe)).await;
  t.set_field(&existing, "Summary").await;
  let items = |item_ids| ApplyTo::ItemsField { item_ids, field: "Summary".to_owned() };
  let loose = work(&mut t, &filings, RelationshipToParent::Child, inherits(&recipe)).await;
  t.link(&filings, &first).await;
  let (db, user_id, _dir) = locked(t);
  let mut db = db.lock().await;

  let made = make_instances(&mut db, &user_id, &recipe, &items(vec![second.clone(), second.clone()])).await.unwrap();
  assert_eq!((made.ids.len(), made.skipped), (1, 0));
  let made = make_instances(
    &mut db,
    &user_id,
    &recipe,
    &ApplyTo::ContainerField { container_id: filings, field: "Summary".to_owned() },
  )
  .await
  .unwrap();
  assert_eq!((made.ids.len(), made.skipped), (1, 2));
  assert_eq!(cells(&db, &first), vec![using(&recipe)]);
  assert_eq!(cells(&db, &second), vec![using(&recipe)]);
  assert!(db.item.get_attachments(&loose).unwrap().is_empty());

  let error = make_instances(&mut db, &user_id, &recipe, &items(vec![loose.clone()])).await.unwrap_err();
  assert!(error.message().contains("is a work item"), "{}", error.message());
  let error = make_instances(&mut db, &user_id, &standalone, &items(vec![first])).await.unwrap_err();
  assert!(error.message().contains("is not a recipe"), "{}", error.message());
}

/// The commands: making and queueing are separate, and nothing is queued unless asked.
#[tokio::test]
async fn the_commands_queue_nothing_unless_asked() {
  let mut t = TestDb::new().await;
  let Applied { table, recipe, rows } = recipe_on_a_table(&mut t).await;
  let session = Some(Session {
    id: infusdk::util::uid::new_uid(),
    user_id: t.user_id.clone(),
    expires: i64::MAX,
    issued_at: 0,
    username: "test".to_owned(),
    successor_id: None,
    predecessor_id: None,
  });
  let (db, _, _dir) = locked(t);

  let request = json!({"recipeId": recipe, "target": {"containerId": table, "field": "Answer"}}).to_string();
  let response = handle_apply_recipe(&db, &request, &session).await.unwrap().unwrap();
  let response: Value = serde_json::from_str(&response).unwrap();
  assert_eq!(response["count"], 3);
  assert_eq!(response["skipped"], 2);
  assert_eq!(response["queued"], 0);
  let source = db.lock().await.item.get_attachments(&rows[0]).unwrap().last().unwrap().id.clone();
  let response = handle_fill_like(&db, &json!({"id": source}).to_string(), &session).await.unwrap().unwrap();
  let response: Value = serde_json::from_str(&response).unwrap();
  assert_eq!(response["count"], 0);
  assert_eq!(response["skipped"], 4);
  assert_eq!(response["queued"], 0);
  // Asked to run with no runner, nothing is made.
  let request = json!({"recipeId": recipe, "target": {"containerId": table, "field": "New"}, "run": true}).to_string();
  let error = handle_apply_recipe(&db, &request, &session).await.unwrap_err();
  assert!(error.message().contains("runner"), "{}", error.message());
  let request = json!({"recipeId": recipe, "target": {"tableId": table}}).to_string();
  assert!(handle_apply_recipe(&db, &request, &session).await.is_err());
}

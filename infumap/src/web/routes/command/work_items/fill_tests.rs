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

async fn placeholder(t: &mut TestDb, row: &Uid) -> Uid {
  t.add(Item::new_placeholder(row, vec![])).await
}

async fn table(t: &mut TestDb) -> Uid {
  let home = t.home_id.clone();
  let columns = ["Filing", "Questions", "Answer"]
    .iter()
    .map(|name| TableColumn { width_gr: 240, name: (*name).to_owned(), field: None, align: None })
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
  let result = fill_like(&mut db.lock().await, &user_id, source).await;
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
  let with_placeholder = t.note(&table, "Filing C", RelationshipToParent::Child).await;
  let occupied = t.note(&table, "Filing D", RelationshipToParent::Child).await;
  let source = work(&mut t, &has_source, RelationshipToParent::Attachment, asks("Ask.")).await;
  let replaced = placeholder(&mut t, &with_placeholder).await;
  t.note(&occupied, "Already answered", RelationshipToParent::Attachment).await;

  let (db, result, _dir) = fill_from(t, &source).await;
  // The source's own cell isn't counted as skipped: it is where the fill comes from.
  assert_eq!(counts(result), (2, 1));
  let db = db.lock().await;
  // The source is never made an archetype: its copies get what it sets, and it stays as it was.
  assert_eq!(cells(&db, &empty), vec![asking("Ask.")]);
  assert_eq!(cells(&db, &with_placeholder), vec![asking("Ask.")]);
  assert!(db.item.get(&replaced).is_err());
  assert_eq!(cells(&db, &occupied), vec![(ItemType::Note, None, None)]);
  assert_eq!(cells(&db, &has_source), vec![asking("Ask.")]);
  assert!(!db.item.get(&source).unwrap().work.as_ref().unwrap().recipe);
}

#[tokio::test]
async fn copies_of_an_instance_use_its_recipe_with_its_overrides_past_placeholders() {
  let mut t = TestDb::new().await;
  let table = table(&mut t).await;
  let home = t.home_id.clone();
  let recipe = work(&mut t, &home, RelationshipToParent::Child, recipe_fields("Ask.")).await;
  let has_source = t.note(&table, "Filing A", RelationshipToParent::Child).await;
  let empty = t.note(&table, "Filing B", RelationshipToParent::Child).await;
  placeholder(&mut t, &has_source).await;
  let source = work(
    &mut t,
    &has_source,
    RelationshipToParent::Attachment,
    WorkFields { instruction: Some("Own.".to_owned()), ..inherits(&recipe) },
  )
  .await;

  let (db, result, _dir) = fill_from(t, &source).await;
  assert_eq!(counts(result), (1, 0));
  let db = db.lock().await;
  assert_eq!(
    cells(&db, &empty),
    vec![(ItemType::Placeholder, None, None), (ItemType::Work, Some(recipe), Some("Own.".to_owned()))]
  );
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
  assert_eq!(counts(fill_like(&mut db.lock().await, &user_id, &source).await), (0, 2));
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
        .map(|name| TableColumn { width_gr: 240, name: (*name).to_owned(), field: None, align: None })
        .collect(),
    );
    t.db.item.update(&item).await.unwrap();
  }
  let has_source = t.note(&page, "Filing A", RelationshipToParent::Child).await;
  let other = t.note(&page, "Filing B", RelationshipToParent::Child).await;
  placeholder(&mut t, &has_source).await;
  let source = work(&mut t, &has_source, RelationshipToParent::Attachment, asks("Ask.")).await;

  let (db, result, _dir) = fill_from(t, &source).await;
  assert_eq!(counts(result), (1, 0));
  // In the Questions column, not after the row's last attachment.
  assert_eq!(cells(&*db.lock().await, &other), vec![(ItemType::Placeholder, None, None), asking("Ask.")]);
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

  let error = fill_like(&mut guard, &user_id, &source).await.unwrap_err();
  assert!(error.message().contains("Attach the work item"), "{}", error.message());
  let error = fill_like(&mut guard, &user_id, &filing).await.unwrap_err();
  assert!(error.message().contains("not found"), "{}", error.message());
  let error = fill_like(&mut guard, &user_id, &recipe).await.unwrap_err();
  assert!(error.message().contains("is a recipe"), "{}", error.message());
}

/// A table with a recipe attached, and rows: one empty, one with a placeholder in Questions, one with a result there,
/// one with a note there, and one whose Questions cell is past its end.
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
  for name in ["Empty", "Placeholder", "Result", "Note", "Short"] {
    rows.push(t.note(&table, name, RelationshipToParent::Child).await);
  }
  for row in &rows[1..4] {
    t.note(row, "Filing", RelationshipToParent::Attachment).await;
  }
  placeholder(t, &rows[1]).await;
  t.note(&rows[2], "A detached answer", RelationshipToParent::Attachment).await;
  t.note(&rows[3], "Something else", RelationshipToParent::Attachment).await;
  Applied { table, recipe, rows }
}

#[tokio::test]
async fn a_recipe_applied_to_a_column_fills_its_empty_cells_and_extends_short_rows() {
  let mut t = TestDb::new().await;
  let Applied { table, recipe, rows } = recipe_on_a_table(&mut t).await;
  let (db, user_id, _dir) = locked(t);
  let to = ApplyTo::Column { table: table.clone(), column: 2, rows: None };

  let preview = preview_apply(&*db.lock().await, &user_id, &recipe, &to).unwrap();
  assert_eq!((preview.added, preview.skipped, preview.column.as_deref()), (3, 2, Some("Answer")));
  let made = make_instances(&mut db.lock().await, &user_id, &recipe, &to).await.unwrap();
  assert_eq!((made.ids.len(), made.skipped), (3, 2));

  let db = db.lock().await;
  let filing = (ItemType::Note, None, None);
  let gap = (ItemType::Placeholder, None, None);
  assert_eq!(cells(&db, &rows[0]), vec![gap.clone(), using(&recipe)]);
  assert_eq!(cells(&db, &rows[1]), vec![filing.clone(), using(&recipe)]);
  assert_eq!(cells(&db, &rows[2]), vec![filing.clone(), filing.clone()]);
  assert_eq!(cells(&db, &rows[3]), vec![filing.clone(), filing.clone()]);
  assert_eq!(cells(&db, &rows[4]), vec![gap, using(&recipe)]);
  // Made, not run: running is a separate step.
  assert!(made.ids.iter().all(|id| db.item.get(id).unwrap().work.as_ref().unwrap().run.is_none()));

  // The recipe's own {"attached": true} is for the work items using it: each reads its row, and the recipe, attached
  // to the table, reads nothing and is never out of date.
  let access = Access { user_id: &user_id, scope: None, granted: None };
  let instance = db.item.get(&made.ids[0]).unwrap();
  let inputs = effective_recipe(&db, instance).inputs.unwrap().value;
  let resolved = resolve_references(&db, &access, instance, &inputs);
  assert_eq!(resolved[0].items.iter().map(|item| item.id.clone()).collect::<Vec<_>>(), vec![rows[0].clone()]);
  assert!(!is_stale(&db, db.item.get(&recipe).unwrap()));
}

#[tokio::test]
async fn a_recipe_applied_to_rows_fills_only_their_cells() {
  let mut t = TestDb::new().await;
  let Applied { table, recipe, rows } = recipe_on_a_table(&mut t).await;
  let elsewhere = t.note(&t.home_id.clone(), "Not a row", RelationshipToParent::Child).await;
  let (db, user_id, _dir) = locked(t);
  let mut db = db.lock().await;

  let to = |rows: Vec<Uid>| ApplyTo::Column { table: table.clone(), column: 2, rows: Some(rows) };
  let made = make_instances(&mut db, &user_id, &recipe, &to(vec![rows[1].clone(), rows[2].clone()])).await.unwrap();
  assert_eq!((made.ids.len(), made.skipped), (1, 1));
  assert_eq!(cells(&db, &rows[0]), vec![]);
  assert_eq!(cells(&db, &rows[1]).last(), Some(&using(&recipe)));

  let error = make_instances(&mut db, &user_id, &recipe, &to(vec![elsewhere])).await.unwrap_err();
  assert!(error.message().ends_with("is not a row of the table."), "{}", error.message());
  for (column, says) in [(0, "the rows' own items"), (3, "There is no column 3")] {
    let to = ApplyTo::Column { table: table.clone(), column, rows: None };
    let error = make_instances(&mut db, &user_id, &recipe, &to).await.unwrap_err();
    assert!(error.message().contains(says), "{}", error.message());
  }
  let error = make_instances(&mut db, &user_id, &recipe, &ApplyTo::Container(table.clone())).await.unwrap_err();
  assert!(error.message().contains("apply to one of its columns"), "{}", error.message());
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
  // One using the recipe already, with an override: it still counts as one.
  work(
    &mut t,
    &third,
    RelationshipToParent::Attachment,
    WorkFields { instruction: Some("Own.".to_owned()), ..inherits(&recipe) },
  )
  .await;
  let loose = work(&mut t, &filings, RelationshipToParent::Child, inherits(&recipe)).await;
  t.link(&filings, &first).await;
  let (db, user_id, _dir) = locked(t);
  let mut db = db.lock().await;

  let made =
    make_instances(&mut db, &user_id, &recipe, &ApplyTo::Items(vec![second.clone(), second.clone()])).await.unwrap();
  assert_eq!((made.ids.len(), made.skipped), (1, 0));
  let made = make_instances(&mut db, &user_id, &recipe, &ApplyTo::Container(filings.clone())).await.unwrap();
  assert_eq!((made.ids.len(), made.skipped), (1, 2));
  assert_eq!(cells(&db, &first), vec![using(&recipe)]);
  assert_eq!(cells(&db, &second), vec![using(&recipe)]);
  assert!(db.item.get_attachments(&loose).unwrap().is_empty());

  let error = make_instances(&mut db, &user_id, &recipe, &ApplyTo::Items(vec![loose.clone()])).await.unwrap_err();
  assert!(error.message().contains("is a work item"), "{}", error.message());
  let error = make_instances(&mut db, &user_id, &standalone, &ApplyTo::Items(vec![first])).await.unwrap_err();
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

  let request = json!({"recipeId": recipe, "target": {"tableId": table, "column": 2}}).to_string();
  let response = handle_apply_recipe(&db, &request, &session).await.unwrap().unwrap();
  assert_eq!(response, r#"{"count":3,"skipped":2,"queued":0}"#);
  let source = db.lock().await.item.get_attachments(&rows[0]).unwrap().last().unwrap().id.clone();
  let response = handle_fill_like(&db, &json!({"id": source}).to_string(), &session).await.unwrap().unwrap();
  assert_eq!(response, r#"{"count":0,"skipped":4,"queued":0}"#);
  // Asked to run with no runner, nothing is made.
  let request = json!({"recipeId": recipe, "target": {"containerId": table}, "run": true}).to_string();
  let error = handle_apply_recipe(&db, &request, &session).await.unwrap_err();
  assert!(error.message().contains("runner"), "{}", error.message());
  let request = json!({"recipeId": recipe, "target": {"tableId": table}}).to_string();
  assert!(handle_apply_recipe(&db, &request, &session).await.is_err());
}

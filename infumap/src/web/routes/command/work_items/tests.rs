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
use infusdk::item::{Item, RelationshipToParent, TableColumn};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::uid::new_uid;

use super::super::scope::test_db::TestDb;
use super::inputs::InputItem;
use super::*;

async fn work(t: &mut TestDb, parent_id: &Uid, relationship: RelationshipToParent, fields: WorkFields) -> Uid {
  let item = Item::new_work(parent_id, vec![], Vector { x: 0, y: 0 }, 8 * GRID_SIZE, relationship, fields);
  t.add(item).await
}

fn inherit(archetype_id: &Uid) -> WorkFields {
  WorkFields { archetype_id: Some(archetype_id.clone()), ..WorkFields::default() }
}

fn instruction(text: &str) -> WorkFields {
  WorkFields { instruction: Some(text.to_owned()), ..WorkFields::default() }
}

/// `fields` as a recipe's: only a recipe may be inherited from.
fn recipe(fields: WorkFields) -> WorkFields {
  WorkFields { recipe: true, ..fields }
}

fn answered() -> WorkFields {
  WorkFields {
    run: Some(WorkRun {
      status: WorkStatus::Done,
      error: None,
      ran_at: Some(1),
      ran_with: None,
      recipe: None,
      model: None,
    }),
    ..WorkFields::default()
  }
}

#[tokio::test]
async fn missing_trashed_and_non_recipe_references_are_reported() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let trash = t.trash_id.clone();
  let trashed = work(&mut t, &trash, RelationshipToParent::Child, recipe(instruction("Gone."))).await;
  let note = t.note(&home, "Not a recipe", RelationshipToParent::Child).await;
  let plain = work(&mut t, &home, RelationshipToParent::Child, instruction("Plain.")).await;
  let mut item = t.db.item.get(&plain).unwrap().clone();
  for (id, reason) in [(new_uid(), "missing"), (trashed, "trash"), (note, "not a recipe"), (plain, "not a recipe")] {
    item.work = Some(inherit(&id));
    assert!(definition_item(&t.db, &item).unwrap_err().contains(reason));
  }
}

#[tokio::test]
async fn instances_cannot_override_settings_and_recipes_cannot_chain() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let base = work(&mut t, &home, RelationshipToParent::Child, recipe(instruction("Root."))).await;
  let id = work(&mut t, &home, RelationshipToParent::Child, inherit(&base)).await;
  let mut item = t.db.item.get(&id).unwrap().clone();
  validate_recipe_reference(&t.db, &item).unwrap();
  item.work.as_mut().unwrap().instruction = Some("Override".to_owned());
  assert!(validate_recipe_reference(&t.db, &item).unwrap_err().message().contains("cannot change"));
  item.work = Some(recipe(inherit(&base)));
  assert!(validate_recipe_reference(&t.db, &item).unwrap_err().message().contains("another recipe"));
}

#[tokio::test]
async fn instances_exclude_trashed_and_unrelated_work() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let trash = t.trash_id.clone();
  let base = work(&mut t, &home, RelationshipToParent::Child, recipe(instruction("Root."))).await;
  let sibling = work(&mut t, &home, RelationshipToParent::Child, inherit(&base)).await;
  work(&mut t, &trash, RelationshipToParent::Child, inherit(&base)).await;
  work(&mut t, &home, RelationshipToParent::Child, instruction("Plain.")).await;
  let found = instances(&t.db, t.db.item.get(&base).unwrap());
  assert_eq!(found.iter().map(|item| &item.id).collect::<Vec<_>>(), [&sibling]);
}

/// A page used as a table: rows of filings, a Questions column and an Answer column.
async fn table(t: &mut TestDb) -> Uid {
  let home = t.home_id.clone();
  let page = t.page(&home, "Filings").await;
  let mut item = t.db.item.get(&page).unwrap().clone();
  item.table_columns = Some(
    ["Filing", "Questions", "Answer"]
      .iter()
      .map(|name| TableColumn { width_gr: 240, name: (*name).to_owned(), align: None })
      .collect(),
  );
  t.db.item.update(&item).await.unwrap();
  page
}

fn ids(items: &[InputItem]) -> Vec<Uid> {
  items.iter().map(|item| item.id.clone()).collect()
}

#[tokio::test]
async fn references_resolve_relative_to_where_the_work_item_is() {
  let mut t = TestDb::new().await;
  let table = table(&mut t).await;
  let first = t.note(&table, "First filing", RelationshipToParent::Child).await;
  let second = t.note(&table, "Second filing", RelationshipToParent::Child).await;
  let in_cell = work(&mut t, &first, RelationshipToParent::Attachment, WorkFields::default()).await;
  t.set_field(&in_cell, "Answer").await;
  // Second row: a Questions cell, no Answer cell.
  let questions = t.note(&second, "Q for second", RelationshipToParent::Attachment).await;
  t.set_field(&questions, "Questions").await;
  let in_table = work(&mut t, &table, RelationshipToParent::Child, WorkFields::default()).await;

  let home = t.home_id.clone();
  let note = t.note(&home, "Not a container", RelationshipToParent::Child).await;
  let access = Access { user_id: &t.user_id, scope: None, granted: None };
  let cell = t.db.item.get(&in_cell).unwrap();
  let child = t.db.item.get(&in_table).unwrap();
  let resolve = |work_item, reference: WorkInput| resolve_references(&t.db, &access, work_item, &[reference]).remove(0);

  assert_eq!(ids(&resolve(cell, WorkInput::Attached).items), vec![first.clone()]);
  assert!(resolve(child, WorkInput::Attached).error.is_some());
  assert_eq!(ids(&resolve(child, WorkInput::Parent).items), vec![table.clone()]);
  assert!(resolve(cell, WorkInput::Parent).error.is_some());
  assert_eq!(ids(&resolve(cell, WorkInput::Item(second.clone())).items), vec![second.clone()]);
  assert!(resolve(cell, WorkInput::Item(new_uid())).error.is_some());

  // Children: each row, then its cells; the work item asking is left out, and so are placeholders.
  let children = resolve(cell, WorkInput::Children(table.clone())).items;
  assert_eq!(ids(&children), vec![first.clone(), second.clone(), questions.clone(), in_table.clone()]);
  assert_eq!(children[2].attached_to, Some(second.clone()));
  let field = |name: &str| WorkInput::ChildrenField { container_id: table.clone(), field: name.to_owned() };
  let values = resolve(child, field("Questions")).items;
  assert_eq!(ids(&values), [first.clone(), questions.clone()]);
  assert!(values[0].missing_field());
  assert_eq!(values[1].attached_to, Some(second.clone()));
  assert_eq!(values[1].field.as_ref().unwrap().name, "Questions");
  assert!(resolve(cell, field("Answer")).error.unwrap().contains("this work item"));

  let resolved = resolve_references(&t.db, &access, cell, &[WorkInput::Children(note)]);
  assert!(resolved[0].error.as_deref().unwrap().contains("not a page"));
}

#[tokio::test]
async fn an_item_named_twice_is_read_once() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let page = t.page(&home, "Sources").await;
  let note = t.note(&page, "Shared", RelationshipToParent::Child).await;
  let asking = work(&mut t, &home, RelationshipToParent::Child, WorkFields::default()).await;
  let access = Access { user_id: &t.user_id, scope: None, granted: None };
  let resolved = resolve_references(
    &t.db,
    &access,
    t.db.item.get(&asking).unwrap(),
    &[WorkInput::Item(note.clone()), WorkInput::Children(page)],
  );
  assert_eq!(ids(&resolved[0].items), vec![note]);
  assert!(resolved[1].items.is_empty());
}

#[tokio::test]
async fn input_text_reads_answers_and_leaves_out_what_has_none() {
  let mut t = TestDb::new().await;
  let table = table(&mut t).await;
  let filing = t.note(&table, "Revenue grew 12% in FY25.", RelationshipToParent::Child).await;
  let answered = work(&mut t, &filing, RelationshipToParent::Attachment, answered()).await;
  t.set_field(&answered, "Questions").await;
  let questions = serde_json::json!({ "notes": [
    { "text": "Why did revenue grow?", "style": "bullet" },
    { "text": "Is it repeatable?", "style": "bullet" },
  ] });
  super::test_answers::give_answer(&mut t.db, &answered, WorkAnswerType::Composite, questions).await;
  let unrun = work(&mut t, &table, RelationshipToParent::Child, WorkFields::default()).await;
  let home = t.home_id.clone();
  let asking = work(&mut t, &home, RelationshipToParent::Child, WorkFields::default()).await;

  let user_id = t.user_id.clone();
  let data_dir = t.db.item.data_dir().to_owned();
  let resolved = {
    let access = Access { user_id: &user_id, scope: None, granted: None };
    resolve_references(&t.db, &access, t.db.item.get(&asking).unwrap(), &[WorkInput::Children(table.clone())])
  };
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let object_store =
    object::new(&data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None)
      .unwrap();
  let text = input_text(&db, object_store, &user_id, &resolved).await;

  let left_out = text.sections.iter().filter(|section| section.left_out.is_some()).map(|section| &section.item.id);
  assert_eq!(left_out.collect::<Vec<_>>(), vec![&unrun]);
  assert!(text.markdown.contains(&format!("](infumap://{filing})\n\nRevenue grew 12% in FY25.")));
  assert!(text.markdown.contains(&format!("](infumap://{answered}) (attached to [Revenue grew 12% in FY25.]")));
  // Read as a composite reads: its notes as Markdown.
  assert!(text.markdown.ends_with("- Why did revenue grow?\n\n- Is it repeatable?"), "{}", text.markdown);
  assert_eq!(text.estimated_tokens, text.markdown.chars().count().div_ceil(4));
}

fn session(user_id: &Uid) -> Option<Session> {
  Some(Session {
    id: new_uid(),
    user_id: user_id.clone(),
    expires: i64::MAX,
    issued_at: 0,
    username: "test".to_owned(),
    successor_id: None,
    predecessor_id: None,
  })
}

#[tokio::test]
async fn info_shows_the_definition_resolved_inputs_and_recipe_counts() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let filing = t.note(&home, "Filing text", RelationshipToParent::Child).await;
  let archetype = work(
    &mut t,
    &home,
    RelationshipToParent::Child,
    recipe(WorkFields { inputs: Some(vec![WorkInput::Attached]), ..instruction("Ask.") }),
  )
  .await;
  let cell = work(&mut t, &filing, RelationshipToParent::Attachment, inherit(&archetype)).await;
  let other = t.note(&home, "Another filing", RelationshipToParent::Child).await;
  work(&mut t, &other, RelationshipToParent::Attachment, inherit(&archetype)).await;
  let user_id = t.user_id.clone();
  let data_dir = t.db.item.data_dir().to_owned();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let object_store =
    object::new(&data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None)
      .unwrap();

  let json = serde_json::json!({ "id": cell }).to_string();
  let response = handle_work_item_info(&db, object_store, &json, &session(&user_id)).await.unwrap().unwrap();
  let response: Value = serde_json::from_str(&response).unwrap();
  assert_eq!(response["recipe"]["instruction"], "Ask.");
  assert_eq!(response["recipe"]["answer"], Value::Null);
  assert_eq!(response["broken"], Value::Null);
  assert_eq!(response["inputs"][0]["reference"], serde_json::json!({ "attached": true }));
  assert_eq!(response["inputs"][0]["items"][0]["id"], Value::String(filing));
  assert!(response["estimatedInputTokens"].as_u64().unwrap() > 0);
  assert_eq!(response["recipeCounts"], Value::Null);

  // A recipe reads nothing itself, and says how the work items using it stand.
  let json = serde_json::json!({ "id": archetype }).to_string();
  let object_store =
    object::new(&data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None)
      .unwrap();
  let response = handle_work_item_info(&db, object_store, &json, &session(&user_id)).await.unwrap().unwrap();
  let response: Value = serde_json::from_str(&response).unwrap();
  assert_eq!(response["inputs"], serde_json::json!([]));
  assert_eq!(response["recipeCounts"]["instances"], 2);
  assert_eq!(response["recipeCounts"]["unrun"], 2);

  let json = serde_json::json!({ "id": new_uid() }).to_string();
  assert!(
    handle_work_item_info(
      &db,
      object::new(&data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None)
        .unwrap(),
      &json,
      &session(&user_id)
    )
    .await
    .is_err()
  );
}

#[tokio::test]
async fn an_update_chaining_recipes_is_refused() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let base = work(&mut t, &home, RelationshipToParent::Child, recipe(instruction("Base."))).await;
  let other = work(&mut t, &home, RelationshipToParent::Child, recipe(instruction("Other."))).await;
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let mut root = db.lock().await.item.get(&base).unwrap().clone();
  root.work.as_mut().unwrap().archetype_id = Some(other);
  let json = serde_json::Value::Object(infusdk::web::WebApiJsonSerializable::to_api_json(&root).unwrap()).to_string();
  let error = super::super::item_ops::handle_update_item(&db, &json, &session(&user_id)).await.unwrap_err();
  assert!(error.message().contains("cannot use another recipe"));
  assert_eq!(db.lock().await.item.get(&base).unwrap().work.as_ref().unwrap().archetype_id, None);
}

/// An update of a work item as the client sends one: the whole item.
async fn client_update(db: &Arc<tokio::sync::Mutex<Db>>, user_id: &Uid, item: &Item) -> InfuResult<Option<String>> {
  let json = serde_json::Value::Object(infusdk::web::WebApiJsonSerializable::to_api_json(item).unwrap()).to_string();
  super::super::item_ops::handle_update_item(db, &json, &session(user_id)).await
}

#[tokio::test]
async fn only_a_work_item_without_an_answer_becomes_a_recipe_and_a_used_recipe_stays_one() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let answered_item = work(&mut t, &home, RelationshipToParent::Child, answered()).await;
  super::test_answers::give_note(&mut t.db, &answered_item, "An answer.").await;
  let failed = WorkFields {
    run: Some(WorkRun {
      status: WorkStatus::Failed,
      error: Some("No.".to_owned()),
      ran_at: None,
      ran_with: None,
      recipe: None,
      model: None,
    }),
    ..instruction("Ask.")
  };
  let failed = work(&mut t, &home, RelationshipToParent::Child, failed).await;
  let used = work(&mut t, &home, RelationshipToParent::Child, recipe(instruction("Ask."))).await;
  work(&mut t, &home, RelationshipToParent::Child, inherit(&used)).await;
  let unused = work(&mut t, &home, RelationshipToParent::Child, recipe(instruction("Ask."))).await;
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let get = async |id: &Uid| db.lock().await.item.get(id).unwrap().clone();
  let with_recipe = |mut item: Item, recipe: bool| {
    item.work.as_mut().unwrap().recipe = recipe;
    item.work.as_mut().unwrap().run = None;
    item
  };

  let error = client_update(&db, &user_id, &with_recipe(get(&answered_item).await, true)).await.unwrap_err();
  assert!(error.message().contains("with an answer can't become a recipe"), "{}", error.message());
  assert!(!get(&answered_item).await.work.unwrap().recipe);

  // One that ran without leaving an answer may: the record of that run goes.
  client_update(&db, &user_id, &with_recipe(get(&failed).await, true)).await.unwrap();
  let work = get(&failed).await.work.unwrap();
  assert!(work.recipe && work.run.is_none());

  let error = client_update(&db, &user_id, &with_recipe(get(&used).await, false)).await.unwrap_err();
  assert!(error.message().contains("1 work item uses this recipe"), "{}", error.message());
  client_update(&db, &user_id, &with_recipe(get(&unused).await, false)).await.unwrap();
  assert!(!get(&unused).await.work.unwrap().recipe);
}

#[tokio::test]
async fn a_recipe_is_never_run_and_counts_the_work_items_using_it() {
  let mut t = TestDb::new().await;
  let table = table(&mut t).await;
  let first = t.note(&table, "First filing", RelationshipToParent::Child).await;
  let second = t.note(&table, "Second filing", RelationshipToParent::Child).await;
  let recipe_id = work(&mut t, &table, RelationshipToParent::Attachment, recipe(instruction("Ask."))).await;
  let done = work(&mut t, &first, RelationshipToParent::Attachment, inherit(&recipe_id)).await;
  super::test_answers::give_note(&mut t.db, &done, "An answer.").await;
  let mut item = t.db.item.get(&done).unwrap().clone();
  item.work.as_mut().unwrap().run =
    Some(WorkRun { status: WorkStatus::Done, error: None, ran_at: Some(1), ran_with: None, recipe: None, model: None });
  t.db.item.update(&item).await.unwrap();
  let unrun = work(&mut t, &second, RelationshipToParent::Attachment, inherit(&recipe_id)).await;
  let home = t.home_id.clone();
  work(&mut t, &home, RelationshipToParent::Child, recipe(instruction("Other."))).await;

  let counts = recipe_counts(&t.db, t.db.item.get(&recipe_id).unwrap());
  assert_eq!(counts, RecipeCounts { instances: 2, answered: 1, unrun: 1, ..RecipeCounts::default() });
  assert_eq!(counts.describe(), "used by 2 work items: 1 answered, 1 not run");
  assert_eq!(RecipeCounts::default().describe(), "used by no work items");

  // The page holding the table, and so the table's own attachments, has the recipe under it: it isn't picked.
  let access = Access { user_id: &t.user_id, scope: None, granted: None };
  let mut found = Vec::new();
  work_items_under(&t.db, &access, t.db.item.get(&home).unwrap(), &mut found).unwrap();
  let mut found = found.into_iter().map(|item| item.id.clone()).collect::<Vec<_>>();
  found.sort();
  let mut expected = vec![done.clone(), unrun.clone()];
  expected.sort();
  assert_eq!(found, expected);

  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let request = serde_json::from_value(serde_json::json!({ "ids": [recipe_id] })).unwrap();
  let error = requested_work_items(&db, &user_id, request, |_, _, _| true).await.unwrap_err();
  assert!(error.message().contains("is a recipe, which never runs"), "{}", error.message());
}

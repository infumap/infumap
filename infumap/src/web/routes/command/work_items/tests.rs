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

use infusdk::item::work::{WorkAnswer, WorkAnswerType, WorkFields, WorkModel, WorkRun, WorkStatus};
use infusdk::item::{Item, RelationshipToParent, TableColumn};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::uid::new_uid;

use super::super::scope::test_db::TestDb;
use super::inputs::{DEFAULT_INPUT_TOKEN_BUDGET, InputItem};
use super::recipe::{ChainBreak, MAX_ARCHETYPE_DEPTH};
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

fn answered() -> WorkFields {
  WorkFields {
    run: Some(WorkRun { status: WorkStatus::Done, error: None, ran_at: Some(1), ran_with: None, recipe: None }),
    ..WorkFields::default()
  }
}

/// A work item whose archetype is set without the write check, as an archetype deleted later leaves it.
async fn work_inheriting_unchecked(t: &mut TestDb, archetype_id: &Uid) -> Uid {
  let home = t.home_id.clone();
  work(t, &home, RelationshipToParent::Child, inherit(archetype_id)).await
}

/// `count` work items, each inheriting from the one before: the first is returned first.
async fn chain_of(t: &mut TestDb, count: usize) -> Vec<Uid> {
  let home = t.home_id.clone();
  let mut ids = vec![work(t, &home, RelationshipToParent::Child, instruction("Root.")).await];
  for _ in 1..count {
    let previous = ids.last().unwrap().clone();
    ids.push(work(t, &home, RelationshipToParent::Child, inherit(&previous)).await);
  }
  ids
}

#[tokio::test]
async fn each_field_comes_from_the_nearest_work_item_that_sets_it() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let answer = WorkAnswer { answer_type: WorkAnswerType::Composite, ..WorkAnswer::default() };
  let grand = work(
    &mut t,
    &home,
    RelationshipToParent::Child,
    WorkFields {
      instruction: Some("Grand.".to_owned()),
      inputs: Some(vec![WorkInput::Attached]),
      model: Some(WorkModel { backend: "b".to_owned(), model: "m".to_owned(), reasoning_effort: None }),
      ..WorkFields::default()
    },
  )
  .await;
  let parent =
    work(&mut t, &home, RelationshipToParent::Child, WorkFields { answer: Some(answer.clone()), ..inherit(&grand) })
      .await;
  let own = work(
    &mut t,
    &home,
    RelationshipToParent::Child,
    WorkFields { instruction: Some("Own.".to_owned()), ..inherit(&parent) },
  )
  .await;

  let recipe = effective_recipe(&t.db, t.db.item.get(&own).unwrap());
  assert_eq!(recipe.instruction, Some(Sourced { value: "Own.".to_owned(), from: own.clone() }));
  assert_eq!(recipe.answer, Some(Sourced { value: answer, from: parent.clone() }));
  assert_eq!(recipe.inputs, Some(Sourced { value: vec![WorkInput::Attached], from: grand.clone() }));
  assert_eq!(recipe.model.map(|model| model.from), Some(grand.clone()));
  assert_eq!(recipe.chain, vec![parent, grand]);
  assert_eq!(recipe.broken, None);
}

#[tokio::test]
async fn a_broken_chain_keeps_what_was_read_before_it() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let missing = new_uid();
  let orphan = work(
    &mut t,
    &home,
    RelationshipToParent::Child,
    WorkFields { instruction: Some("Mine.".to_owned()), ..inherit(&missing) },
  )
  .await;
  let recipe = effective_recipe(&t.db, t.db.item.get(&orphan).unwrap());
  assert_eq!(recipe.broken, Some(ChainBreak::Missing(missing)));
  assert_eq!(recipe.instruction.map(|instruction| instruction.value), Some("Mine.".to_owned()));
  assert!(recipe.chain.is_empty());

  let trash = t.trash_id.clone();
  let trashed = work(&mut t, &trash, RelationshipToParent::Child, instruction("Gone.")).await;
  let inheritor = work_inheriting_unchecked(&mut t, &trashed).await;
  assert_eq!(effective_recipe(&t.db, t.db.item.get(&inheritor).unwrap()).broken, Some(ChainBreak::InTrash(trashed)));

  let note = t.note(&home, "Not a recipe", RelationshipToParent::Child).await;
  let inheritor = work_inheriting_unchecked(&mut t, &note).await;
  assert_eq!(effective_recipe(&t.db, t.db.item.get(&inheritor).unwrap()).broken, Some(ChainBreak::NotWorkItem(note)));
}

#[tokio::test]
async fn a_cycle_written_around_the_check_is_reported_not_followed() {
  let mut t = TestDb::new().await;
  let ids = chain_of(&mut t, 2).await;
  let mut first = t.db.item.get(&ids[0]).unwrap().clone();
  first.work.as_mut().unwrap().archetype_id = Some(ids[1].clone());
  t.db.item.update(&first).await.unwrap();
  let recipe = effective_recipe(&t.db, t.db.item.get(&ids[1]).unwrap());
  assert_eq!(recipe.broken, Some(ChainBreak::Cycle(ids[1].clone())));
}

#[tokio::test]
async fn writes_refuse_bad_archetypes() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let ids = chain_of(&mut t, 3).await;

  let mut root = t.db.item.get(&ids[0]).unwrap().clone();
  root.work.as_mut().unwrap().archetype_id = Some(ids[2].clone());
  assert!(validate_archetype(&t.db, &root).unwrap_err().message().contains("inherit from itself"));

  root.work.as_mut().unwrap().archetype_id = Some(new_uid());
  assert!(validate_archetype(&t.db, &root).unwrap_err().message().contains("missing"));

  let note = t.note(&home, "Note", RelationshipToParent::Child).await;
  root.work.as_mut().unwrap().archetype_id = Some(note);
  assert!(validate_archetype(&t.db, &root).unwrap_err().message().contains("not a work item"));

  let other = work(&mut t, &home, RelationshipToParent::Child, instruction("Other.")).await;
  root.work.as_mut().unwrap().archetype_id = Some(other);
  validate_archetype(&t.db, &root).unwrap();
}

#[tokio::test]
async fn writes_refuse_chains_deeper_than_the_limit_counting_inheritors() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  // MAX_ARCHETYPE_DEPTH + 1 work items: the last has the most archetypes allowed.
  let ids = chain_of(&mut t, MAX_ARCHETYPE_DEPTH + 1).await;
  let deepest = ids.last().unwrap();
  let fields = inherit(deepest);
  let one_more = Item::new_work(&home, vec![], Vector { x: 0, y: 0 }, GRID_SIZE, RelationshipToParent::Child, fields);
  let mut one_more = one_more;
  one_more.owner_id = t.user_id.clone();
  assert!(validate_archetype(&t.db, &one_more).unwrap_err().message().contains("more than"));

  // Giving the root an archetype deepens everything below it too.
  let other = work(&mut t, &home, RelationshipToParent::Child, instruction("Other.")).await;
  let mut root = t.db.item.get(&ids[0]).unwrap().clone();
  root.work.as_mut().unwrap().archetype_id = Some(other);
  assert!(validate_archetype(&t.db, &root).is_err());

  // One level fewer below fits.
  let mut second = t.db.item.get(&ids[1]).unwrap().clone();
  second.work.as_mut().unwrap().archetype_id = Some(t.db.item.get(&ids[0]).unwrap().id.clone());
  validate_archetype(&t.db, &second).unwrap();
}

#[tokio::test]
async fn inheritors_are_counted_through_others_without_the_trashed() {
  let mut t = TestDb::new().await;
  let ids = chain_of(&mut t, 3).await;
  let sibling = work_inheriting_unchecked(&mut t, &ids[0]).await;
  let trash = t.trash_id.clone();
  work(&mut t, &trash, RelationshipToParent::Child, inherit(&ids[0])).await;

  let mut found = inheritors(&t.db, &t.user_id, &ids[0]).into_iter().map(|item| item.id.clone()).collect::<Vec<_>>();
  found.sort();
  let mut expected = vec![ids[1].clone(), ids[2].clone(), sibling];
  expected.sort();
  assert_eq!(found, expected);
  assert!(inheritors(&t.db, &t.user_id, &ids[2]).is_empty());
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
  // First row: a placeholder keeps the Questions cell empty; the work item is the Answer cell.
  let placeholder = Item::new_placeholder(&first, vec![]);
  t.add(placeholder).await;
  let in_cell = work(&mut t, &first, RelationshipToParent::Attachment, WorkFields::default()).await;
  // Second row: a Questions cell, no Answer cell.
  let questions = t.note(&second, "Q for second", RelationshipToParent::Attachment).await;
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
  assert_eq!(children[2].column.as_deref(), Some("Questions"));

  let column = |index| WorkInput::Column { table_id: table.clone(), index };
  assert_eq!(ids(&resolve(child, column(0)).items), vec![first.clone(), second.clone()], "never itself");
  let questions_column = resolve(child, column(1)).items;
  assert_eq!(ids(&questions_column), vec![questions.clone()]);
  assert_eq!(questions_column[0].attached_to, Some(second.clone()));
  assert_eq!(ids(&resolve(child, column(2)).items), vec![in_cell.clone()]);
  assert!(resolve(cell, column(2)).items.is_empty(), "a work item never reads itself");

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
  assert!(
    text.markdown.contains(&format!("](infumap://{answered}) (column \"Questions\" of [Revenue grew 12% in FY25.]"))
  );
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
async fn info_says_where_each_field_came_from_who_uses_it_and_what_it_reads() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let filing = t.note(&home, "Filing text", RelationshipToParent::Child).await;
  let archetype = work(
    &mut t,
    &home,
    RelationshipToParent::Child,
    WorkFields { inputs: Some(vec![WorkInput::Attached]), ..instruction("Ask.") },
  )
  .await;
  let cell = work(&mut t, &filing, RelationshipToParent::Attachment, inherit(&archetype)).await;
  work_inheriting_unchecked(&mut t, &cell).await;
  let user_id = t.user_id.clone();
  let data_dir = t.db.item.data_dir().to_owned();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let object_store =
    object::new(&data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None)
      .unwrap();

  let json = serde_json::json!({ "id": cell }).to_string();
  let response = handle_work_item_info(&db, object_store, &json, &session(&user_id)).await.unwrap().unwrap();
  let response: Value = serde_json::from_str(&response).unwrap();
  assert_eq!(response["recipe"]["instruction"], serde_json::json!({ "value": "Ask.", "from": archetype }));
  assert_eq!(response["recipe"]["answer"], Value::Null);
  assert_eq!(response["chain"][0]["id"], Value::String(archetype.clone()));
  assert_eq!(response["broken"], Value::Null);
  assert_eq!(response["usedBy"], 1);
  assert_eq!(response["inputs"][0]["reference"], serde_json::json!({ "attached": true }));
  assert_eq!(response["inputs"][0]["items"][0]["id"], Value::String(filing));
  assert!(response["estimatedInputTokens"].as_u64().unwrap() > 0);
  assert_eq!(response["inputTokenBudget"], DEFAULT_INPUT_TOKEN_BUDGET);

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
async fn an_update_making_a_cycle_is_refused() {
  let mut t = TestDb::new().await;
  let ids = chain_of(&mut t, 2).await;
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let mut root = db.lock().await.item.get(&ids[0]).unwrap().clone();
  root.work.as_mut().unwrap().archetype_id = Some(ids[1].clone());
  let json = serde_json::Value::Object(infusdk::web::WebApiJsonSerializable::to_api_json(&root).unwrap()).to_string();
  let error = super::super::item_ops::handle_update_item(&db, &json, &session(&user_id)).await.unwrap_err();
  assert!(error.message().contains("inherit from itself"));
  assert_eq!(db.lock().await.item.get(&ids[0]).unwrap().work.as_ref().unwrap().archetype_id, None);
}

#[tokio::test]
async fn the_editor_can_check_an_archetype_before_saving_it() {
  let mut t = TestDb::new().await;
  let ids = chain_of(&mut t, 2).await;
  let home = t.home_id.clone();
  let other = work(
    &mut t,
    &home,
    RelationshipToParent::Child,
    instruction("List the questions an investor would ask about this filing, one per line."),
  )
  .await;
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let check = async |id: &Uid, archetype_id: &str| -> Value {
    let json = serde_json::json!({ "id": id, "archetypeId": archetype_id }).to_string();
    let response = handle_check_work_item_archetype(&db, &json, &session(&user_id)).await.unwrap().unwrap();
    serde_json::from_str(&response).unwrap()
  };

  let fine = check(&ids[1], &other).await;
  assert_eq!(fine["error"], Value::Null);
  assert_eq!(fine["name"], "List the questions an investor would ask about…");
  assert!(check(&ids[0], &ids[1]).await["error"].as_str().unwrap().contains("inherit from itself"));
  assert!(check(&ids[0], &new_uid()).await["error"].as_str().unwrap().contains("missing"));
  assert!(check(&ids[0], "not an id").await["error"].as_str().unwrap().contains("isn't an item id"));
  // Nothing was written.
  assert_eq!(db.lock().await.item.get(&ids[1]).unwrap().work.as_ref().unwrap().archetype_id.as_ref(), Some(&ids[0]));
}

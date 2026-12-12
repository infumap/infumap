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

//! "Detach all" and "Detach recipes", for every work item using a recipe at once.

use infusdk::item::work::{WorkAnswer, WorkAnswerType, WorkFields, WorkModel};
use infusdk::item::{Item, ItemType, RelationshipToParent};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::uid::new_uid;
use serde_json::json;

use super::super::item_to_api_json_map_with_capabilities;
use super::super::scope::test_db::TestDb;
use super::stale_tests::answer;
use super::*;

async fn work(t: &mut TestDb, parent_id: &Uid, relationship: RelationshipToParent, fields: WorkFields) -> Uid {
  t.add(Item::new_work(parent_id, vec![], Vector { x: 0, y: 0 }, 6 * GRID_SIZE, relationship, fields)).await
}

fn recipe(fields: WorkFields) -> WorkFields {
  WorkFields { recipe: true, ..fields }
}

fn inherits(archetype_id: &Uid) -> WorkFields {
  WorkFields { archetype_id: Some(archetype_id.clone()), ..WorkFields::default() }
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

fn parsed(response: InfuResult<Option<String>>) -> Value {
  serde_json::from_str(&response.unwrap().unwrap()).unwrap()
}

#[tokio::test]
async fn detaching_all_of_a_recipe_replaces_its_work_items_and_leaves_those_with_no_answer() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let trash = t.trash_id.clone();
  let asks = || WorkFields { instruction: Some("Ask.".to_owned()), ..WorkFields::default() };
  let base = work(&mut t, &home, RelationshipToParent::Child, recipe(asks())).await;
  let derived = work(&mut t, &home, RelationshipToParent::Child, recipe(inherits(&base))).await;
  let answered = work(&mut t, &home, RelationshipToParent::Child, inherits(&base)).await;
  answer(&mut t.db, &answered, "Yes.").await;
  let unanswered = work(&mut t, &home, RelationshipToParent::Child, inherits(&base)).await;
  let row = t.note(&home, "Filing", RelationshipToParent::Child).await;
  let through = work(&mut t, &row, RelationshipToParent::Attachment, inherits(&derived)).await;
  answer(&mut t.db, &through, "No.").await;
  let trashed = work(&mut t, &trash, RelationshipToParent::Child, inherits(&base)).await;
  answer(&mut t.db, &trashed, "Maybe.").await;
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));

  let json = json!({ "recipeId": base }).to_string();
  let response = parsed(handle_detach_work_items(&db, &json, &session(&user_id)).await);
  assert_eq!(response["detached"], 2);
  assert_eq!(response["skipped"], json!([{ "id": unanswered, "why": "There is no answer to keep." }]));
  assert_eq!(response["summary"], "Replaced 2 work items with their answers. 1 work item had no answer to keep.");
  let db = db.lock().await;
  let item_type = |id: &Uid| db.item.get(id).unwrap().item_type;
  assert_eq!(item_type(&answered), ItemType::Note);
  assert_eq!(item_type(&through), ItemType::Note);
  assert_eq!(db.item.get(&unanswered).unwrap().work.as_ref().unwrap().archetype_id.as_ref(), Some(&base));
  // In the trash, so not one the recipe counts.
  assert_eq!(item_type(&trashed), ItemType::Work);
  assert!(is_recipe(db.item.get(&derived).unwrap()));
}

#[tokio::test]
async fn detaching_work_items_by_id_leaves_a_recipe_and_takes_one_way_of_naming_them() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let asks = || WorkFields { instruction: Some("Ask.".to_owned()), ..WorkFields::default() };
  let base = work(&mut t, &home, RelationshipToParent::Child, recipe(asks())).await;
  let answered = work(&mut t, &home, RelationshipToParent::Child, inherits(&base)).await;
  answer(&mut t.db, &answered, "Yes.").await;
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));

  let json = json!({ "ids": [base, answered] }).to_string();
  let response = parsed(handle_detach_work_items(&db, &json, &session(&user_id)).await);
  assert_eq!(response["detached"], 1);
  assert_eq!(response["skipped"], json!([{ "id": base, "why": "A recipe has no answer." }]));
  assert_eq!(response["summary"], "Replaced 1 work item with its answer. 1 work item left as it was.");

  let json = json!({ "ids": [answered], "recipeId": base }).to_string();
  assert!(handle_detach_work_items(&db, &json, &session(&user_id)).await.is_err());
  let json = json!({ "recipeId": answered }).to_string();
  assert!(handle_detach_work_items(&db, &json, &session(&user_id)).await.is_err());
}

#[tokio::test]
async fn detaching_a_recipe_gives_its_work_items_what_they_took_and_their_answers_stay_current() {
  let mut t = TestDb::new().await;
  let home = t.home_id.clone();
  let model = WorkModel { backend: "test".to_owned(), model: "default".to_owned(), reasoning_effort: None };
  let base = WorkFields {
    instruction: Some("Ask.".to_owned()),
    answer: Some(WorkAnswer { answer_type: WorkAnswerType::Note, ..WorkAnswer::default() }),
    inputs: Some(vec![WorkInput::Attached]),
    ..WorkFields::default()
  };
  let base = work(&mut t, &home, RelationshipToParent::Child, recipe(base)).await;
  let derived = WorkFields { model: Some(model.clone()), ..recipe(inherits(&base)) };
  let derived = work(&mut t, &home, RelationshipToParent::Child, derived).await;
  let row = t.note(&home, "Revenue grew 12%.", RelationshipToParent::Child).await;
  let overriding = WorkFields { instruction: Some("Ask more.".to_owned()), ..inherits(&derived) };
  let instance = work(&mut t, &row, RelationshipToParent::Attachment, overriding).await;
  answer(&mut t.db, &instance, "Grew.").await;
  let other_row = t.note(&home, "Costs fell.", RelationshipToParent::Child).await;
  let other = work(&mut t, &other_row, RelationshipToParent::Attachment, inherits(&base)).await;
  let user_id = t.user_id.clone();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let counted = async |id: &Uid| {
    let db = db.lock().await;
    item_to_api_json_map_with_capabilities(&db, db.item.get(id).unwrap()).unwrap()["workRecipeInstances"].clone()
  };
  assert_eq!(counted(&base).await, 2);
  assert_eq!(counted(&derived).await, 1);
  {
    let db = db.lock().await;
    assert!(!is_stale(&db, db.item.get(&instance).unwrap()));
  }

  let json = json!({ "recipeId": derived }).to_string();
  assert_eq!(parsed(handle_detach_recipe(&db, &json, &session(&user_id)).await)["count"], 1);
  {
    let db = db.lock().await;
    let item = db.item.get(&instance).unwrap();
    let fields = item.work.as_ref().unwrap();
    assert_eq!(fields.archetype_id, None);
    assert_eq!(fields.instruction.as_deref(), Some("Ask more."));
    assert_eq!(fields.inputs, Some(vec![WorkInput::Attached]));
    assert_eq!(fields.model, Some(model));
    assert_eq!(fields.answer.as_ref().map(|answer| answer.answer_type), Some(WorkAnswerType::Note));
    assert!(!is_stale(&db, item));
    assert_eq!(db.item.get(&other).unwrap().work.as_ref().unwrap().archetype_id.as_ref(), Some(&base));
  }
  assert_eq!(counted(&base).await, 1);
  assert_eq!(counted(&derived).await, 0);
}

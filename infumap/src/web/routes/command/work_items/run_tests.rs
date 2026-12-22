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

//! The runner against a stand-in for llama-server.

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use infusdk::item::work::{
  WorkAnswer, WorkAnswerType, WorkChatOrigin, WorkExecution, WorkFields, WorkModel, WorkRun, WorkStatus,
};
use infusdk::item::{Item, RelationshipToParent};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::uid::new_uid;
use infusdk::web::WebApiJsonSerializable;
use serde_json::json;

use super::super::scope::test_db::{TempDir, TestDb};
use super::super::test_model_server::{FakeReply, ReplyGate, fake_model_server_with};
use super::super::workspace_tools::Grant;
use super::runner::last_run_log_path;
use super::test_answers::{answer_text, give_answer, give_note};
use super::*;
use crate::query_configuration::PrivacyMode;

struct Fixture {
  db: Arc<tokio::sync::Mutex<Db>>,
  runner: Arc<WorkRunner>,
  store: Arc<object::ObjectStore>,
  bodies: Arc<Mutex<Vec<Value>>>,
  user_id: Uid,
  data_dir: String,
  _dir: TempDir,
}

/// The work items are made by `build`, then the runner starts against a model server that answers through `respond`.
async fn fixture<T>(
  settings: &str,
  respond: impl Fn(&Value, usize) -> FakeReply + Send + Sync + 'static,
  build: impl AsyncFnOnce(&mut TestDb) -> T,
) -> (Fixture, T) {
  let mut t = TestDb::new().await;
  let built = build(&mut t).await;
  let (url, bodies) = fake_model_server_with(respond).await;
  let base_url = url.as_str().strip_suffix("/chat/completions").unwrap();
  let toml = format!(
    "{settings}\n[[chat_providers]]\nid = \"test\"\nurl = \"{base_url}\"\nadapter = \"openai_compatible\"\ndiscover_models = false"
  );
  let builder = config::Config::builder().add_source(config::File::from_str(&toml, config::FileFormat::Toml));
  let config = Arc::new(crate::setup::add_config_defaults(builder).unwrap().build().unwrap());
  let data_dir = t.db.item.data_dir().to_owned();
  let object_store =
    object::new(&data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None)
      .unwrap();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let runner = WorkRunner::new(config, db.clone(), object_store.clone()).unwrap();
  let fixture = Fixture { db, runner, store: object_store, bodies, user_id: t.user_id, data_dir, _dir: t.dir };
  (fixture, built)
}

fn model() -> Option<WorkModel> {
  // A provider that doesn't list its models has one, named "default".
  Some(WorkModel { backend: "test".to_owned(), model: "default".to_owned(), reasoning_effort: None })
}

fn recipe(instruction: &str, answer_type: WorkAnswerType, inputs: Vec<WorkInput>) -> WorkFields {
  WorkFields {
    instruction: Some(instruction.to_owned()),
    answer: Some(WorkAnswer { answer_type, ..WorkAnswer::default() }),
    inputs: Some(inputs),
    model: model(),
    ..WorkFields::default()
  }
}

fn with_run(fields: WorkFields, status: WorkStatus) -> WorkFields {
  WorkFields {
    run: Some(WorkRun { status, error: None, ran_at: Some(1), ran_with: None, recipe: None, model: None }),
    ..fields
  }
}

async fn work(t: &mut TestDb, parent_id: &Uid, relationship: RelationshipToParent, fields: WorkFields) -> Uid {
  t.add(Item::new_work(parent_id, vec![], Vector { x: 0, y: 0 }, 8 * GRID_SIZE, relationship, fields)).await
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

impl Fixture {
  async fn sync(&self, session: Option<Session>) -> Value {
    let response =
      super::super::handle_sync_containers(&self.db, r#"{"subscriptions":[]}"#, &session, Some(&self.runner))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&response).unwrap()
  }

  async fn run(&self, request: Value) -> usize {
    let json = request.to_string();
    let response = handle_run_work_items(&self.db, &self.runner, &json, &session(&self.user_id)).await.unwrap();
    serde_json::from_str::<Value>(&response.unwrap()).unwrap()["count"].as_u64().unwrap() as usize
  }

  async fn stop_batch(&self, user_id: &Uid, batch_id: &Uid) -> usize {
    let json = json!({ "batchId": batch_id }).to_string();
    let response = handle_cancel_work_items(&self.db, &self.runner, &json, &session(user_id)).await.unwrap();
    serde_json::from_str::<Value>(&response.unwrap()).unwrap()["count"].as_u64().unwrap() as usize
  }

  async fn log(&self, id: &Uid, activity: bool) -> Value {
    let bytes = self.runner.read_log(&self.user_id, id, activity).await.unwrap().unwrap();
    serde_json::from_slice(&bytes).unwrap()
  }

  async fn work_run(&self, id: &Uid) -> WorkRun {
    self.db.lock().await.item.get(id).unwrap().work.clone().unwrap().run.unwrap()
  }

  async fn execution(&self, id: &Uid) -> Option<WorkExecution> {
    self.db.lock().await.item.get(id).unwrap().work_execution.as_deref().cloned()
  }

  async fn answer(&self, id: &Uid) -> Option<String> {
    answer_text(&*self.db.lock().await, id)
  }

  async fn answer_id(&self, id: &Uid) -> Option<Uid> {
    let db = self.db.lock().await;
    work_answer(&db, db.item.get(id).unwrap()).map(|answer| answer.id.clone())
  }

  /// Waits until nothing is queued or running.
  async fn settle(&self) {
    for _ in 0..500 {
      if !self.runner.busy() {
        return;
      }
      tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the runner did not settle");
  }

  async fn wait_for_status(&self, id: &Uid, status: WorkStatus) {
    for _ in 0..500 {
      if self.work_run(id).await.status == status {
        return;
      }
      tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("work item '{id}' never became {}", status.as_str());
  }

  fn bodies(&self) -> Vec<Value> {
    self.bodies.lock().unwrap().clone()
  }
}

fn answer(arguments: Value) -> impl Fn(&Value, usize) -> FakeReply + Send + Sync + 'static {
  move |_, _| FakeReply::tool_call("answer", &arguments)
}

#[tokio::test]
async fn separate_batches_from_one_chat_turn_survive_log_replay_and_stay_private() {
  let (f, (home, a, b, c)) = fixture("", answer(json!({ "text": "x" })), async |t| {
    let home = t.home_id.clone();
    let fields = || recipe("Say.", WorkAnswerType::Note, vec![]);
    let a = work(t, &home, RelationshipToParent::Child, fields()).await;
    let b = work(t, &home, RelationshipToParent::Child, fields()).await;
    let c = work(t, &home, RelationshipToParent::Child, fields()).await;
    (home, a, b, c)
  })
  .await;
  let granted = HashSet::from([home]);
  let origin = WorkChatOrigin { query_item_id: new_uid(), request_id: "turn-1".into() };
  let enqueue = async |ids: &[Uid]| {
    let grant = Grant { user_id: &f.user_id, scope: None, granted: &granted };
    f.runner.enqueue_from_chat(ids, grant, PrivacyMode::Guarded, None, Some(origin.clone())).await.unwrap()
  };
  assert_eq!(enqueue(&[a.clone(), b.clone()]).await, 2);
  assert_eq!(enqueue(&[b.clone(), c.clone()]).await, 1);

  let mut replay = crate::storage::db::item_db::ItemDb::init(&f.data_dir);
  replay.load_user_items(&f.user_id, false).await.unwrap();
  let batch = |id: &Uid| {
    let item = replay.get(id).unwrap();
    assert!(!item.to_api_json().unwrap().contains_key("workExecution"));
    let Some(WorkExecution::Chat { batch_id, origin: turn, .. }) = item.work_execution.as_deref() else {
      panic!("missing chat execution for {id}");
    };
    assert_eq!(turn.as_ref(), Some(&origin));
    assert!(is_uid(batch_id));
    batch_id.clone()
  };
  assert_eq!(batch(&a), batch(&b));
  assert_ne!(batch(&a), batch(&c));
}

#[tokio::test]
async fn sync_shows_only_the_owners_active_batches_without_container_subscriptions() {
  let respond = |_: &Value, _: usize| FakeReply { gate: Some(Arc::default()), ..FakeReply::text("late") };
  let (f, (page, cells)) = fixture("", respond, async |t| {
    let page = t.page(&t.home_id.clone(), "Companies").await;
    let mut cells = Vec::new();
    for company in ["Toyota", "Honda", "Volvo"] {
      let row = t.note(&page, company, RelationshipToParent::Child).await;
      let fields = recipe("Summarise.", WorkAnswerType::Note, vec![WorkInput::Attached]);
      let cell = work(t, &row, RelationshipToParent::Attachment, fields).await;
      t.set_field(&cell, "Summary").await;
      cells.push(cell);
    }
    (page, cells)
  })
  .await;
  let owner = || session(&f.user_id);
  let origin = WorkChatOrigin { query_item_id: new_uid(), request_id: "turn-1".into() };
  let grant = Grant { user_id: &f.user_id, scope: None, granted: &HashSet::from([page]) };
  f.runner.enqueue_from_chat(&cells[..2], grant, PrivacyMode::Unrestricted, None, Some(origin.clone())).await.unwrap();
  f.runner.enqueue(&cells[2..]).await;
  let chat = f.execution(&cells[0]).await.unwrap();
  let direct = f.execution(&cells[2]).await.unwrap();
  let WorkExecution::Chat { batch_id, .. } = chat else { panic!() };
  let WorkExecution::Owner { batch_id: other } = direct else { panic!() };

  f.runner.spawn_loop();
  f.wait_for_status(&cells[0], WorkStatus::Running).await;
  let result = f.sync(owner()).await;
  let batches = result["workBatches"].as_array().unwrap();
  assert_eq!(batches.len(), 2);
  assert!(batches.contains(&json!({
    "batchId": batch_id, "label": "Companies · Summary", "queued": 1, "running": 1, "origin": origin,
  })));
  assert!(batches.contains(&json!({
    "batchId": other, "label": "Companies · Summary", "queued": 1, "running": 0,
  })));
  assert_eq!(f.sync(session(&new_uid())).await["workBatches"], json!([]));
  assert!(f.sync(None).await.get("workBatches").is_none());
  assert_eq!(f.stop_batch(&new_uid(), &batch_id).await, 0);
  assert_eq!(f.stop_batch(&f.user_id, &batch_id).await, 2);
  assert_eq!(f.stop_batch(&f.user_id, &batch_id).await, 0);
  f.wait_for_status(&cells[2], WorkStatus::Running).await;
  let remaining = f.sync(owner()).await;
  assert_eq!(remaining["workBatches"].as_array().unwrap().len(), 1);
  assert_eq!(remaining["workBatches"][0]["batchId"], other);
  assert_eq!(f.stop_batch(&f.user_id, &other).await, 1);
  assert_eq!(f.sync(owner()).await["workBatches"], json!([]));
  f.settle().await;
}

#[tokio::test]
async fn stopping_a_batch_counts_only_remaining_runs_and_preserves_answers() {
  let gate = Arc::new(ReplyGate::default());
  let hold = gate.clone();
  let respond = move |_: &Value, index: usize| {
    if index < 23 {
      return FakeReply::tool_call("answer", &json!({ "text": "saved" }));
    }
    FakeReply { gate: Some(hold.clone()), ..FakeReply::tool_call("answer", &json!({ "text": "late" })) }
  };
  let (f, (home, ids)) = fixture("work_item_concurrency = 1", respond, async |t| {
    let home = t.home_id.clone();
    let mut ids = Vec::new();
    for _ in 0..117 {
      let fields = recipe("Say.", WorkAnswerType::Note, vec![]);
      ids.push(work(t, &home, RelationshipToParent::Child, fields).await);
    }
    (home, ids)
  })
  .await;
  let grant = Grant { user_id: &f.user_id, scope: None, granted: &HashSet::from([home]) };
  let origin = WorkChatOrigin { query_item_id: new_uid(), request_id: "turn-1".into() };
  assert_eq!(
    f.runner.enqueue_from_chat(&ids, grant, PrivacyMode::Unrestricted, None, Some(origin.clone())).await.unwrap(),
    117
  );
  f.runner.spawn_loop();
  tokio::time::timeout(Duration::from_secs(10), gate.received.notified()).await.unwrap();
  let result = f.sync(session(&f.user_id)).await;
  let batches = result["workBatches"].as_array().unwrap();
  assert_eq!(batches.len(), 1);
  let batch_id = batches[0]["batchId"].as_str().unwrap().to_owned();
  assert_eq!(batches[0]["origin"], json!(origin));
  assert_eq!(batches[0]["running"], 1);
  assert_eq!(batches[0]["queued"], 93);
  assert_eq!(f.stop_batch(&f.user_id, &batch_id).await, 94);
  gate.release.notify_one();
  tokio::time::timeout(Duration::from_secs(5), gate.sent.notified()).await.unwrap();
  f.settle().await;
  assert_eq!(f.bodies().len(), 24);
  assert_eq!(f.stop_batch(&f.user_id, &batch_id).await, 0);
  assert_eq!(f.sync(session(&f.user_id)).await["workBatches"], json!([]));
  for id in &ids[..23] {
    assert_eq!(f.work_run(id).await.status, WorkStatus::Done);
    assert_eq!(f.answer(id).await.as_deref(), Some("saved"));
  }
  for id in &ids[23..] {
    let run = f.work_run(id).await;
    assert_eq!(run.status, WorkStatus::Failed);
    assert_eq!(run.error.as_deref(), Some("Cancelled."));
    assert!(f.answer(id).await.is_none());
  }
}

#[tokio::test]
async fn batch_stop_rechecks_candidates_and_rejects_mixed_selectors() {
  let (f, (home, id)) = fixture("", answer(json!({ "text": "saved" })), async |t| {
    let home = t.home_id.clone();
    let id = work(t, &home, RelationshipToParent::Child, recipe("Say.", WorkAnswerType::Note, vec![])).await;
    (home, id)
  })
  .await;
  let ids = std::slice::from_ref(&id);
  f.runner.enqueue(ids).await;
  let Some(WorkExecution::Owner { batch_id }) = f.execution(&id).await else { panic!() };
  let owner = session(&f.user_id);
  let batch = json!({ "batchId": batch_id }).to_string();
  assert!(handle_cancel_work_items(&f.db, &f.runner, &batch, &None).await.is_err());
  assert!(handle_run_work_items(&f.db, &f.runner, &batch, &owner).await.is_err());
  for invalid in [json!({ "batchId": "" }), json!({ "batchId": batch_id, "ids": ids })] {
    assert!(handle_cancel_work_items(&f.db, &f.runner, &invalid.to_string(), &owner).await.is_err());
  }

  // Simulate a selection that went stale before the cancellation write acquired the lock.
  assert_eq!(f.runner.cancel(&new_uid(), ids, Some(&batch_id)).await, 0);
  assert_eq!(f.stop_batch(&f.user_id, &batch_id).await, 1);
  assert_eq!(f.run(json!({ "containerId": home, "failed": true })).await, 1);
  assert_eq!(f.runner.cancel(&f.user_id, ids, Some(&batch_id)).await, 0);
  assert_eq!(f.stop_batch(&f.user_id, &batch_id).await, 0);
  f.runner.spawn_loop();
  f.settle().await;
  assert_eq!(f.answer(&id).await.as_deref(), Some("saved"));
}

#[tokio::test]
async fn work_queued_by_chat_keeps_its_privacy_mode() {
  let (f, (home, id)) = fixture("", answer(json!({ "text": "x" })), async |t| {
    let home = t.home_id.clone();
    let fields = recipe("Private instructions", WorkAnswerType::Note, vec![]);
    let id = work(t, &home, RelationshipToParent::Child, fields).await;
    (home, id)
  })
  .await;
  let granted = HashSet::from([home]);
  f.runner.spawn_loop();
  for mode in [PrivacyMode::Private, PrivacyMode::Guarded, PrivacyMode::Unrestricted] {
    let grant = Grant { user_id: &f.user_id, scope: None, granted: &granted };
    let count = f.runner.enqueue_from_chat(std::slice::from_ref(&id), grant, mode, None, None).await.unwrap();
    assert_eq!(count, 1);
    f.settle().await;
    let run = f.work_run(&id).await;
    if mode == PrivacyMode::Unrestricted {
      assert_eq!(run.status, WorkStatus::Done, "{:?}", run.error);
      assert_eq!(f.bodies().len(), 1);
    } else {
      assert!(f.bodies().is_empty());
      assert_eq!(run.status, WorkStatus::Failed);
      assert!(run.error.unwrap().contains("external"));
    }
  }
}

#[tokio::test]
async fn a_queued_work_item_runs_and_records_its_answer() {
  let notes = json!({ "notes": [{ "text": "Why?", "style": "bullet" }, { "text": "How much?", "style": "bullet" }] });
  let (f, (filing, cell)) = fixture("", answer(notes), async |t| {
    let home = t.home_id.clone();
    let filing = t.note(&home, "Revenue grew 12%.", RelationshipToParent::Child).await;
    let fields = recipe("Ask questions about the filing.", WorkAnswerType::Composite, vec![WorkInput::Attached]);
    let cell = work(t, &filing, RelationshipToParent::Attachment, fields).await;
    (filing, cell)
  })
  .await;
  f.runner.spawn_loop();
  assert_eq!(f.run(json!({ "ids": [cell] })).await, 1);
  f.settle().await;

  let run = f.work_run(&cell).await;
  assert_eq!(run.status, WorkStatus::Done, "{:?}", run.error);
  assert!(f.execution(&cell).await.is_none());
  assert_eq!(f.answer(&cell).await.as_deref(), Some("Why?\nHow much?"));
  let ran_with = run.ran_with.unwrap();
  assert_eq!(ran_with.iter().map(|read| &read.id).collect::<Vec<_>>(), vec![&filing]);
  assert!(ran_with[0].stamp.is_some() && run.recipe.is_some());
  assert!(run.ran_at.is_some());
  assert_eq!(run.model, model());
  {
    let db = f.db.lock().await;
    assert!(!is_stale(&db, db.item.get(&cell).unwrap()));
  }

  let bodies = f.bodies();
  assert_eq!(bodies.len(), 1);
  assert_eq!(bodies[0]["tool_choice"], "required");
  assert_eq!(bodies[0]["tools"][0]["function"]["name"], "answer");
  assert_eq!(bodies[0]["tools"][0]["function"]["parameters"]["properties"]["notes"]["type"], "array");
  assert_eq!(bodies[0]["messages"][0]["role"], "system");
  assert!(bodies[0]["messages"][0]["content"].as_str().unwrap().starts_with("Ask questions about the filing."));
  assert!(bodies[0]["messages"][1]["content"].as_str().unwrap().contains("Revenue grew 12%."));

  let log = std::fs::read_to_string(last_run_log_path(&f.data_dir, &f.user_id, &cell).unwrap()).unwrap();
  let log: Value = serde_json::from_str(&log).unwrap();
  assert_eq!(log["outcome"], "done");
  assert_eq!(log["exchanges"].as_array().unwrap().len(), 1);
  assert_eq!(log["exchanges"][0]["request"]["tool_choice"], "required");
  assert!(log["exchanges"][0]["reply"]["tool_calls"].is_array());

  // Run again: the answer keeps its id, and what is in it is made afresh.
  let answer_id = f.answer_id(&cell).await.unwrap();
  let note_ids =
    |db: &Db| db.item.get_children(&answer_id).unwrap().iter().map(|note| note.id.clone()).collect::<Vec<_>>();
  let before = note_ids(&*f.db.lock().await);
  assert_eq!(f.run(json!({ "ids": [cell] })).await, 1);
  f.settle().await;
  assert_eq!(f.bodies().len(), 2);
  assert_eq!(f.answer_id(&cell).await, Some(answer_id.clone()));
  let after = note_ids(&*f.db.lock().await);
  assert_eq!(after.len(), 2);
  assert!(after.iter().all(|id| !before.contains(id)));
  {
    let db = f.db.lock().await;
    assert!(before.iter().all(|id| db.item.get(id).is_err()));
  }
  assert_eq!(f.answer(&cell).await.as_deref(), Some("Why?\nHow much?"));
}

#[tokio::test]
async fn only_the_owner_can_inspect_the_request_and_tool_rounds() {
  let source = Arc::new(std::sync::OnceLock::<Uid>::new());
  let target = source.clone();
  let respond = move |_: &Value, before: usize| {
    if before > 0 {
      return FakeReply::tool_call("answer", &json!({"text": "12%"}));
    }
    let link = format!("infumap://{}", target.get().unwrap());
    let mut reply = FakeReply::tool_call("infumap_get_fragment", &json!({"link": link}));
    reply.chunks.insert(0, json!({"choices": [{"index": 0, "delta": {"reasoning_content": "Check the source."}}]}));
    reply
  };
  let (f, id) = fixture("", respond, async |t| {
    let home = t.home_id.clone();
    source.set(t.note(&home, "Growth was 12%.", RelationshipToParent::Child).await).unwrap();
    let mut fields = recipe("Find the growth rate.", WorkAnswerType::Note, vec![]);
    fields.tools = vec!["infumap_data".to_owned()];
    work(t, &home, RelationshipToParent::Child, fields).await
  })
  .await;
  f.runner.spawn_loop();
  f.run(json!({ "ids": [id] })).await;
  f.settle().await;

  for activity in [false, true] {
    assert!(f.runner.read_log(&new_uid(), &id, activity).await.unwrap().is_none());
    assert!(f.runner.read_log(&f.user_id, source.get().unwrap(), activity).await.unwrap().is_none());
  }
  let raw = f.log(&id, false).await;
  assert_eq!(raw["outcome"], "done", "{raw}");
  assert_eq!(raw["exchanges"][0]["request"], f.bodies()[0]);
  assert!(raw["exchanges"][0].get("results").is_none());
  assert_eq!(raw["exchanges"][1]["request"]["messages"][0], f.bodies()[1]["messages"][3]);

  let activity = f.log(&id, true).await;
  assert!(!activity.to_string().contains("Find the growth rate."));
  let rounds = activity["rounds"].as_array().unwrap();
  assert_eq!(rounds.len(), 2);
  assert_eq!(rounds[0]["reasoning"], "Check the source.");
  let read = &rounds[0]["toolCalls"][0];
  assert_eq!(read["arguments"]["link"], format!("infumap://{}", source.get().unwrap()));
  assert!(read["resultPreview"]["text"].as_str().unwrap().contains("Growth was 12%."));
  let answer = &rounds[1]["toolCalls"][0];
  assert_eq!(answer["callId"], read["callId"]);
  assert_eq!(answer["arguments"]["text"], "12%");
  assert!(answer.get("resultPreview").is_none());
}

#[tokio::test]
async fn a_work_run_cannot_dispatch_an_unadvertised_workspace_write() {
  let respond = |_: &Value, before: usize| {
    if before == 0 {
      FakeReply::tool_call("infumap_add", &json!({"additions": []}))
    } else {
      FakeReply::tool_call("answer", &json!({"text":"Finished"}))
    }
  };
  let (f, id) = fixture("", respond, async |t| {
    let home = t.home_id.clone();
    let mut fields = recipe("Read only.", WorkAnswerType::Note, vec![]);
    fields.tools = vec!["infumap_data".to_owned()];
    work(t, &home, RelationshipToParent::Child, fields).await
  })
  .await;
  f.runner.spawn_loop();
  f.run(json!({"ids":[id]})).await;
  f.settle().await;

  let requests = f.bodies();
  let names = requests[0]["tools"]
    .as_array()
    .unwrap()
    .iter()
    .map(|t| t["function"]["name"].as_str().unwrap())
    .collect::<Vec<_>>();
  assert!(names.contains(&"infumap_search") && names.contains(&"infumap_get_fragment"));
  assert!(!names.iter().any(|name| crate::ai::write_contract::TOOLS.contains(name)));
  assert!(requests[1]["messages"].as_array().unwrap().iter().any(|message| {
    message["role"] == "tool" && message["content"] == "Tool 'infumap_add' is unavailable for this work item."
  }));
}

#[tokio::test]
async fn failed_stream_keeps_partial_reasoning_and_does_not_replace_the_answer() {
  let respond = |_: &Value, before: usize| {
    if before == 0 {
      return FakeReply::text("Earlier answer.");
    }
    FakeReply {
      chunks: vec![
        json!({"choices": [{"index": 0, "delta": {"reasoning_content": "Still thinking"}}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "length"}]}),
      ],
      gate: None,
    }
  };
  let (f, id) = fixture("", respond, async |t| {
    let home = t.home_id.clone();
    work(t, &home, RelationshipToParent::Child, recipe("Say.", WorkAnswerType::Note, vec![])).await
  })
  .await;
  f.runner.spawn_loop();
  for _ in 0..2 {
    f.run(json!({ "ids": [id] })).await;
    f.settle().await;
  }
  assert_eq!(f.answer(&id).await.as_deref(), Some("Earlier answer."));
  let raw = f.log(&id, false).await;
  assert_eq!(raw["exchanges"][0]["partial"], true);
  assert!(raw["exchanges"][0]["error"].as_str().unwrap().contains("context length"));
  let activity = f.log(&id, true).await;
  assert!(activity["outcome"].as_str().unwrap().starts_with("failed:"));
  assert_eq!(activity["rounds"][0]["reasoning"], "Still thinking");
  assert_eq!(activity["rounds"][0]["answer"], "");
}

#[tokio::test]
async fn plain_text_is_read_where_the_type_allows_and_asked_again_where_not() {
  let (f, (note, table)) = fixture(
    "",
    |_, _| FakeReply::text("<think>hm</think> It grew."),
    async |t| {
      let home = t.home_id.clone();
      // No model: the account's default, here the first provider's first model.
      let fields = WorkFields { model: None, ..recipe("Say.", WorkAnswerType::Note, vec![]) };
      let note = work(t, &home, RelationshipToParent::Child, fields).await;
      let fields = with_run(recipe("Tabulate.", WorkAnswerType::Table, vec![]), WorkStatus::Done);
      let table = work(t, &home, RelationshipToParent::Child, fields).await;
      let earlier = json!({ "columns": ["A"], "rows": [["earlier"]] });
      give_answer(&mut t.db, &table, WorkAnswerType::Table, earlier).await;
      (note, table)
    },
  )
  .await;
  f.runner.spawn_loop();
  assert_eq!(f.run(json!({ "ids": [note, table] })).await, 2);
  f.settle().await;

  let activity = f.log(&note, true).await;
  assert_eq!(activity["rounds"][0]["reasoning"], "hm");
  assert_eq!(activity["rounds"][0]["answer"], " It grew.");
  assert_eq!(f.log(&note, false).await["exchanges"][0]["reply"]["content"], "<think>hm</think> It grew.");
  let run = f.work_run(&note).await;
  assert_eq!(run.status, WorkStatus::Done);
  assert_eq!(f.answer(&note).await.as_deref(), Some("It grew."));
  // The default it ran on is recorded, though the work item names no model.
  assert_eq!(run.model, model());
  let run = f.work_run(&table).await;
  assert_eq!(run.status, WorkStatus::Failed);
  assert_eq!(
    run.error.as_deref(),
    Some("The answer can't be used, even after asking again:\n- Give the answer by calling `answer`, not as text.")
  );
  assert_eq!(f.answer(&table).await.as_deref(), Some("earlier"), "the earlier answer stays");
  assert_eq!(run.ran_at, Some(1));
  assert_eq!(run.model, None, "the earlier answer's model stays: it wasn't recorded");
  let bodies = f.bodies();
  assert_eq!(bodies.len(), 3);
  assert_eq!(bodies[1]["messages"][1]["content"], "There are no inputs.");
  // Asked again with its reply and what was wrong with it, as a user message, since it made no call.
  let retry = bodies[2]["messages"].as_array().unwrap();
  assert_eq!(retry.len(), 4);
  assert_eq!((&retry[2]["role"], &retry[2]["content"]), (&json!("assistant"), &json!("<think>hm</think> It grew.")));
  assert_eq!(retry[3]["role"], "user");
  assert!(retry[3]["content"].as_str().unwrap().contains("- Give the answer by calling `answer`, not as text."));
  let log = std::fs::read_to_string(last_run_log_path(&f.data_dir, &f.user_id, &table).unwrap()).unwrap();
  let log: Value = serde_json::from_str(&log).unwrap();
  assert_eq!(log["exchanges"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_refused_answer_is_sent_back_once_with_its_problems() {
  let respond = |_: &Value, before: usize| match before {
    0 => FakeReply::tool_call("answer", &json!({ "text": "- Carrot\n- Leek" })),
    _ => FakeReply::tool_call("answer", &json!({ "text": "Carrot and leek." })),
  };
  let (f, id) = fixture("", respond, async |t| {
    let home = t.home_id.clone();
    work(t, &home, RelationshipToParent::Child, recipe("Name two vegetables.", WorkAnswerType::Note, vec![])).await
  })
  .await;
  f.runner.spawn_loop();
  f.run(json!({ "ids": [id] })).await;
  f.settle().await;
  assert_eq!(f.work_run(&id).await.status, WorkStatus::Done);
  assert_eq!(f.answer(&id).await.as_deref(), Some("Carrot and leek."));
  let bodies = f.bodies();
  assert_eq!(bodies.len(), 2);
  // The problems go back as the call's result, after the call.
  let retry = bodies[1]["messages"].as_array().unwrap();
  assert_eq!(retry[2]["tool_calls"][0]["id"], "call-1");
  assert_eq!((&retry[3]["role"], &retry[3]["tool_call_id"]), (&json!("tool"), &json!("call-1")));
  assert!(retry[3]["content"].as_str().unwrap().starts_with("The answer can't be used:\n- text: "));
  let activity = f.log(&id, true).await;
  let rounds = &activity["rounds"];
  assert_eq!(rounds[0]["toolCalls"][0]["resultPreview"]["text"], retry[3]["content"]);
  assert_eq!(rounds[1]["number"], 2);
  assert_eq!(rounds[1]["toolCalls"][0]["arguments"]["text"], "Carrot and leek.");
}

#[tokio::test]
async fn not_relevant_removes_the_answer_and_another_type_replaces_it() {
  let respond = |_: &Value, before: usize| match before {
    0 => FakeReply::tool_call("answer", &json!({ "irrelevant": true, "text": "" })),
    _ => FakeReply::tool_call("answer", &json!({ "rating": 4 })),
  };
  let (f, id) = fixture("", respond, async |t| {
    let home = t.home_id.clone();
    let mut fields = recipe("Find the date.", WorkAnswerType::Note, vec![]);
    fields.answer.as_mut().unwrap().allow_irrelevant = true;
    let id = work(t, &home, RelationshipToParent::Child, with_run(fields, WorkStatus::Done)).await;
    give_note(&mut t.db, &id, "earlier").await;
    id
  })
  .await;
  f.runner.spawn_loop();
  f.run(json!({ "ids": [id] })).await;
  f.settle().await;
  assert_eq!(f.work_run(&id).await.status, WorkStatus::Irrelevant);
  assert_eq!(f.answer(&id).await, None);

  let earlier = {
    let mut db = f.db.lock().await;
    let mut item = db.item.get(&id).unwrap().clone();
    item.work.as_mut().unwrap().answer =
      Some(WorkAnswer { answer_type: WorkAnswerType::Rating, ..WorkAnswer::default() });
    db.item.update(&item).await.unwrap();
    drop(db);
    give_note(&mut *f.db.lock().await, &id, "earlier").await
  };
  f.run(json!({ "ids": [id] })).await;
  f.settle().await;
  assert_eq!(f.answer(&id).await.as_deref(), Some("rating 4"));
  assert_ne!(f.answer_id(&id).await.as_ref(), Some(&earlier));
  assert!(f.db.lock().await.item.get(&earlier).is_err());
}

#[tokio::test]
async fn a_work_item_waits_for_the_work_items_it_reads() {
  let respond = |body: &Value, before: usize| {
    let system = body["messages"][0]["content"].as_str().unwrap();
    let answer = if system.starts_with("Summarize") { "summary" } else { "the answer" };
    assert!(before < 2);
    FakeReply::tool_call("answer", &json!({ "text": answer }))
  };
  let (f, (question, summary)) = fixture("", respond, async |t| {
    let home = t.home_id.clone();
    let question = work(t, &home, RelationshipToParent::Child, recipe("Answer.", WorkAnswerType::Note, vec![])).await;
    let inputs = vec![WorkInput::Item(question.clone())];
    let summary = work(t, &home, RelationshipToParent::Child, recipe("Summarize.", WorkAnswerType::Note, inputs)).await;
    (question, summary)
  })
  .await;
  // Queued before what it reads, and with one slot.
  assert_eq!(f.run(json!({ "ids": [summary, question] })).await, 2);
  f.runner.spawn_loop();
  f.settle().await;

  let bodies = f.bodies();
  assert!(bodies[0]["messages"][0]["content"].as_str().unwrap().starts_with("Answer."));
  assert!(bodies[1]["messages"][1]["content"].as_str().unwrap().contains("the answer"));
  assert_eq!(f.answer(&summary).await.as_deref(), Some("summary"));
  // The answer it read is recorded as of after that answer was written.
  let db = f.db.lock().await;
  assert!(!is_stale(&db, db.item.get(&summary).unwrap()));
  assert!(db.item.get(&question).is_ok());
}

#[tokio::test]
async fn two_work_items_reading_each_other_still_run() {
  let (f, (a, b)) = fixture("", answer(json!({ "text": "x" })), async |t| {
    let home = t.home_id.clone();
    let a = work(t, &home, RelationshipToParent::Child, recipe("A.", WorkAnswerType::Note, vec![])).await;
    // B has an earlier answer, so A, which goes first to break the cycle, has something to read.
    let fields = recipe("B.", WorkAnswerType::Note, vec![WorkInput::Item(a.clone())]);
    let b = work(t, &home, RelationshipToParent::Child, with_run(fields, WorkStatus::Done)).await;
    give_note(&mut t.db, &b, "earlier").await;
    (a, b)
  })
  .await;
  {
    let mut db = f.db.lock().await;
    let mut item = db.item.get(&a).unwrap().clone();
    item.work.as_mut().unwrap().inputs = Some(vec![WorkInput::Item(b.clone())]);
    db.item.update(&item).await.unwrap();
  }
  f.runner.spawn_loop();
  assert_eq!(f.run(json!({ "ids": [a, b] })).await, 2);
  f.settle().await;
  assert_eq!(f.work_run(&a).await.status, WorkStatus::Done);
  assert_eq!(f.work_run(&b).await.status, WorkStatus::Done);
  let bodies = f.bodies();
  assert!(bodies[0]["messages"][0]["content"].as_str().unwrap().starts_with("A."));
  assert!(bodies[0]["messages"][1]["content"].as_str().unwrap().contains("earlier"));
}

#[tokio::test]
async fn cancelling_a_running_work_item_keeps_its_earlier_answer() {
  let respond = |_: &Value, _: usize| FakeReply { gate: Some(Arc::default()), ..FakeReply::text("late") };
  let (f, id) = fixture("", respond, async |t| {
    let home = t.home_id.clone();
    let fields = with_run(recipe("Say.", WorkAnswerType::Note, vec![]), WorkStatus::Done);
    let id = work(t, &home, RelationshipToParent::Child, fields).await;
    give_note(&mut t.db, &id, "earlier").await;
    id
  })
  .await;
  f.runner.spawn_loop();
  f.run(json!({ "ids": [id] })).await;
  f.wait_for_status(&id, WorkStatus::Running).await;
  while f.bodies().is_empty() {
    tokio::time::sleep(Duration::from_millis(10)).await;
  }

  let raw = f.log(&id, false).await;
  assert_eq!(raw["exchanges"][0]["request"], f.bodies()[0]);
  assert_eq!(raw["outcome"], "running");
  assert!(raw["finishedAt"].is_null());
  assert!(f.runner.read_log(&new_uid(), &id, false).await.unwrap().is_none());
  assert!(f.log(&id, true).await["rounds"].as_array().unwrap().is_empty());

  let json = json!({ "ids": [id] }).to_string();
  let response = handle_cancel_work_items(&f.db, &f.runner, &json, &session(&f.user_id)).await.unwrap().unwrap();
  assert_eq!(serde_json::from_str::<Value>(&response).unwrap()["count"], 1);
  f.settle().await;
  let run = f.work_run(&id).await;
  assert_eq!(run.status, WorkStatus::Failed);
  assert_eq!(run.error.as_deref(), Some("Cancelled."));
  assert_eq!(f.answer(&id).await.as_deref(), Some("earlier"));
  assert!(f.runner.read_log(&f.user_id, &id, true).await.unwrap().is_none());
  assert!(!last_run_log_path(&f.data_dir, &f.user_id, &id).unwrap().exists());
}

#[tokio::test]
async fn a_restart_queues_what_was_running() {
  let (f, (running, queued, done, untracked, batch_id)) = fixture("", answer(json!({ "text": "x" })), async |t| {
    let home = t.home_id.clone();
    let fields = || recipe("Say.", WorkAnswerType::Note, vec![]);
    let running = work(t, &home, RelationshipToParent::Child, with_run(fields(), WorkStatus::Running)).await;
    let queued = work(t, &home, RelationshipToParent::Child, with_run(fields(), WorkStatus::Queued)).await;
    let done = work(t, &home, RelationshipToParent::Child, with_run(fields(), WorkStatus::Done)).await;
    let batch_id = new_uid();
    for id in [&running, &queued] {
      let mut item = t.db.item.get(id).unwrap().clone();
      item.work_execution = Some(Box::new(WorkExecution::Owner { batch_id: batch_id.clone() }));
      t.db.item.update(&item).await.unwrap();
    }
    let untracked = work(t, &home, RelationshipToParent::Child, with_run(fields(), WorkStatus::Queued)).await;
    give_note(&mut t.db, &done, "old").await;
    (running, queued, done, untracked, batch_id)
  })
  .await;
  assert_eq!(f.runner.recover().await.unwrap(), 2);
  let recovered = f.sync(session(&f.user_id)).await;
  let batches = recovered["workBatches"].as_array().unwrap();
  assert_eq!(batches.len(), 1);
  assert_eq!(batches[0]["batchId"], batch_id);
  assert_eq!(batches[0]["queued"], 2);
  assert_eq!(batches[0]["running"], 0);
  let refused = f.work_run(&untracked).await;
  assert_eq!(refused.status, WorkStatus::Failed);
  assert!(refused.error.unwrap().contains("access tracking"));
  assert_eq!(f.work_run(&running).await.status, WorkStatus::Queued);
  f.runner.spawn_loop();
  f.settle().await;
  assert_eq!(f.work_run(&running).await.status, WorkStatus::Done);
  assert_eq!(f.work_run(&queued).await.status, WorkStatus::Done);
  assert_eq!(f.answer(&done).await.as_deref(), Some("old"));
  assert_eq!(f.bodies().len(), 2);
}

#[tokio::test]
async fn failures_before_the_request_say_why_and_send_nothing() {
  let (f, (valid, broken, no_instruction, left_out)) = fixture("", answer(json!({ "text": "x" })), async |t| {
    let home = t.home_id.clone();
    let note = t.note(&home, "A readable note.", RelationshipToParent::Child).await;
    let fields = recipe("Say.", WorkAnswerType::Note, vec![WorkInput::Item(note)]);
    let valid = work(t, &home, RelationshipToParent::Child, fields).await;
    let missing = WorkFields { archetype_id: Some(new_uid()), ..WorkFields::default() };
    let broken = work(t, &home, RelationshipToParent::Child, missing).await;
    let no_instruction = work(t, &home, RelationshipToParent::Child, WorkFields::default()).await;
    let unrun = work(t, &home, RelationshipToParent::Child, WorkFields::default()).await;
    let fields = recipe("Sum.", WorkAnswerType::Note, vec![WorkInput::Item(unrun)]);
    let left_out = work(t, &home, RelationshipToParent::Child, fields).await;
    (valid, broken, no_instruction, left_out)
  })
  .await;
  f.runner.spawn_loop();
  let request = json!({"ids": [valid, broken]}).to_string();
  let error = handle_run_work_items(&f.db, &f.runner, &request, &session(&f.user_id)).await.unwrap_err();
  assert!(error.message().contains("is missing"), "{error}");
  assert!(!f.runner.busy());
  assert!(f.db.lock().await.item.get(&valid).unwrap().work.as_ref().unwrap().run.is_none());
  f.run(json!({ "ids": [no_instruction, left_out] })).await;
  f.settle().await;
  let error = |run: WorkRun| {
    assert_eq!(run.status, WorkStatus::Failed);
    run.error.unwrap()
  };
  assert_eq!(error(f.work_run(&no_instruction).await), "There is no instruction.");
  assert!(error(f.work_run(&left_out).await).starts_with("Nothing to read: every input was left out."));
  assert!(f.bodies().is_empty());
}

#[tokio::test]
async fn running_a_container_queues_the_unrun_work_items_under_it() {
  let (f, (page, done, cell, nested)) = fixture("", answer(json!({ "text": "x" })), async |t| {
    let home = t.home_id.clone();
    let page = t.page(&home, "Filings").await;
    let fields = || recipe("Say.", WorkAnswerType::Note, vec![]);
    let done = work(t, &page, RelationshipToParent::Child, with_run(fields(), WorkStatus::Done)).await;
    let filing = t.note(&page, "Filing", RelationshipToParent::Child).await;
    let cell = work(t, &filing, RelationshipToParent::Attachment, fields()).await;
    let inner = t.page(&page, "2024").await;
    let nested = work(t, &inner, RelationshipToParent::Child, fields()).await;
    work(t, &home, RelationshipToParent::Child, fields()).await;
    (page, done, cell, nested)
  })
  .await;
  assert_eq!(f.run(json!({ "containerId": page })).await, 2);
  assert_eq!(f.work_run(&cell).await.status, WorkStatus::Queued);
  assert_eq!(f.work_run(&nested).await.status, WorkStatus::Queued);
  assert_eq!(f.work_run(&done).await.status, WorkStatus::Done);
  let batch = f.execution(&cell).await.unwrap();
  assert!(matches!(&batch, WorkExecution::Owner { batch_id } if is_uid(batch_id)));
  assert_eq!(f.execution(&nested).await.unwrap(), batch);
  // Already queued: left as it is.
  assert_eq!(f.run(json!({ "ids": [cell] })).await, 0);
  assert_eq!(f.execution(&cell).await.unwrap(), batch);

  let json = json!({ "containerId": page }).to_string();
  let response = handle_cancel_work_items(&f.db, &f.runner, &json, &session(&f.user_id)).await.unwrap().unwrap();
  assert_eq!(serde_json::from_str::<Value>(&response).unwrap()["count"], 2);
  assert!(!f.runner.busy());
  assert!(f.execution(&cell).await.is_none());
  assert_eq!(f.run(json!({ "ids": [cell] })).await, 1);
  assert_ne!(f.execution(&cell).await.unwrap(), batch);

  let json = json!({ "ids": [page] }).to_string();
  assert!(handle_run_work_items(&f.db, &f.runner, &json, &session(&f.user_id)).await.is_err());
}

#[tokio::test]
async fn running_stale_under_a_container_queues_only_the_stale_ones() {
  let (f, (page, filing, edited, untouched)) = fixture("", answer(json!({ "text": "x" })), async |t| {
    let home = t.home_id.clone();
    let page = t.page(&home, "Filings").await;
    let filing = t.note(&page, "Revenue grew 12%.", RelationshipToParent::Child).await;
    let other = t.note(&page, "Costs fell.", RelationshipToParent::Child).await;
    let fields = || recipe("Ask.", WorkAnswerType::Note, vec![WorkInput::Attached]);
    let edited = work(t, &filing, RelationshipToParent::Attachment, fields()).await;
    let untouched = work(t, &other, RelationshipToParent::Attachment, fields()).await;
    work(t, &page, RelationshipToParent::Child, recipe("Say.", WorkAnswerType::Note, vec![])).await;
    (page, filing, edited, untouched)
  })
  .await;
  f.runner.spawn_loop();
  assert_eq!(f.run(json!({ "ids": [edited, untouched] })).await, 2);
  f.settle().await;
  {
    let mut db = f.db.lock().await;
    let mut item = db.item.get(&filing).unwrap().clone();
    item.title = Some("Revenue grew 15%.".to_owned());
    db.item.update(&item).await.unwrap();
  }
  // The one never run isn't stale: Run picks that.
  assert_eq!(f.run(json!({ "containerId": page, "stale": true })).await, 1);
  f.settle().await;
  assert_eq!(f.bodies().len(), 3);
  assert!(f.bodies()[2]["messages"][1]["content"].as_str().unwrap().contains("15%"));
  assert_eq!(f.work_run(&untouched).await.status, WorkStatus::Done);
  assert_eq!(f.run(json!({ "containerId": page, "stale": true })).await, 0);

  let json = json!({ "ids": [edited], "stale": true }).to_string();
  assert!(handle_run_work_items(&f.db, &f.runner, &json, &session(&f.user_id)).await.is_err());
}

#[tokio::test]
async fn running_a_recipe_queues_its_work_items_outside_the_trash() {
  let (f, (base, unrun, attached, failed, done, trashed)) = fixture("", answer(json!({ "text": "x" })), async |t| {
    let home = t.home_id.clone();
    let trash = t.trash_id.clone();
    let base = WorkFields { recipe: true, ..recipe("Say.", WorkAnswerType::Note, vec![]) };
    let base = work(t, &home, RelationshipToParent::Child, base).await;
    let inherits = || WorkFields { archetype_id: Some(base.clone()), ..WorkFields::default() };
    let unrun = work(t, &home, RelationshipToParent::Child, inherits()).await;
    let row = t.note(&home, "Filing", RelationshipToParent::Child).await;
    let attached = work(t, &row, RelationshipToParent::Attachment, inherits()).await;
    let failed = work(t, &home, RelationshipToParent::Child, with_run(inherits(), WorkStatus::Failed)).await;
    let done = work(t, &home, RelationshipToParent::Child, with_run(inherits(), WorkStatus::Done)).await;
    let trashed = work(t, &trash, RelationshipToParent::Child, inherits()).await;
    (base, unrun, attached, failed, done, trashed)
  })
  .await;
  assert_eq!(f.run(json!({ "recipeId": base, "failed": true })).await, 1);
  assert_eq!(f.work_run(&failed).await.status, WorkStatus::Queued);
  assert_eq!(f.run(json!({ "recipeId": base })).await, 2);
  assert_eq!(f.work_run(&unrun).await.status, WorkStatus::Queued);
  assert_eq!(f.work_run(&attached).await.status, WorkStatus::Queued);
  assert_eq!(f.work_run(&done).await.status, WorkStatus::Done);
  assert!(f.db.lock().await.item.get(&trashed).unwrap().work.as_ref().unwrap().run.is_none());

  for request in [json!({ "recipeId": unrun }), json!({ "recipeId": base, "stale": true, "failed": true })] {
    let json = request.to_string();
    assert!(handle_run_work_items(&f.db, &f.runner, &json, &session(&f.user_id)).await.is_err());
  }
}

#[tokio::test]
async fn deleting_a_work_item_removes_its_last_run_log() {
  let (f, id) = fixture("", answer(json!({ "text": "x" })), async |t| {
    let home = t.home_id.clone();
    work(t, &home, RelationshipToParent::Child, recipe("Say.", WorkAnswerType::Note, vec![])).await
  })
  .await;
  f.runner.spawn_loop();
  f.run(json!({ "ids": [id] })).await;
  f.settle().await;
  let path = last_run_log_path(&f.data_dir, &f.user_id, &id).unwrap();
  assert!(path.exists());
  let item = f.db.lock().await.item.get(&id).unwrap().clone();
  delete_last_run_log(&f.data_dir, &f.user_id, &item).await;
  assert!(!path.exists());
}

#[tokio::test]
async fn a_new_table_answer_gives_the_work_item_its_height_and_a_rerun_leaves_it() {
  let respond = |_: &Value, before: usize| match before {
    0 => FakeReply::tool_call("answer", &json!({ "columns": ["Vegetable"], "rows": [["Carrot"], ["Leek"]] })),
    _ => FakeReply::tool_call("answer", &json!({ "columns": ["Vegetable"], "rows": [["Carrot"], ["Leek"], ["Kale"]] })),
  };
  let (f, id) = fixture("", respond, async |t| {
    let home = t.home_id.clone();
    work(t, &home, RelationshipToParent::Child, recipe("List vegetables.", WorkAnswerType::Table, vec![])).await
  })
  .await;
  f.runner.spawn_loop();
  let height = async || f.db.lock().await.item.get(&id).unwrap().spatial_height_gr;
  assert_eq!(height().await, None);

  f.run(json!({ "ids": [id] })).await;
  f.settle().await;
  let answer_id = f.answer_id(&id).await.unwrap();
  let answer_height = f.db.lock().await.item.get(&answer_id).unwrap().spatial_height_gr;
  assert_eq!(answer_height, Some(4 * GRID_SIZE), "the title line, the header and two rows");
  assert_eq!(height().await, answer_height);

  // Resized, then run again: the answer is kept, and so is the height it was given.
  {
    let mut db = f.db.lock().await;
    let mut item = db.item.get(&id).unwrap().clone();
    item.spatial_height_gr = Some(8 * GRID_SIZE);
    db.item.update(&item).await.unwrap();
  }
  f.run(json!({ "ids": [id] })).await;
  f.settle().await;
  assert_eq!(f.answer_id(&id).await, Some(answer_id));
  assert_eq!(height().await, Some(8 * GRID_SIZE));
}

#[tokio::test]
async fn markdown_reruns_replace_the_object_and_detach_preserves_the_work_link() {
  use super::super::workspace_tools::item_full_text;
  use crate::ai::fragment::sources::read_local_text_copy;
  const FIRST: &str = "    indented code\n\nAn earlier version.  \n";
  const SECOND: &str = "# Report\n\n| Year | Sales |\n| --- | --- |\n| 2026 | €42 |\n\n    code\n";
  let (f, id) = fixture(
    "",
    |_, n| match n {
      0 => FakeReply::text(FIRST),
      1 => FakeReply::tool_call("answer", &json!({"text": SECOND})),
      _ => FakeReply::tool_call("answer", &json!({"text": "  "})),
    },
    async |t| {
      let home = t.home_id.clone();
      work(t, &home, RelationshipToParent::Child, recipe("Write a report.", WorkAnswerType::Markdown, vec![])).await
    },
  )
  .await;
  let key = f.db.lock().await.user.get(&f.user_id).unwrap().object_encryption_key.clone();
  let access = Access { user_id: &f.user_id, scope: None, granted: None };
  f.runner.spawn_loop();
  let mut previous = None;
  for (expected, status) in [(FIRST, WorkStatus::Done), (SECOND, WorkStatus::Done), (SECOND, WorkStatus::Failed)] {
    assert_eq!(f.run(json!({"ids":[id]})).await, 1);
    f.settle().await;
    let run = f.work_run(&id).await;
    assert_eq!(run.status, status, "{:?}", run.error);
    let doc = f.answer_id(&id).await.unwrap();
    let input = item_full_text(&f.db, f.store.clone(), &access, &id).await.unwrap();
    assert_eq!(input.item_id, id);
    assert_eq!(input.text, expected);
    assert_eq!(object::get(f.store.clone(), f.user_id.clone(), doc.clone(), &key).await.unwrap(), expected.as_bytes());
    if let Some(old) = previous {
      if status == WorkStatus::Failed {
        assert_eq!(doc, old);
      } else {
        assert_ne!(doc, old);
        assert!(object::get(f.store.clone(), f.user_id.clone(), old, &key).await.is_err());
      }
    }
    previous = Some(doc);
  }
  // The read tool uses stored fragments, while downstream inputs read the whole document.
  let doc = f.db.lock().await.item.get(previous.as_ref().unwrap()).unwrap().clone();
  crate::ai::document_pipeline::process_queued_fragments_for_test(f.db.clone(), f.store.clone(), async {
    crate::ai::document_pipeline::enqueue_document_fragment_item_if_active(&doc);
  })
  .await;
  use super::super::workspace_tools::read;
  let fragment =
    read::execute(&f.db, &access, read::GET_FRAGMENT, &json!({"link":format!("infumap://{id}")})).await.unwrap();
  assert!(fragment.text.contains("€42") && fragment.text.contains(&id), "{}", fragment.text);
  let request = json!({"id": id}).to_string();
  let result = handle_detach_work_item_result(&f.db, &f.store, &request, &session(&f.user_id)).await.unwrap().unwrap();
  assert_eq!(serde_json::from_str::<Value>(&result).unwrap()["item"]["id"], id);
  let item = f.db.lock().await.item.get(&id).unwrap().clone();
  assert_eq!(item.item_type, ItemType::Text);
  assert_eq!(item.title.as_deref(), Some("Report.md"));
  assert_eq!(read_local_text_copy(&f.data_dir, &item).await.unwrap().unwrap(), SECOND.as_bytes());
  assert_eq!(object::get(f.store.clone(), f.user_id.clone(), id, &key).await.unwrap(), SECOND.as_bytes());
  assert!(object::get(f.store.clone(), f.user_id.clone(), previous.unwrap(), &key).await.is_err());
}

#[tokio::test]
async fn bulk_detach_does_not_publish_partial_markdown_when_an_object_is_missing() {
  let (f, ids) = fixture("", answer(json!({"text": "# Findings\n\n- One"})), async |t| {
    let row = t.note(&t.home_id.clone(), "Source", RelationshipToParent::Child).await;
    let mut ids = Vec::new();
    for _ in 0..2 {
      let fields = recipe("Summarize", WorkAnswerType::Markdown, vec![]);
      ids.push(work(t, &row, RelationshipToParent::Attachment, fields).await);
    }
    ids.sort();
    ids
  })
  .await;
  f.runner.spawn_loop();
  assert_eq!(f.run(json!({"ids": ids})).await, 2);
  f.settle().await;
  let key = f.db.lock().await.user.get(&f.user_id).unwrap().object_encryption_key.clone();
  let last = f.answer_id(&ids[1]).await.unwrap();
  let bytes = object::get(f.store.clone(), f.user_id.clone(), last.clone(), &key).await.unwrap();
  object::delete(f.store.clone(), &f.user_id, &last).await.unwrap();
  let request = json!({"ids": ids}).to_string();
  assert!(handle_detach_work_items(&f.db, Some(&f.store), &request, &session(&f.user_id)).await.is_err());
  assert!(object::get(f.store.clone(), f.user_id.clone(), ids[0].clone(), &key).await.is_err());
  assert!(f.answer_id(&ids[0]).await.is_some());
  object::put(f.store.clone(), &f.user_id, &last, &bytes, &key).await.unwrap();
  let result = handle_detach_work_items(&f.db, Some(&f.store), &request, &session(&f.user_id)).await.unwrap().unwrap();
  assert_eq!(serde_json::from_str::<Value>(&result).unwrap()["detached"], 2);
  for id in ids {
    assert_eq!(object::get(f.store.clone(), f.user_id.clone(), id, &key).await.unwrap(), bytes);
  }
}

#[tokio::test]
async fn an_irrelevant_rerun_removes_the_markdown_original_and_local_copy() {
  use crate::ai::fragment::sources::read_local_text_copy;
  let (f, id) = fixture(
    "",
    |_, n| FakeReply::tool_call("answer", &json!({"irrelevant": n > 0, "text": if n == 0 { "# Example" } else { "" }})),
    async |t| {
      let mut fields = recipe("Summarize the findings.", WorkAnswerType::Markdown, vec![]);
      fields.answer.as_mut().unwrap().allow_irrelevant = true;
      work(t, &t.home_id.clone(), RelationshipToParent::Child, fields).await
    },
  )
  .await;
  f.runner.spawn_loop();
  f.run(json!({"ids": [id]})).await;
  f.settle().await;
  let doc_id = f.answer_id(&id).await.unwrap();
  let doc = f.db.lock().await.item.get(&doc_id).unwrap().clone();
  assert!(read_local_text_copy(&f.data_dir, &doc).await.unwrap().is_some());
  f.run(json!({"ids": [id]})).await;
  f.settle().await;
  assert_eq!(f.work_run(&id).await.status, WorkStatus::Irrelevant);
  assert!(f.answer_id(&id).await.is_none());
  assert!(read_local_text_copy(&f.data_dir, &doc).await.unwrap().is_none());
  let key = f.db.lock().await.user.get(&f.user_id).unwrap().object_encryption_key.clone();
  assert!(object::get(f.store.clone(), f.user_id.clone(), doc_id, &key).await.is_err());
}

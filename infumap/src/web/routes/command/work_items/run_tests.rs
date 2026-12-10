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

use std::sync::Mutex;
use std::time::Duration;

use infusdk::item::work::{WorkFields, WorkModel, WorkResult, WorkRun, WorkShape, WorkShapeKind, WorkStatus};
use infusdk::item::{Item, RelationshipToParent};
use infusdk::util::geometry::{GRID_SIZE, Vector};
use infusdk::util::uid::new_uid;
use serde_json::json;

use super::super::chat::test_model_server::{FakeReply, fake_model_server_with};
use super::super::scope::test_db::{TempDir, TestDb};
use super::runner::last_run_log_path;
use super::*;

struct Fixture {
  db: Arc<tokio::sync::Mutex<Db>>,
  runner: Arc<WorkRunner>,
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
  let toml = format!("{settings}\n[[chat_providers]]\nid = \"test\"\nurl = \"{base_url}\"\ndiscover_models = false");
  let builder = config::Config::builder().add_source(config::File::from_str(&toml, config::FileFormat::Toml));
  let config = Arc::new(crate::setup::add_config_defaults(builder).unwrap().build().unwrap());
  let data_dir = t.db.item.data_dir().to_owned();
  let object_store =
    object::new(&data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None)
      .unwrap();
  let db = Arc::new(tokio::sync::Mutex::new(t.db));
  let runner = WorkRunner::new(config, db.clone(), object_store).unwrap();
  let fixture = Fixture { db, runner, bodies, user_id: t.user_id, data_dir, _dir: t.dir };
  (fixture, built)
}

fn model() -> Option<WorkModel> {
  // A provider that doesn't list its models has one, named "default".
  Some(WorkModel { backend: "test".to_owned(), model: "default".to_owned(), reasoning_effort: None })
}

fn recipe(instruction: &str, kind: WorkShapeKind, inputs: Vec<WorkInput>) -> WorkFields {
  WorkFields {
    instruction: Some(instruction.to_owned()),
    shape: Some(WorkShape { kind, allow_irrelevant: false }),
    inputs: Some(inputs),
    model: model(),
    ..WorkFields::default()
  }
}

fn with_run(fields: WorkFields, status: WorkStatus, result: Option<WorkResult>) -> WorkFields {
  WorkFields {
    run: Some(WorkRun { status, result, error: None, ran_at: Some(1), ran_with: None, recipe: None }),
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
  async fn run(&self, request: Value) -> usize {
    let json = request.to_string();
    let response = handle_run_work_items(&self.db, &self.runner, &json, &session(&self.user_id)).await.unwrap();
    serde_json::from_str::<Value>(&response.unwrap()).unwrap()["count"].as_u64().unwrap() as usize
  }

  async fn work_run(&self, id: &Uid) -> WorkRun {
    self.db.lock().await.item.get(id).unwrap().work.clone().unwrap().run.unwrap()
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
async fn a_queued_work_item_runs_and_records_its_answer() {
  let (f, (filing, cell)) = fixture("", answer(json!({ "answer": ["Why?", "How much?"] })), async |t| {
    let home = t.home_id.clone();
    let filing = t.note(&home, "Revenue grew 12%.", RelationshipToParent::Child).await;
    let fields = recipe("Ask questions about the filing.", WorkShapeKind::List, vec![WorkInput::Attached]);
    let cell = work(t, &filing, RelationshipToParent::Attachment, fields).await;
    (filing, cell)
  })
  .await;
  f.runner.spawn_loop();
  assert_eq!(f.run(json!({ "ids": [cell] })).await, 1);
  f.settle().await;

  let run = f.work_run(&cell).await;
  assert_eq!(run.status, WorkStatus::Done, "{:?}", run.error);
  assert_eq!(run.result, Some(WorkResult::List(vec!["Why?".to_owned(), "How much?".to_owned()])));
  let ran_with = run.ran_with.unwrap();
  assert_eq!(ran_with.iter().map(|read| &read.id).collect::<Vec<_>>(), vec![&filing]);
  assert!(ran_with[0].stamp.is_some() && run.recipe.is_some());
  assert!(run.ran_at.is_some());
  {
    let db = f.db.lock().await;
    assert!(!is_stale(&db, db.item.get(&cell).unwrap()));
  }

  let bodies = f.bodies();
  assert_eq!(bodies.len(), 1);
  assert_eq!(bodies[0]["tool_choice"], "required");
  assert_eq!(bodies[0]["tools"][0]["function"]["name"], "answer");
  assert_eq!(bodies[0]["tools"][0]["function"]["parameters"]["properties"]["answer"]["type"], "array");
  assert_eq!(bodies[0]["messages"][0]["role"], "system");
  assert!(bodies[0]["messages"][0]["content"].as_str().unwrap().starts_with("Ask questions about the filing."));
  assert!(bodies[0]["messages"][1]["content"].as_str().unwrap().contains("Revenue grew 12%."));

  let log = std::fs::read_to_string(last_run_log_path(&f.data_dir, &f.user_id, &cell).unwrap()).unwrap();
  let log: Value = serde_json::from_str(&log).unwrap();
  assert_eq!(log["outcome"], "done");
  assert_eq!(log["request"]["tool_choice"], "required");
  assert!(log["reply"]["tool_calls"].is_array());

  // Run again: it's queued afresh, and the answer shown stays while it waits.
  assert_eq!(f.run(json!({ "ids": [cell] })).await, 1);
  f.settle().await;
  assert_eq!(f.bodies().len(), 2);
}

#[tokio::test]
async fn plain_text_answers_a_text_shape_and_fails_any_other() {
  let (f, (text, list)) = fixture(
    "",
    |_, _| FakeReply::text("<think>hm</think> It grew."),
    async |t| {
      let home = t.home_id.clone();
      // No model: the account's default, here the first provider's first model.
      let fields = WorkFields { model: None, ..recipe("Say.", WorkShapeKind::Text, vec![]) };
      let text = work(t, &home, RelationshipToParent::Child, fields).await;
      let earlier = Some(WorkResult::List(vec!["earlier".to_owned()]));
      let fields = with_run(recipe("List.", WorkShapeKind::List, vec![]), WorkStatus::Done, earlier);
      let list = work(t, &home, RelationshipToParent::Child, fields).await;
      (text, list)
    },
  )
  .await;
  f.runner.spawn_loop();
  assert_eq!(f.run(json!({ "ids": [text, list] })).await, 2);
  f.settle().await;

  let run = f.work_run(&text).await;
  assert_eq!((run.status, run.result), (WorkStatus::Done, Some(WorkResult::Text("It grew.".to_owned()))));
  let run = f.work_run(&list).await;
  assert_eq!(run.status, WorkStatus::Failed);
  assert_eq!(run.error.as_deref(), Some("No structured answer: the model replied in plain text."));
  assert_eq!(run.result, Some(WorkResult::List(vec!["earlier".to_owned()])), "the earlier answer stays");
  assert_eq!(run.ran_at, Some(1));
  assert_eq!(f.bodies()[1]["messages"][1]["content"], "There are no inputs.");
}

#[tokio::test]
async fn a_work_item_waits_for_the_work_items_it_reads() {
  let respond = |body: &Value, before: usize| {
    let system = body["messages"][0]["content"].as_str().unwrap();
    let answer = if system.starts_with("Summarize") { "summary" } else { "the answer" };
    assert!(before < 2);
    FakeReply::tool_call("answer", &json!({ "answer": answer }))
  };
  let (f, (question, summary)) = fixture("", respond, async |t| {
    let home = t.home_id.clone();
    let question = work(t, &home, RelationshipToParent::Child, recipe("Answer.", WorkShapeKind::Text, vec![])).await;
    let inputs = vec![WorkInput::Item(question.clone())];
    let summary = work(t, &home, RelationshipToParent::Child, recipe("Summarize.", WorkShapeKind::Text, inputs)).await;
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
  assert_eq!(f.work_run(&summary).await.result, Some(WorkResult::Text("summary".to_owned())));
  // The answer it read is recorded as of after that answer was written.
  let db = f.db.lock().await;
  assert!(!is_stale(&db, db.item.get(&summary).unwrap()));
  assert!(db.item.get(&question).is_ok());
}

#[tokio::test]
async fn two_work_items_reading_each_other_still_run() {
  let (f, (a, b)) = fixture("", answer(json!({ "answer": "x" })), async |t| {
    let home = t.home_id.clone();
    let a = work(t, &home, RelationshipToParent::Child, recipe("A.", WorkShapeKind::Text, vec![])).await;
    // B has an earlier answer, so A, which goes first to break the cycle, has something to read.
    let fields = recipe("B.", WorkShapeKind::Text, vec![WorkInput::Item(a.clone())]);
    let earlier = Some(WorkResult::Text("earlier".to_owned()));
    let b = work(t, &home, RelationshipToParent::Child, with_run(fields, WorkStatus::Done, earlier)).await;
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
  let respond = |_: &Value, _: usize| FakeReply { delay: Duration::from_secs(30), ..FakeReply::text("late") };
  let (f, id) = fixture("", respond, async |t| {
    let home = t.home_id.clone();
    let earlier = Some(WorkResult::Text("earlier".to_owned()));
    let fields = with_run(recipe("Say.", WorkShapeKind::Text, vec![]), WorkStatus::Done, earlier);
    work(t, &home, RelationshipToParent::Child, fields).await
  })
  .await;
  f.runner.spawn_loop();
  f.run(json!({ "ids": [id] })).await;
  f.wait_for_status(&id, WorkStatus::Running).await;
  while f.bodies().is_empty() {
    tokio::time::sleep(Duration::from_millis(10)).await;
  }

  let json = json!({ "ids": [id] }).to_string();
  let response = handle_cancel_work_items(&f.db, &f.runner, &json, &session(&f.user_id)).await.unwrap().unwrap();
  assert_eq!(serde_json::from_str::<Value>(&response).unwrap()["count"], 1);
  f.settle().await;
  let run = f.work_run(&id).await;
  assert_eq!(run.status, WorkStatus::Failed);
  assert_eq!(run.error.as_deref(), Some("Cancelled."));
  assert_eq!(run.result, Some(WorkResult::Text("earlier".to_owned())));
  assert!(!last_run_log_path(&f.data_dir, &f.user_id, &id).unwrap().exists());
}

#[tokio::test]
async fn a_restart_queues_what_was_running() {
  let (f, (running, queued, done)) = fixture("", answer(json!({ "answer": "x" })), async |t| {
    let home = t.home_id.clone();
    let fields = || recipe("Say.", WorkShapeKind::Text, vec![]);
    let running = work(t, &home, RelationshipToParent::Child, with_run(fields(), WorkStatus::Running, None)).await;
    let queued = work(t, &home, RelationshipToParent::Child, with_run(fields(), WorkStatus::Queued, None)).await;
    let done = Some(WorkResult::Text("old".to_owned()));
    let done = work(t, &home, RelationshipToParent::Child, with_run(fields(), WorkStatus::Done, done)).await;
    (running, queued, done)
  })
  .await;
  assert_eq!(f.runner.recover().await.unwrap(), 2);
  assert_eq!(f.work_run(&running).await.status, WorkStatus::Queued);
  f.runner.spawn_loop();
  f.settle().await;
  assert_eq!(f.work_run(&running).await.status, WorkStatus::Done);
  assert_eq!(f.work_run(&queued).await.status, WorkStatus::Done);
  assert_eq!(f.work_run(&done).await.result, Some(WorkResult::Text("old".to_owned())));
  assert_eq!(f.bodies().len(), 2);
}

#[tokio::test]
async fn failures_before_the_request_say_why_and_send_nothing() {
  let (f, (too_large, broken, no_instruction, left_out)) =
    fixture("work_item_input_tokens = 5", answer(json!({ "answer": "x" })), async |t| {
      let home = t.home_id.clone();
      let note = t.note(&home, "A note much longer than twenty characters.", RelationshipToParent::Child).await;
      let fields = recipe("Say.", WorkShapeKind::Text, vec![WorkInput::Item(note)]);
      let too_large = work(t, &home, RelationshipToParent::Child, fields).await;
      let missing = WorkFields { archetype_id: Some(new_uid()), ..WorkFields::default() };
      let broken = work(t, &home, RelationshipToParent::Child, missing).await;
      let no_instruction = work(t, &home, RelationshipToParent::Child, WorkFields::default()).await;
      let unrun = work(t, &home, RelationshipToParent::Child, WorkFields::default()).await;
      let fields = recipe("Sum.", WorkShapeKind::Text, vec![WorkInput::Item(unrun)]);
      let left_out = work(t, &home, RelationshipToParent::Child, fields).await;
      (too_large, broken, no_instruction, left_out)
    })
    .await;
  f.runner.spawn_loop();
  f.run(json!({ "ids": [too_large, broken, no_instruction, left_out] })).await;
  f.settle().await;
  let error = |run: WorkRun| (run.status, run.error.unwrap());
  let (status, message) = error(f.work_run(&too_large).await);
  assert_eq!(status, WorkStatus::Failed);
  assert!(message.starts_with("The inputs are too large: about "), "{message}");
  assert!(error(f.work_run(&broken).await).1.ends_with("is missing."));
  assert_eq!(error(f.work_run(&no_instruction).await).1, "There is no instruction.");
  assert!(error(f.work_run(&left_out).await).1.starts_with("Nothing to read: every input was left out."));
  assert!(f.bodies().is_empty());
}

#[tokio::test]
async fn running_a_container_queues_the_unrun_work_items_under_it() {
  let (f, (page, done, cell, nested)) = fixture("", answer(json!({ "answer": "x" })), async |t| {
    let home = t.home_id.clone();
    let page = t.page(&home, "Filings").await;
    let fields = || recipe("Say.", WorkShapeKind::Text, vec![]);
    let done = Some(WorkResult::Text("old".to_owned()));
    let done = work(t, &page, RelationshipToParent::Child, with_run(fields(), WorkStatus::Done, done)).await;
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
  // Already queued: left as it is.
  assert_eq!(f.run(json!({ "ids": [cell] })).await, 0);

  let json = json!({ "containerId": page }).to_string();
  let response = handle_cancel_work_items(&f.db, &f.runner, &json, &session(&f.user_id)).await.unwrap().unwrap();
  assert_eq!(serde_json::from_str::<Value>(&response).unwrap()["count"], 2);
  assert!(!f.runner.busy());

  let json = json!({ "ids": [page] }).to_string();
  assert!(handle_run_work_items(&f.db, &f.runner, &json, &session(&f.user_id)).await.is_err());
}

#[tokio::test]
async fn running_stale_under_a_container_queues_only_the_stale_ones() {
  let (f, (page, filing, edited, untouched)) = fixture("", answer(json!({ "answer": "x" })), async |t| {
    let home = t.home_id.clone();
    let page = t.page(&home, "Filings").await;
    let filing = t.note(&page, "Revenue grew 12%.", RelationshipToParent::Child).await;
    let other = t.note(&page, "Costs fell.", RelationshipToParent::Child).await;
    let fields = || recipe("Ask.", WorkShapeKind::Text, vec![WorkInput::Attached]);
    let edited = work(t, &filing, RelationshipToParent::Attachment, fields()).await;
    let untouched = work(t, &other, RelationshipToParent::Attachment, fields()).await;
    work(t, &page, RelationshipToParent::Child, recipe("Say.", WorkShapeKind::Text, vec![])).await;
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
async fn deleting_a_work_item_removes_its_last_run_log() {
  let (f, id) = fixture("", answer(json!({ "answer": "x" })), async |t| {
    let home = t.home_id.clone();
    work(t, &home, RelationshipToParent::Child, recipe("Say.", WorkShapeKind::Text, vec![])).await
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

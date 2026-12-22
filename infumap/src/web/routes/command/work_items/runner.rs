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

//! Runs queued work items. The queue is the items themselves: a work item whose status is `queued` is waiting, so the
//! queue survives a restart. The runner keeps the ids in memory too, in the order they were queued, but every decision
//! is checked against the item first.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use config::Config;
use futures_util::FutureExt;
use infusdk::item::work::{
  WorkAnswer, WorkAnswerType, WorkChatOrigin, WorkExecution, WorkModel, WorkRead, WorkRun, WorkStatus, WorkTopics,
};
use infusdk::item::{Item, ItemType, RelationshipToParent};
use infusdk::util::infu::InfuResult;
use infusdk::util::time::unix_now_secs_i64;
use infusdk::util::uid::{Uid, new_uid};
use log::{debug, info, warn};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::super::flush_container_sync_changes;
use super::super::item_ops::{item_added, write_item_update};
use super::super::scope::ResolvedScope;
use super::super::workspace_tools::{Access, Grant, SpecKind, markdown_answer_notes};
use super::answer::{ANSWER_TOOL, ReadAnswer, answer_tool, build_answer, problems_text, read_answer};
use super::inputs::{ACCESS_DENIED, ResolvedReference, input_text_with_access, run_inputs};
use super::stale::{StalenessWatch, ran_with, recipe_stamp};
use super::{markdown, work_answer};
use crate::ai::fragment_indexing::enqueue_item_search_index_removal;
use crate::ai::inference::backend::default_model_selection;
use crate::ai::search_eligibility::is_in_trash;
use crate::config::CONFIG_WORK_ITEM_CONCURRENCY;
use crate::query_configuration::{ChatModelSelection, PrivacyMode};
use crate::storage::db::Db;
use crate::storage::object::ObjectStore;
use crate::util::fs::expand_tilde;

mod agent;
mod run_log;
use self::run_log::Running;
pub(crate) use self::run_log::serve_work_run;

/// More at once than this is a mistake in the settings, not a bigger GPU.
const MAX_CONCURRENCY: usize = 64;

pub fn work_item_concurrency(config: &Config) -> InfuResult<usize> {
  let name = CONFIG_WORK_ITEM_CONCURRENCY;
  let value = config.get_int(name).map_err(|e| format!("{name}: {e}"))?;
  usize::try_from(value)
    .ok()
    .filter(|value| (1..=MAX_CONCURRENCY).contains(value))
    .ok_or_else(|| format!("{name} must be a whole number from 1 to {MAX_CONCURRENCY}.").into())
}

static RUNNER: OnceLock<Arc<WorkRunner>> = OnceLock::new();

/// The server's runner, once started.
pub fn runner() -> InfuResult<Arc<WorkRunner>> {
  RUNNER.get().cloned().ok_or("Work items can't be run: the runner has not started.".into())
}

/// Starts the server's runner, after putting back in the queue what was running when the server stopped.
pub async fn start_work_item_runner(
  config: Arc<Config>,
  db: Arc<tokio::sync::Mutex<Db>>,
  object_store: Arc<ObjectStore>,
) -> InfuResult<()> {
  let runner = WorkRunner::new(config, db, object_store)?;
  let queued = runner.recover().await?;
  if queued > 0 {
    info!("{} work items are queued to run.", queued);
  }
  RUNNER.set(runner.clone()).map_err(|_| "The work item runner was started twice.")?;
  tokio::spawn(runner.run_loop());
  Ok(())
}

#[derive(Default)]
struct Queue {
  /// Queued work items, in the order they were queued.
  waiting: VecDeque<Uid>,
  /// Live logs stay available until the completed log has been published.
  running: HashMap<Uid, Arc<Running>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkBatch {
  batch_id: Uid,
  #[serde(skip_serializing_if = "Option::is_none")]
  origin: Option<WorkChatOrigin>,
  label: String,
  queued: usize,
  running: usize,
}

fn batch_info(item: &Item) -> Option<(&Uid, Option<&WorkChatOrigin>)> {
  match item.work_execution.as_deref()? {
    WorkExecution::Owner { batch_id } => Some((batch_id, None)),
    WorkExecution::Chat { batch_id, origin, .. } => Some((batch_id, origin.as_ref())),
  }
}

fn in_batch(item: &Item, batch_id: &Uid) -> bool {
  batch_info(item).is_some_and(|(id, _)| id == batch_id)
}

fn batch_label(db: &Db, item: &Item) -> String {
  let parent = |child: &Item| db.item.get(child.parent_id.as_ref()?).ok().filter(|p| p.owner_id == item.owner_id);
  // A cell belongs to its row. Name the table or page holding the rows.
  let location = match item.relationship_to_parent {
    RelationshipToParent::Attachment => parent(item).and_then(parent),
    _ => parent(item),
  };
  let title = location.filter(|p| p.title.as_deref().is_some_and(|t| !t.trim().is_empty())).map(super::item_label);
  match (title, item.field.as_deref()) {
    (Some(title), Some(field)) => format!("{title} · {field:.80}"),
    (Some(title), None) => title,
    (None, Some(field)) => format!("{field:.80}"),
    (None, None) => "Work items".to_owned(),
  }
}

pub struct WorkRunner {
  config: Arc<Config>,
  db: Arc<tokio::sync::Mutex<Db>>,
  object_store: Arc<ObjectStore>,
  concurrency: usize,
  queue: Mutex<Queue>,
  /// Rung when a work item is queued or a run ends: either may let another start.
  wake: Notify,
}

fn status(item: &Item) -> Option<WorkStatus> {
  item.work.as_ref()?.run.as_ref().map(|run| run.status)
}

fn is_pending(item: &Item) -> bool {
  matches!(status(item), Some(WorkStatus::Queued | WorkStatus::Running))
}

/// What to publish on the item after one attempt.
struct Attempt {
  answer: Result<ReadAnswer, String>,
  ran_with: Vec<WorkRead>,
  recipe: Option<String>,
  /// The model the answer came from, as recorded on the work item.
  ran_on: Option<WorkModel>,
}

impl Attempt {
  fn failed(error: String, ran_with: Vec<WorkRead>) -> Self {
    Attempt { answer: Err(error), ran_with, recipe: None, ran_on: None }
  }
}

/// The retry's message, after the problems with the first answer.
const RETRY: &str = "Call the `answer` tool again, with the whole answer and these fixed.";

impl WorkRunner {
  pub fn new(
    config: Arc<Config>,
    db: Arc<tokio::sync::Mutex<Db>>,
    object_store: Arc<ObjectStore>,
  ) -> InfuResult<Arc<Self>> {
    let concurrency = work_item_concurrency(&config)?;
    Ok(Arc::new(WorkRunner {
      config,
      db,
      object_store,
      concurrency,
      queue: Mutex::new(Queue::default()),
      wake: Notify::new(),
    }))
  }

  fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
    self.queue.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
  }

  /// The running map can still hold a finished attempt while its log is published.
  /// The same item may already be waiting again, so count its current run only once.
  fn pending_items<'a>(&self, db: &'a Db, owner_id: &str) -> Vec<&'a Item> {
    let queue = self.queue();
    let mut seen = HashSet::new();
    queue
      .waiting
      .iter()
      .chain(queue.running.keys())
      .filter(|id| seen.insert(*id))
      .filter_map(|id| db.item.get(id).ok())
      .filter(|item| item.owner_id == owner_id && is_pending(item))
      .collect()
  }

  pub fn active_batches(&self, db: &Db, owner_id: &str) -> Vec<WorkBatch> {
    // Keep rows in a stable order as items move between waiting and running.
    let mut batches = BTreeMap::new();
    for item in self.pending_items(db, owner_id) {
      let Some((batch_id, origin)) = batch_info(item) else { continue };
      let batch = batches.entry(batch_id).or_insert_with(|| WorkBatch {
        batch_id: batch_id.clone(),
        origin: origin.cloned(),
        label: batch_label(db, item),
        queued: 0,
        running: 0,
      });
      if status(item) == Some(WorkStatus::Running) {
        batch.running += 1;
      } else {
        batch.queued += 1;
      }
    }
    batches.into_values().collect()
  }

  /// Restores pending runs with recorded access. An interrupted request starts again using the
  /// access attached to its original queue entry. Returns how many are queued.
  pub async fn recover(&self) -> InfuResult<usize> {
    let pending = {
      let db = self.db.lock().await;
      let mut pending = Vec::new();
      for user_id in db.user.all_user_ids() {
        pending.extend(db.item.user_items(&user_id).filter(|item| is_pending(item)).map(|item| {
          (
            item.last_modified_date,
            super::repair_hint(&db, item),
            item.id.clone(),
            status(item) == Some(WorkStatus::Running),
            item.work_execution.is_some(),
          )
        }));
      }
      pending
    };
    // Oldest edit first, which for work items queued together is close to the order they were queued in.
    let mut pending = pending;
    pending.sort();
    let mut ids = Vec::new();
    for (_, repair, id, running, recorded) in pending {
      if let Some(error) = repair {
        if !self
          .write_run(&id, |run| Some(WorkRun { status: WorkStatus::Failed, error: Some(error.clone()), ..run.clone() }))
          .await
        {
          return Err("Could not stop a pending run that needs repair.".into());
        }
        continue;
      }
      // Older queues mixed direct runs and restricted chat runs. Nothing identifies which is which.
      if !recorded {
        if !self
          .write_run(&id, |run| {
            Some(WorkRun {
              status: WorkStatus::Failed,
              error: Some("This run predates access tracking. Run the work item again.".to_owned()),
              ..run.clone()
            })
          })
          .await
        {
          return Err("Could not mark a pending work item without execution access as failed.".into());
        }
        continue;
      }
      if running {
        self
          .write_run(&id, |run| {
            (run.status == WorkStatus::Running).then(|| WorkRun { status: WorkStatus::Queued, ..run.clone() })
          })
          .await;
      }
      ids.push(id);
    }
    let count = ids.len();
    self.queue().waiting.extend(ids);
    self.wake.notify_one();
    Ok(count)
  }

  /// Queues `items`, each of which must be a work item not already queued or running. The answer each shows stays
  /// until a new one replaces it.
  pub async fn enqueue(&self, ids: &[Uid]) -> usize {
    let execution = WorkExecution::Owner { batch_id: new_uid() };
    let mut queued = Vec::new();
    for id in ids {
      let mut db = self.db.lock().await;
      if Self::queue_item(&mut db, id, &execution).await {
        queued.push(id.clone());
      }
    }
    self.wake_queued(queued)
  }

  pub async fn enqueue_from_chat(
    &self,
    ids: &[Uid],
    grant: Grant<'_>,
    privacy_mode: PrivacyMode,
    topics: Option<WorkTopics>,
    origin: Option<WorkChatOrigin>,
  ) -> Result<usize, String> {
    // Later turns can receive more grants. Each batch keeps only the grants it started with.
    let (scope, excluded) = ResolvedScope::capture_for_work(grant.scope).map_err(|_| ACCESS_DENIED)?;
    let execution = WorkExecution::Chat {
      batch_id: new_uid(),
      origin,
      user_id: grant.user_id.to_owned(),
      scope,
      granted: grant.granted.iter().cloned().collect(),
      excluded,
      privacy_mode,
      topics,
    };
    let mut db = self.db.lock().await;
    // The planner released the lock. Recheck the whole selection before changing the first
    // status, so a move in between cannot turn a refused batch into a partial run.
    let access = RunAccess::resolve(&db, grant.user_id, &execution)?;
    for id in ids {
      let item = db.item.get(id).map_err(|_| ACCESS_DENIED)?;
      access.check_destination(&db, item)?;
      run_inputs(&db, &access.view(), item)?;
    }
    let mut queued = Vec::new();
    for id in ids {
      if Self::queue_item(&mut db, id, &execution).await {
        queued.push(id.clone());
      }
    }
    drop(db);
    Ok(self.wake_queued(queued))
  }

  fn wake_queued(&self, queued: Vec<Uid>) -> usize {
    let count = queued.len();
    self.queue().waiting.extend(queued);
    self.wake.notify_one();
    count
  }

  async fn queue_item(db: &mut tokio::sync::MutexGuard<'_, Db>, id: &Uid, execution: &WorkExecution) -> bool {
    if db.item.get(id).is_ok_and(|item| super::repair_hint(db, item).is_some()) {
      return false;
    }
    Self::write_item(db, id, |item| {
      let work = item.work.as_ref()?;
      // A recipe never runs; callers refuse one, and this is the last guard.
      if is_pending(item) || work.recipe {
        return None;
      }
      let run = match &work.run {
        Some(run) => WorkRun { status: WorkStatus::Queued, error: None, ..run.clone() },
        None => {
          WorkRun { status: WorkStatus::Queued, error: None, ran_at: None, ran_with: None, recipe: None, model: None }
        }
      };
      let mut item = item.clone();
      item.work.as_mut()?.run = Some(run);
      item.work_execution = Some(Box::new(execution.clone()));
      Some(item)
    })
    .await
  }

  pub(super) async fn cancel_batch(&self, owner_id: &str, batch_id: &Uid) -> usize {
    let ids = {
      let db = self.db.lock().await;
      self
        .pending_items(&db, owner_id)
        .into_iter()
        .filter(|item| in_batch(item, batch_id))
        .map(|item| item.id.clone())
        .collect::<Vec<_>>()
    };
    self.cancel(owner_id, &ids, Some(batch_id)).await
  }

  /// Recheck each candidate at the write. A run may have finished and been queued again since selection.
  pub(super) async fn cancel(&self, owner_id: &str, ids: &[Uid], batch_id: Option<&Uid>) -> usize {
    let mut count = 0;
    for id in ids {
      // Hold the DB lock through queue removal so a new run can't lose its waiting entry or receive this stop.
      let mut db = self.db.lock().await;
      let cancelled = Self::write_item(&mut db, id, |item| {
        if item.owner_id != owner_id || !is_pending(item) || batch_id.is_some_and(|batch| !in_batch(item, batch)) {
          return None;
        }
        let mut item = item.clone();
        let run = item.work.as_mut()?.run.as_mut()?;
        run.status = WorkStatus::Failed;
        run.error = Some("Cancelled.".to_owned());
        Some(item)
      })
      .await;
      if cancelled {
        count += 1;
        let mut queue = self.queue();
        queue.waiting.retain(|waiting| waiting != id);
        if let Some(run) = queue.running.get(id) {
          // notify_one keeps the signal for a run that hasn't started waiting for it yet.
          run.stop.notify_one();
        }
      }
    }
    count
  }

  /// True while anything is queued or running.
  #[cfg(test)]
  pub fn busy(&self) -> bool {
    let queue = self.queue();
    !queue.waiting.is_empty() || !queue.running.is_empty()
  }

  async fn run_loop(self: Arc<Self>) {
    loop {
      while let Some((id, run)) = self.next().await {
        let runner = self.clone();
        tokio::spawn(async move {
          runner.run(&id, run).await;
          runner.queue().running.remove(&id);
          runner.wake.notify_one();
        });
      }
      self.wake.notified().await;
    }
  }

  /// Starts the test runner's loop. The server's starts in `start_work_item_runner`.
  #[cfg(test)]
  pub fn spawn_loop(self: &Arc<Self>) {
    tokio::spawn(self.clone().run_loop());
  }

  /// The next work item to run, if a slot is free. A work item waits while an input of it is queued or running, so a
  /// summary runs after the answers it reads. If everything waiting waits on something else waiting, nothing would
  /// ever run; then the first goes anyway, with what its inputs show now.
  async fn next(&self) -> Option<(Uid, Arc<Running>)> {
    let db = self.db.lock().await;
    let mut queue = self.queue();
    if queue.running.len() >= self.concurrency {
      return None;
    }
    queue.waiting.retain(|id| db.item.get(id).is_ok_and(|item| status(item) == Some(WorkStatus::Queued)));
    let index =
      match queue.waiting.iter().position(|id| !queue.running.contains_key(id) && !waits_on_pending_input(&db, id)) {
        Some(index) => index,
        None if queue.running.is_empty() && !queue.waiting.is_empty() => 0,
        None => return None,
      };
    let id = queue.waiting.remove(index)?;
    let run = Arc::new(Running::new(&id, db.item.get(&id).ok()?.owner_id.clone()));
    queue.running.insert(id.clone(), run.clone());
    Some((id, run))
  }

  async fn run(&self, id: &Uid, run: Arc<Running>) {
    let started = self
      .write_run(id, |queued| {
        // Stop can land between next() and this write. A queued item might already be a new attempt.
        if run.stop.notified().now_or_never().is_some() {
          return None;
        }
        (queued.status == WorkStatus::Queued).then(|| WorkRun { status: WorkStatus::Running, ..queued.clone() })
      })
      .await;
    if !started {
      return;
    }
    // Cancelling writes the outcome itself, so a stopped attempt just ends. An attempt only reads, so stopping it at
    // any await leaves nothing half done.
    let mut attempt = tokio::select! {
      attempt = self.attempt(id, &run) => attempt,
      _ = run.stop.notified() => {
        debug!("Work item '{}' was cancelled while running.", id);
        return;
      }
    };
    // Upload outside the database lock and outside the cancellable model call. A cancellation
    // or failed access check during upload leaves the new object unpublished.
    let mut staged = None;
    if let Ok(ReadAnswer::Answer(spec)) = &attempt.answer
      && let SpecKind::Text(text) = &spec.kind
    {
      match markdown::store(&self.db, &self.object_store, &run.owner_id, &text.id, text.text.as_bytes()).await {
        Ok(()) => staged = Some(text.id.clone()),
        Err(e) => attempt.answer = Err(format!("Could not store the Markdown answer: {e}")),
      }
    }
    let finished_at = unix_now_secs_i64().unwrap_or_default();
    let outcome = self.write_outcome(id, attempt, finished_at).await;
    if let Some(staged) = staged
      && self.db.lock().await.item.get(&staged).is_err()
    {
      markdown::discard(&self.object_store, &run.owner_id, &staged).await;
    }
    let Some(outcome) = outcome else { return };
    debug!("Ran work item '{}': {}.", id, outcome);
    run.finish(finished_at, outcome);
    self.write_last_run_log(id, &run).await;
  }

  /// Reads what the work item needs, sends the request and checks the answer.
  async fn attempt(&self, id: &Uid, run: &Running) -> Attempt {
    let prepared = {
      let db = self.db.lock().await;
      prepare(&db, id)
    };
    let prepared = match prepared {
      Ok(prepared) => prepared,
      Err(error) => return Attempt::failed(error, Vec::new()),
    };
    let text =
      input_text_with_access(&self.db, self.object_store.clone(), &prepared.access.view(), &prepared.resolved).await;
    let fail = |error: String| Attempt::failed(error, prepared.ran_with.clone());
    // A sibling field is required even when another input did provide text.
    // Aggregates instead describe gaps to the model alongside the available values.
    for section in &text.sections {
      if let Some(field) = &section.item.field
        && !field.aggregate
        && let Some(why) = &section.left_out
      {
        return fail(format!("Cannot read field “{}” on {}. {why}", field.name, field.title));
      }
    }
    if !text.sections.is_empty() && text.sections.iter().all(|section| section.left_out.is_some()) {
      if text.sections.iter().all(|section| section.item.field.is_some()) {
        return fail(format!(
          "No field values to read across {} children. Check the input details for missing or unanswered fields.",
          text.sections.len()
        ));
      }
      let reasons = text.sections.iter().filter_map(|section| section.left_out.as_deref()).collect::<Vec<_>>();
      return fail(format!("Nothing to read: every input was left out. {}", reasons.join(" ")));
    }
    let privacy = prepared.access.privacy.unwrap_or(PrivacyMode::Unrestricted);
    let selection = match prepared.model.clone() {
      Some(selection) => selection,
      None => match default_model_selection(&self.config, prepared.profiles.as_ref(), privacy).await {
        Some(selection) => selection,
        None => return fail("No model: set one on the work item, or choose a default chat model.".to_owned()),
      },
    };
    let mut tool_reads = Vec::new();
    let endpoint = match crate::ai::inference::backend::resolve_chat_endpoint(&self.config, &selection, privacy).await {
      Ok(endpoint) => endpoint,
      Err(error) => return fail(error.to_string()),
    };
    run.set_model(selection.clone());
    let run = agent::run(self, id, &prepared, &endpoint, text.markdown, run, &mut tool_reads);
    let answer = if prepared.tools.is_empty() {
      run.await
    } else {
      tokio::time::timeout(std::time::Duration::from_secs(600), run)
        .await
        .unwrap_or_else(|_| Err("The work item exceeded the 10 minute tool run limit.".into()))
    }
    .map_err(|error| error.to_string());
    let ran_on = Some(WorkModel {
      backend: selection.backend.clone(),
      model: endpoint.model,
      reasoning_effort: selection.reasoning_effort.clone(),
    });
    let mut ran_with = prepared.ran_with;
    ran_with.extend(tool_reads);
    Attempt { answer, ran_with, recipe: Some(prepared.recipe_stamp), ran_on }
  }

  /// Writes the outcome of a run: the answer's items in place of the last, and the work item's run fields. All under
  /// one lock, so an edit made in between can't be lost and nothing sees a run that is done without its answer.
  /// Returns what the run came to, or None if nothing was written: the run was cancelled, or the work item deleted.
  async fn write_outcome(&self, id: &Uid, attempt: Attempt, finished_at: i64) -> Option<String> {
    let Attempt { answer, ran_with, recipe, ran_on } = attempt;
    let mut db = self.db.lock().await;
    let old_item = db.item.get(id).ok()?.clone();
    let run = old_item.work.as_ref()?.run.as_ref()?.clone();
    // Cancelled, or anything else that isn't this run's to overwrite.
    if run.status != WorkStatus::Running {
      return None;
    }
    let answer = match old_item.work_execution.as_deref() {
      Some(WorkExecution::Owner { .. }) => answer,
      Some(WorkExecution::Chat { .. }) => answer.and_then(|value| {
        // A move can replace a relative input with a different readable item. Rechecking
        // just the new placement would publish a reply made from the old source.
        let current = prepare(&db, id)?;
        let (inputs, tools) = super::stale::split_reads(&ran_with);
        if Some(&current.recipe_stamp) != recipe.as_ref()
          || current.ran_with != inputs
          || !super::stale::tools_unchanged(&db, &current.access.view(), id, tools)
        {
          return Err("The recipe or inputs changed during this run. Run the work item again.".to_owned());
        }
        Ok(value)
      }),
      None => Err(ACCESS_DENIED.to_owned()),
    };
    let existing = work_answer(&db, &old_item).cloned();
    // Some(items) to replace the answer with: none for "not relevant", which leaves no answer.
    let mut markdown_bytes = None;
    let built = answer.and_then(|answer| match answer {
      ReadAnswer::Answer(spec) => {
        if let SpecKind::Text(text) = &spec.kind {
          markdown_bytes = Some(text.text.as_bytes().to_vec());
        }
        build_answer(spec, &old_item.owner_id, &old_item, existing.as_ref())
          .map_err(|problems| format!("The answer couldn't be built:\n{}", problems_text(&problems)))
          .and_then(|items| {
            db.item.validate_field_writes(&items).map_err(|error| error.to_string())?;
            Ok(Some(items))
          })
      }
      ReadAnswer::Irrelevant => Ok(None),
    });
    let mut item = old_item.clone();
    let (new_run, outcome) = match &built {
      Ok(items) => {
        // A new answer is a change to the item's content, so it counts as an edit to anything that reads it.
        item.last_modified_date = finished_at.max(item.last_modified_date);
        item.work.as_mut()?.sources_changed = false;
        let status = if items.is_some() { WorkStatus::Done } else { WorkStatus::Irrelevant };
        let new_run =
          WorkRun { status, error: None, ran_at: Some(finished_at), ran_with: Some(ran_with), recipe, model: ran_on };
        (new_run, status.as_str().to_owned())
      }
      // The answer shown, and what it ran with, are still the last good run's.
      Err(error) => {
        (WorkRun { status: WorkStatus::Failed, error: Some(error.clone()), ..run }, format!("failed: {error}"))
      }
    };
    item.work.as_mut()?.run = Some(new_run);
    item.work_execution = None;
    // The answer is drawn at the work item's size, as a link's target is at the link's. A new table answer brings its
    // height, as a new link takes its target's. A re-run that keeps the answer leaves the work item's height alone: it
    // may have been resized.
    if let Ok(Some(items)) = &built
      && let Some(root) = items.first().filter(|root| existing.as_ref().map(|e| &e.id) != Some(&root.id))
      && root.spatial_height_gr.is_some()
    {
      item.spatial_height_gr = root.spatial_height_gr;
    }

    // A new answer makes stale the work items near it that read it.
    let staleness = StalenessWatch::before(&db, &old_item, &item);
    let mut deltas_by_container = HashMap::new();
    let mut snapshots = HashSet::new();
    let mut changes = AnswerChanges::default();
    let written: InfuResult<_> = async {
      if let Ok(items) = &built {
        changes = replace_answer(&mut db, existing.as_ref(), items.as_deref().unwrap_or_default()).await?;
        // The work item's child changed, and what is in the answer; a snapshot of each is simplest, and small.
        snapshots.insert(old_item.id.clone());
        snapshots.extend(changes.kept_root.clone());
      }
      write_item_update(&mut db, &old_item, &item, &mut deltas_by_container).await
    }
    .await;
    let follow_up = match written {
      Ok(follow_up) => Some(follow_up),
      Err(e) => {
        warn!("Could not write the run of work item '{}': {}", id, e);
        None
      }
    };
    flush_container_sync_changes(&mut db, &item.owner_id, deltas_by_container, snapshots);
    staleness.send_changes(&mut db);
    let trashed = is_in_trash(&db, &item);
    let data_dir = db.item.data_dir().to_owned();
    let obsolete = existing.filter(|old| old.item_type == ItemType::Text && db.item.get(&old.id).is_err());
    drop(db);
    if let Some(follow_up) = follow_up {
      follow_up.queue();
    }
    for id in &changes.removed {
      enqueue_item_search_index_removal(&item.owner_id, id);
    }
    for added in &changes.added {
      item_added(&data_dir, added, markdown_bytes.as_deref(), trashed).await;
    }
    if let Some(old) = obsolete {
      markdown::remove(&self.object_store, &data_dir, &old.owner_id, &old.id).await;
    }
    Some(outcome)
  }

  /// Changes a work item's run fields through `change`, which returns None to leave them. Returns whether it wrote.
  async fn write_run(&self, id: &Uid, change: impl FnOnce(&WorkRun) -> Option<WorkRun>) -> bool {
    let mut db = self.db.lock().await;
    Self::write_item(&mut db, id, |item| {
      let run = change(item.work.as_ref()?.run.as_ref()?)?;
      let mut item = item.clone();
      item.work.as_mut()?.run = Some(run);
      Some(item)
    })
    .await
  }

  /// Writes the item `change` makes of the current one, as a server update, so open views see it through container
  /// sync. Read and write happen under one lock, so an edit made in between can't be lost.
  async fn write_item(
    db: &mut tokio::sync::MutexGuard<'_, Db>,
    id: &Uid,
    change: impl FnOnce(&Item) -> Option<Item>,
  ) -> bool {
    let Ok(old_item) = db.item.get(id).cloned() else {
      return false;
    };
    let Some(mut item) = change(&old_item) else {
      return false;
    };
    if !is_pending(&item) {
      item.work_execution = None;
    }
    // A new answer makes stale the work items near it that read it.
    let staleness = StalenessWatch::before(db, &old_item, &item);
    let mut deltas_by_container = HashMap::new();
    let follow_up = match write_item_update(db, &old_item, &item, &mut deltas_by_container).await {
      Ok(follow_up) => follow_up,
      Err(e) => {
        warn!("Could not write the run of work item '{}': {}", id, e);
        return false;
      }
    };
    flush_container_sync_changes(db, &item.owner_id, deltas_by_container, HashSet::new());
    staleness.send_changes(db);
    follow_up.queue();
    true
  }

  /// Model exchanges and tool results for the last completed attempt.
  async fn write_last_run_log(&self, id: &Uid, run: &Running) {
    let data_dir = {
      let db = self.db.lock().await;
      if !db.item.get(id).is_ok_and(|item| item.owner_id == run.owner_id) {
        return;
      }
      db.item.data_dir().to_owned()
    };
    let result: InfuResult<()> = async {
      let path = last_run_log_path(&data_dir, &run.owner_id, id)?;
      crate::ai::artifact_io::atomic_write_unsynced(&path, &run.bytes(false)?).await
    }
    .await;
    if let Err(e) = result {
      warn!("Could not write the last-run log of work item '{}': {}", id, e);
    }
  }
}

pub fn last_run_log_path(data_dir: &str, user_id: &Uid, id: &Uid) -> InfuResult<std::path::PathBuf> {
  let mut path = expand_tilde(data_dir).ok_or("Could not interpret path.")?;
  path.push(format!("user_{user_id}"));
  path.push("work");
  path.push(format!("{id}.json"));
  Ok(path)
}

/// Removes a deleted work item's last-run log.
pub async fn delete_last_run_log(data_dir: &str, user_id: &Uid, item: &Item) {
  if item.work.is_none() {
    return;
  }
  let Ok(path) = last_run_log_path(data_dir, user_id, &item.id) else { return };
  match tokio::fs::remove_file(&path).await {
    Ok(()) => {}
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
    Err(e) => warn!("Could not remove the last-run log of deleted work item '{}': {}", item.id, e),
  }
}

/// Rebuild the initiating turn's read and write checks against current ownership and placement.
struct RunAccess {
  privacy: Option<PrivacyMode>,
  topics: Option<WorkTopics>,
  owner_id: Uid,
  chat: Option<(ResolvedScope, HashSet<Uid>)>,
}

impl RunAccess {
  fn pending(db: &Db, item: &Item) -> Result<Self, String> {
    let access = Self::resolve(db, &item.owner_id, item.work_execution.as_deref().ok_or(ACCESS_DENIED)?)?;
    access.check_destination(db, item)?;
    Ok(access)
  }

  fn resolve(db: &Db, owner_id: &str, execution: &WorkExecution) -> Result<Self, String> {
    let (chat, privacy, topics) = match execution {
      WorkExecution::Owner { .. } => (None, None, None),
      WorkExecution::Chat { user_id, scope, granted, excluded, privacy_mode, topics, .. } => {
        if user_id != owner_id {
          return Err(ACCESS_DENIED.to_owned());
        }
        let scope = ResolvedScope::for_work(db, user_id, scope, excluded).map_err(|_| ACCESS_DENIED)?;
        (Some((scope, granted.iter().cloned().collect())), Some(*privacy_mode), topics.clone())
      }
    };
    Ok(Self { owner_id: owner_id.to_owned(), chat, privacy, topics })
  }

  fn check_destination(&self, db: &Db, item: &Item) -> Result<(), String> {
    if let Some((scope, granted)) = &self.chat {
      let grant = Grant { user_id: &self.owner_id, scope: Some(scope), granted };
      if !grant.writable(db, item) || !grant.access().can_read(db, item) || super::is_recipe(item) {
        return Err("This chat can no longer change the work item.".to_owned());
      }
    }
    Ok(())
  }

  fn view(&self) -> Access<'_> {
    Access {
      user_id: &self.owner_id,
      scope: self.chat.as_ref().map(|(s, _)| s),
      granted: self.chat.as_ref().map(|(_, g)| g),
    }
  }
}

/// Whether any item `id`'s inputs resolve to is a work item still queued or running.
fn waits_on_pending_input(db: &Db, id: &Uid) -> bool {
  let Ok(work_item) = db.item.get(id) else { return false };
  let Ok(access) = RunAccess::pending(db, work_item) else { return false };
  let Ok((_, resolved)) = run_inputs(db, &access.view(), work_item) else { return false };
  resolved
    .iter()
    .flat_map(|reference| reference.items.iter())
    .filter(|input| !input.missing_field())
    .any(|input| db.item.get(&input.id).ok().and_then(|item| access.view().content(db, item)).is_some_and(is_pending))
}

/// Everything a run takes from the item store, read in one go.
struct Prepared {
  access: RunAccess,
  instruction: String,
  tools: Vec<String>,
  answer: WorkAnswer,
  model: Option<ChatModelSelection>,
  profiles: Option<crate::query_configuration::QueryProfileCollection>,
  resolved: Vec<ResolvedReference>,
  ran_with: Vec<WorkRead>,
  recipe_stamp: String,
}

fn prepare(db: &Db, id: &Uid) -> Result<Prepared, String> {
  let work_item = db.item.get(id).map_err(|_| "The work item was deleted.".to_owned())?;
  if is_in_trash(db, work_item) {
    return Err("The work item is in the trash.".to_owned());
  }
  if status(work_item) != Some(WorkStatus::Running) {
    return Err("Run cancelled.".to_owned());
  }
  let access = RunAccess::pending(db, work_item)?;
  let (recipe, resolved) = run_inputs(db, &access.view(), work_item)?;
  let recipe_stamp = recipe_stamp(recipe);
  let instruction = recipe
    .instruction
    .as_ref()
    .map(|instruction| instruction.trim().to_owned())
    .filter(|instruction| !instruction.is_empty())
    .ok_or("There is no instruction.")?;
  let answer = recipe.answer.clone().unwrap_or_default();
  let model = recipe.model.clone().map(|model| ChatModelSelection {
    backend: model.backend,
    model: Some(model.model),
    reasoning_effort: model.reasoning_effort,
    server_default_effort: false,
    generation: Default::default(),
  });
  // As each input was when read. An edit made during the run makes the answer stale straight away.
  let ran_with = ran_with(db, &access.view(), &work_item.id, &resolved);
  Ok(Prepared {
    access,
    instruction,
    tools: recipe.tools.clone(),
    answer,
    model,
    profiles: db.user.get(&work_item.owner_id).and_then(|user| user.query_profiles.clone()),
    resolved,
    ran_with,
    recipe_stamp,
  })
}

/// What `replace_answer` changed, for the indexes once the lock is released.
#[derive(Default)]
struct AnswerChanges {
  removed: Vec<Uid>,
  added: Vec<Item>,
  /// The answer's own item, if it kept its id.
  kept_root: Option<Uid>,
}

/// Puts `items`, an answer built by build_answer, in place of `existing`, the work item's answer before. An answer's own
/// item that kept its id is updated, and what was in it removed; otherwise all of the old answer is. A failure part way
/// leaves what was written so far, as chat adds do: there is no transaction to roll back.
async fn replace_answer(
  db: &mut tokio::sync::MutexGuard<'_, Db>,
  existing: Option<&Item>,
  items: &[Item],
) -> InfuResult<AnswerChanges> {
  let mut changes = AnswerChanges::default();
  let kept_root = existing.zip(items.first()).filter(|(existing, root)| existing.id == root.id).map(|(_, root)| root);
  if let Some(existing) = existing {
    // Leaves first, since an item with children can't be removed.
    let mut order = Vec::new();
    in_removal_order(db, &existing.id, &mut order);
    if kept_root.is_some() {
      order.pop();
    }
    for id in order {
      db.item.remove(&id).await?;
      changes.removed.push(id);
    }
  }
  for item in items {
    match kept_root {
      Some(root) if root.id == item.id => db.item.update(item).await?,
      _ => db.item.add(item.clone()).await?,
    }
    changes.added.push(item.clone());
  }
  changes.kept_root = kept_root.map(|root| root.id.clone());
  Ok(changes)
}

/// `id` and everything in it, each after what it holds.
fn in_removal_order(db: &Db, id: &Uid, order: &mut Vec<Uid>) {
  let held = db
    .item
    .get_attachment_ids(id)
    .unwrap_or_default()
    .into_iter()
    .chain(db.item.get_children_ids(id).unwrap_or_default());
  for held in held.collect::<Vec<_>>() {
    in_removal_order(db, &held, order);
  }
  order.push(id.clone());
}

/// The answer in a reply, or the problems with it as lines for the model.
fn read_reply(
  answer: &WorkAnswer,
  text: &Option<String>,
  tool_calls: &[(String, Result<Value, String>)],
) -> Result<ReadAnswer, String> {
  let arguments = match tool_calls.iter().find(|(name, _)| name == ANSWER_TOOL) {
    Some((_, Ok(arguments))) => arguments.clone(),
    Some((_, Err(e))) => return Err(format!("- The call's arguments can't be read: {e}")),
    None => match (tool_calls.first(), text) {
      (Some((name, _)), _) => {
        return Err(format!("- There is no '{name}' tool: give the answer with `{ANSWER_TOOL}`."));
      }
      (None, Some(text)) => prose_arguments(answer, text)?,
      (None, None) => return Err(format!("- There was no answer: give it with `{ANSWER_TOOL}`.")),
    },
  };
  read_answer(answer, &arguments).map_err(|problems| problems_text(&problems))
}

/// A reply in prose, from a provider that ignores `tool_choice`, as the `answer` tool's arguments, for the types prose
/// can be read without guessing. Notes and Markdown use the text, composites use its blocks, ratings a bare number.
/// Tables and "not relevant" require another attempt at a tool call.
fn prose_arguments(answer: &WorkAnswer, text: &str) -> Result<Value, String> {
  let call = format!("- Give the answer by calling `{ANSWER_TOOL}`, not as text.");
  if answer.allow_irrelevant {
    return Err(call);
  }
  match answer.answer_type {
    WorkAnswerType::Note | WorkAnswerType::Markdown => Ok(json!({ "text": text })),
    WorkAnswerType::Composite => Ok(json!({ "notes": markdown_answer_notes(text).ok_or(call)? })),
    WorkAnswerType::Rating => match text.trim().parse::<i64>() {
      Ok(rating) => Ok(json!({ "rating": rating })),
      Err(_) => Err(call),
    },
    WorkAnswerType::Table => Err(call),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn answer(answer_type: WorkAnswerType, allow_irrelevant: bool) -> WorkAnswer {
    WorkAnswer { answer_type, columns: None, allow_irrelevant }
  }

  fn call(arguments: Value) -> Vec<(String, Result<Value, String>)> {
    vec![(ANSWER_TOOL.to_owned(), Ok(arguments))]
  }

  fn note_text(read: Result<ReadAnswer, String>) -> String {
    match read {
      Ok(ReadAnswer::Answer(spec)) => match spec.kind {
        super::super::super::workspace_tools::SpecKind::Note(note) => note.text,
        _ => panic!("not a note"),
      },
      other => panic!("not an answer: {other:?}"),
    }
  }

  #[test]
  fn a_call_is_read_against_the_answer_type() {
    let note = answer(WorkAnswerType::Note, true);
    assert_eq!(note_text(read_reply(&note, &None, &call(json!({"irrelevant": false, "text": " Yes. "})))), "Yes.");
    assert!(matches!(
      read_reply(&note, &None, &call(json!({"irrelevant": true, "text": ""}))),
      Ok(ReadAnswer::Irrelevant)
    ));
    let problems = read_reply(&note, &None, &call(json!({"irrelevant": false, "text": "a\nb"}))).unwrap_err();
    assert!(problems.starts_with("- text: "), "{problems}");
    let other_tool = vec![("search".to_owned(), Ok(json!({})))];
    assert_eq!(
      read_reply(&note, &Some("Yes.".to_owned()), &other_tool).unwrap_err(),
      "- There is no 'search' tool: give the answer with `answer`."
    );
    assert!(read_reply(&note, &None, &[]).is_err());
  }

  #[test]
  fn prose_is_read_only_where_it_is_unambiguous() {
    let prose = |answer_type, allow_irrelevant, text: &str| {
      read_reply(&answer(answer_type, allow_irrelevant), &Some(text.to_owned()), &[])
    };
    assert_eq!(note_text(prose(WorkAnswerType::Note, false, "It is 2024.")), "It is 2024.");
    // Prose can't say "not relevant", so with that allowed it is never the answer.
    assert!(prose(WorkAnswerType::Note, true, "It is 2024.").is_err());
    assert!(prose(WorkAnswerType::Note, false, "Line one\nline two").is_err());
    match prose(WorkAnswerType::Composite, false, "# Veg\n\n- **Carrot**\n- Leek") {
      Ok(ReadAnswer::Answer(spec)) => match spec.kind {
        super::super::super::workspace_tools::SpecKind::Composite { items, .. } => assert_eq!(items.len(), 3),
        _ => panic!("not a composite"),
      },
      other => panic!("not an answer: {other:?}"),
    }
    assert!(matches!(prose(WorkAnswerType::Rating, false, " 4 "), Ok(ReadAnswer::Answer(_))));
    assert!(prose(WorkAnswerType::Rating, false, "9").is_err());
    assert!(prose(WorkAnswerType::Rating, false, "Four").is_err());
    assert!(prose(WorkAnswerType::Table, false, "| a |\n|---|\n| 1 |").is_err());
  }
}

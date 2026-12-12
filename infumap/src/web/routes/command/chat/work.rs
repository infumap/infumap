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

//! The `infumap_work` chat tool: a model fills from a work item, runs work items, and asks how they stand. Work items
//! are made with `infumap_add`, and their answers read with the read tools.
//!
//! Fill and run are writes, under the same grant as `infumap_add` and `infumap_update`: a fill adds work items to a
//! container the chat may change, and a run writes the answers of work items on one. Running never waits: the runner
//! works through the queue in the background, and "status" says how far it has got.

use std::collections::HashSet;
use std::sync::Arc;

use infusdk::item::work::WorkStatus;
use infusdk::item::{Item, ItemType, RelationshipToParent, is_container_item_type};
use infusdk::util::uid::Uid;
use serde_json::{Value, json};

use super::container_fragments::{Access, item_label, item_link, work_state};
use super::grant::Grant;
use super::preview::{Entry, labels, preview_json};
use super::{OpenAiToolFunctionSpec, OpenAiToolSpec, item_id_argument, scope_name};
use crate::ai::search_eligibility::is_in_trash;
use crate::storage::db::Db;
use crate::web::routes::command::scope::{ResolvedScope, readable, resolve_content};
use crate::web::routes::command::work_items::{fill, is_stale, preview_fill, work_items_under};

pub(super) const TOOL_NAME: &str = "infumap_work";

/// This tool's part of the write section of the system prompt, with when to use work items at all.
pub(super) const SYSTEM_PROMPT: &str = include_str!("work_explanation.md");

/// The most work items a status lists one by one; the rest are counted.
const MAX_STATUS_LINES: usize = 50;
/// The most work items a run's approval names.
const MAX_PREVIEW_LABELS: usize = 10;

pub(super) fn tool_spec() -> OpenAiToolSpec {
  OpenAiToolSpec {
    tool_type: "function".to_owned(),
    function: OpenAiToolFunctionSpec {
      name: TOOL_NAME.to_owned(),
      description: "Fill from a work item, run work items, or see how they stand. How is in the system prompt's \
        \"Work items\". Running never waits for answers: check with \"status\" later."
        .to_owned(),
      parameters: json!({
        "type": "object",
        "properties": {
          "action": { "type": "string", "enum": ["fill", "run", "status"] },
          "item": { "type": "string", "description": "A work item's infumap:// link." },
          "items": { "type": "array", "items": { "type": "string" }, "description": "Work items' infumap:// links." },
          "container": {
            "type": "string",
            "description": "A page, table or composite's infumap:// link: for fill, what to fill; for run and status, \
              the work items under it."
          },
          "which": {
            "type": "string",
            "enum": ["unrun", "stale", "failed", "all"],
            "description": "With run and \"container\": which work items under it to run. The default is \"unrun\"."
          }
        },
        "required": ["action"],
        "additionalProperties": false
      }),
    },
  }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Which {
  Unrun,
  Stale,
  Failed,
  All,
}

#[derive(Debug, PartialEq)]
enum Target {
  Items(Vec<Uid>),
  Container(Uid),
}

#[derive(Debug, PartialEq)]
enum Call {
  Fill { item: Uid, container: Option<Uid> },
  Run { target: Target, which: Which },
  Status { target: Target },
}

fn link(value: &Value, field: &str) -> Result<Uid, String> {
  value
    .as_str()
    .and_then(item_id_argument)
    .ok_or(format!("\"{field}\" is an item's infumap:// link, from a read or an earlier result."))
}

fn parse(arguments: &Value) -> Result<Call, String> {
  let Some(fields) = arguments.as_object() else { return Err("The arguments are an object.".to_owned()) };
  const KNOWN: [&str; 5] = ["action", "item", "items", "container", "which"];
  if let Some(unknown) = fields.keys().find(|key| !KNOWN.contains(&key.as_str())) {
    return Err(format!(
      "There is no field \"{unknown}\". The fields are {}.",
      KNOWN.map(|k| format!("\"{k}\"")).join(", ")
    ));
  }
  let item = fields.get("item").map(|value| link(value, "item")).transpose()?;
  let container = fields.get("container").map(|value| link(value, "container")).transpose()?;
  let items = match fields.get("items") {
    None => None,
    Some(Value::Array(values)) if !values.is_empty() => {
      Some(values.iter().map(|value| link(value, "items")).collect::<Result<Vec<_>, _>>()?)
    }
    Some(_) => return Err("\"items\" is a list of work items' infumap:// links.".to_owned()),
  };
  let which = match fields.get("which").map(|value| value.as_str()) {
    None => None,
    Some(Some("unrun")) => Some(Which::Unrun),
    Some(Some("stale")) => Some(Which::Stale),
    Some(Some("failed")) => Some(Which::Failed),
    Some(Some("all")) => Some(Which::All),
    Some(_) => return Err("\"which\" is \"unrun\", \"stale\", \"failed\" or \"all\".".to_owned()),
  };
  // A run or status names its work items one way: one, several, or what is under a container.
  let target = |item: Option<Uid>, items: Option<Vec<Uid>>, container: Option<Uid>| match (item, items, container) {
    (Some(item), None, None) => Ok(Target::Items(vec![item])),
    (None, Some(items), None) => Ok(Target::Items(items)),
    (None, None, Some(container)) => Ok(Target::Container(container)),
    _ => Err("Name the work items with one of \"item\", \"items\" or \"container\".".to_owned()),
  };
  match fields.get("action").and_then(Value::as_str) {
    Some("fill") => {
      if items.is_some() || which.is_some() {
        return Err("A fill takes \"item\", the work item to fill from, and optionally \"container\".".to_owned());
      }
      let item = item.ok_or("A fill needs \"item\": the work item to fill from.")?;
      Ok(Call::Fill { item, container })
    }
    Some("run") => {
      let target = target(item, items, container)?;
      if which.is_some() && !matches!(target, Target::Container(_)) {
        return Err("\"which\" picks from the work items under a \"container\".".to_owned());
      }
      Ok(Call::Run { target, which: which.unwrap_or(Which::Unrun) })
    }
    Some("status") => {
      if which.is_some() {
        return Err("\"which\" is for run.".to_owned());
      }
      Ok(Call::Status { target: target(item, items, container)? })
    }
    _ => Err("\"action\" is \"fill\", \"run\" or \"status\".".to_owned()),
  }
}

/// The item a link names, as the chat may see it: a link item stands for its target.
fn find<'a>(db: &'a Db, grant: &Grant, id: &Uid) -> Result<&'a Item, String> {
  let not_found = || "No item has this link. Use a link from a read or from an earlier result.".to_owned();
  let item = db.item.get(id).ok().filter(|item| readable(item, grant.user_id)).ok_or_else(not_found)?;
  let content = resolve_content(db, item, grant.user_id).ok_or_else(not_found)?;
  if !grant.visible(db, content) {
    return Err(match grant.scope.and_then(scope_name) {
      Some(scope) => format!(
        "This item is outside this chat's scope, {scope}. The user can attach it to a message, or send one from its \
         page."
      ),
      None => not_found(),
    });
  }
  if is_in_trash(db, content) {
    return Err(format!("{} is in the trash.", item_link(content)));
  }
  Ok(content)
}

fn find_work_item<'a>(db: &'a Db, grant: &Grant, id: &Uid) -> Result<&'a Item, String> {
  let item = find(db, grant, id)?;
  if item.item_type != ItemType::Work {
    return Err(format!("{} is not a work item.", item_link(item)));
  }
  Ok(item)
}

fn find_container<'a>(db: &'a Db, grant: &Grant, id: &Uid) -> Result<&'a Item, String> {
  let item = find(db, grant, id)?;
  if !is_container_item_type(item.item_type) {
    return Err(format!("{} is not a page, table or composite.", item_link(item)));
  }
  Ok(item)
}

/// The work items a run or status names that the chat may see, in order.
fn targets<'a>(db: &'a Db, grant: &Grant, target: &Target) -> Result<(Vec<&'a Item>, Option<&'a Item>), String> {
  match target {
    Target::Items(ids) => {
      let mut seen = HashSet::new();
      let items = ids.iter().map(|id| find_work_item(db, grant, id)).collect::<Result<Vec<_>, _>>()?;
      Ok((items.into_iter().filter(|item| seen.insert(item.id.clone())).collect(), None))
    }
    Target::Container(id) => {
      let container = find_container(db, grant, id)?;
      let access = Access { user_id: grant.user_id, scope: grant.scope, granted: Some(grant.granted) };
      let mut found = Vec::new();
      work_items_under(db, &access, container, &mut found).map_err(|e| e.message().to_owned())?;
      Ok((found, Some(container)))
    }
  }
}

fn status(item: &Item) -> Option<WorkStatus> {
  item.work.as_ref()?.run.as_ref().map(|run| run.status)
}

fn pending(item: &Item) -> bool {
  matches!(status(item), Some(WorkStatus::Queued | WorkStatus::Running))
}

/// A work item named with where it is: a table cell's row, or the item it is attached to. Cells filled from one work
/// item all ask the same thing, so their own names don't tell them apart.
fn named(db: &Db, item: &Item) -> String {
  let holder = (item.relationship_to_parent == RelationshipToParent::Attachment)
    .then(|| item.parent_id.as_ref().and_then(|id| db.item.get(id).ok()))
    .flatten();
  match holder {
    Some(holder) => format!("{} on {}", item_link(item), item_link(holder)),
    None => item_link(item),
  }
}

fn plural(count: usize, one: &str) -> String {
  format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

/// What a run would queue: the work items it names that the chat may change, less those queued or running already.
struct RunPlan<'a> {
  queue: Vec<&'a Item>,
  pending: usize,
  container: Option<&'a Item>,
}

fn plan_run<'a>(db: &'a Db, grant: &Grant, target: &Target, which: Which) -> Result<RunPlan<'a>, String> {
  let (items, container) = targets(db, grant, target)?;
  if let Some(container) = container
    && !grant.writable(db, container)
  {
    return Err(grant.unwritable_message(db, container, "run"));
  }
  let mut queue = Vec::new();
  let mut already = 0;
  // Named one by one; a container's work items leave recipes out already.
  if let Some(recipe) = items.iter().find(|item| super::super::work_items::is_recipe(item)) {
    return Err(format!(
      "{} is a recipe, which never runs. Run the work items that inherit from it.",
      item_link(recipe)
    ));
  }
  for item in items {
    let picked = match which {
      Which::Unrun => status(item).is_none(),
      Which::Stale => is_stale(db, item),
      Which::Failed => status(item) == Some(WorkStatus::Failed),
      Which::All => true,
    };
    // Named one by one, each must be changeable; under a container, those in pages inside it are left alone, as the
    // chat may change only what is directly on a granted page.
    if !grant.writable(db, item) {
      if container.is_none() {
        return Err(grant.unwritable_message(db, item, "run"));
      }
      continue;
    }
    if !picked && container.is_some() {
      continue;
    }
    if pending(item) {
      already += 1;
    } else {
      queue.push(item);
    }
  }
  Ok(RunPlan { queue, pending: already, container })
}

/// What a run's summary says, taken from its plan under the lock, so it can be written once the queueing is done.
struct RunFacts {
  container: Option<String>,
  names: Vec<String>,
  pending: usize,
}

impl RunPlan<'_> {
  fn facts(&self, db: &Db) -> RunFacts {
    RunFacts {
      container: self.container.map(item_link),
      names: self.queue.iter().map(|item| named(db, item)).collect(),
      pending: self.pending,
    }
  }
}

fn run_summary(facts: &RunFacts, which: Which, queued: usize) -> String {
  let mut summary = match &facts.container {
    Some(container) => {
      let kind = match which {
        Which::Unrun => "never run ",
        Which::Stale => "out-of-date ",
        Which::Failed => "failed ",
        Which::All => "",
      };
      let work_items = if queued == 1 { "work item" } else { "work items" };
      format!("Queued {queued} {kind}{work_items} under {container}.")
    }
    None if facts.names.is_empty() => "Queued nothing.".to_owned(),
    None => format!("Queued {}: {}.", plural(queued, "work item"), facts.names.join(", ")),
  };
  if facts.pending > 0 {
    let were = if facts.pending == 1 { "1 was".to_owned() } else { format!("{} were", facts.pending) };
    summary.push_str(&format!(" {were} already queued or running, and left as they are."));
  }
  if queued > 0 {
    summary.push_str(" They run in the background; check with \"status\" before reading their answers.");
  }
  summary
}

/// What a call would do, for the user to approve: planned as it would run, without writing anything.
pub(super) fn preview(
  db: &Db,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  granted: &HashSet<Uid>,
  arguments: &Value,
) -> Value {
  let grant = Grant { user_id, scope, granted };
  let refused = |message: String| json!({ "problems": [labels(&message)] });
  match parse(arguments) {
    Err(message) => refused(message),
    Ok(Call::Fill { item, container }) => match plan_fill(db, &grant, &item, container.as_ref()) {
      Err(message) => refused(message),
      Ok((source, preview)) => {
        let summary = fill_summary(db, source, &preview);
        let line = format!("{} added, each like this one", plural(preview.added, "work item"));
        preview_json(&summary, vec![Entry { label: item_label(source), lines: vec![line] }], &[])
      }
    },
    Ok(Call::Run { target, which }) => match plan_run(db, &grant, &target, which) {
      Err(message) => refused(message),
      Ok(plan) => {
        let summary = run_summary(&plan.facts(db), which, plan.queue.len());
        let mut names =
          plan.queue.iter().take(MAX_PREVIEW_LABELS).map(|item| labels(&named(db, item))).collect::<Vec<_>>();
        if plan.queue.len() > MAX_PREVIEW_LABELS {
          names.push(format!("and {} more", plan.queue.len() - MAX_PREVIEW_LABELS));
        }
        let label = format!("Run {}", plural(plan.queue.len(), "work item"));
        let lines = if names.is_empty() { vec!["nothing to run".to_owned()] } else { vec![names.join(", ")] };
        preview_json(&summary, vec![Entry { label, lines }], &[])
      }
    },
    // Status only reads, so it is never asked about; this is here for completeness.
    Ok(Call::Status { .. }) => preview_json("Reads how the work items stand.", vec![], &[]),
  }
}

/// Where a fill goes, checked as the chat may write there.
fn plan_fill<'a>(
  db: &'a Db,
  grant: &Grant,
  item: &Uid,
  container: Option<&Uid>,
) -> Result<(&'a Item, crate::web::routes::command::work_items::FillPreview), String> {
  let source = find_work_item(db, grant, item)?;
  let container = container.map(|id| find_container(db, grant, id)).transpose()?;
  let preview = preview_fill(db, &grant.user_id.to_owned(), &source.id, container.map(|c| &c.id))
    .map_err(|e| e.message().to_owned())?;
  let target = db.item.get(&preview.container_id).map_err(|e| e.message().to_owned())?;
  if !grant.writable(db, target) {
    return Err(grant.unwritable_message(db, target, "filled"));
  }
  Ok((source, preview))
}

fn fill_summary(db: &Db, source: &Item, preview: &crate::web::routes::command::work_items::FillPreview) -> String {
  let into = db.item.get(&preview.container_id).map(item_link).unwrap_or_default();
  let place = match &preview.column {
    Some(column) => format!("column \"{column}\" of {into}"),
    None => format!("the items of {into}"),
  };
  let recipe = source.work.as_ref().and_then(|work| work.archetype_id.as_ref()).and_then(|id| db.item.get(id).ok());
  let made_as = match recipe {
    Some(recipe) => format!("each using the recipe {}", item_link(recipe)),
    None => format!("each a copy of {}", item_link(source)),
  };
  let mut summary = format!("Added {} to {place}, {made_as}.", plural(preview.added, "work item"));
  if preview.skipped > 0 {
    summary.push_str(&format!(" {} already had one.", plural(preview.skipped, "place")));
  }
  if preview.added > 0 {
    summary.push_str(" They haven't run: run them with \"run\".");
  }
  summary
}

/// Runs a call: the result for the model. `enqueue` queues work items with the server's runner, returning how many it
/// queued, or why it can't.
pub(super) async fn run(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  granted: &HashSet<Uid>,
  arguments: &Value,
  enqueue: impl AsyncFnOnce(Vec<Uid>) -> Result<usize, String>,
) -> String {
  let error = |message: String| json!({ "error": message }).to_string();
  let call = match parse(arguments) {
    Ok(call) => call,
    Err(message) => return error(message),
  };
  let grant = Grant { user_id, scope, granted };
  match call {
    Call::Fill { item, container } => {
      let mut db = db.lock().await;
      let (summary, source_id) = match plan_fill(&db, &grant, &item, container.as_ref()) {
        Ok((source, preview)) => (fill_summary(&db, source, &preview), source.id.clone()),
        Err(message) => return error(message),
      };
      match fill(&mut db, &user_id.to_owned(), &source_id, container.as_ref()).await {
        Ok(response) => json!({ "summary": summary, "added": response.count, "skipped": response.skipped }).to_string(),
        Err(e) => error(e.message().to_owned()),
      }
    }
    Call::Run { target, which } => {
      let (ids, facts) = {
        let db = db.lock().await;
        match plan_run(&db, &grant, &target, which) {
          Ok(plan) => (plan.queue.iter().map(|item| item.id.clone()).collect::<Vec<_>>(), plan.facts(&db)),
          Err(message) => return error(message),
        }
      };
      // The lock is released first: queueing writes each work item's status, under the lock itself.
      let queued = if ids.is_empty() { Ok(0) } else { enqueue(ids).await };
      match queued {
        Ok(queued) => json!({ "summary": run_summary(&facts, which, queued), "queued": queued }).to_string(),
        Err(message) => error(message),
      }
    }
    Call::Status { target } => {
      let db = db.lock().await;
      match targets(&db, &grant, &target) {
        Ok((items, container)) => status_text(&db, &items, container),
        Err(message) => error(message),
      }
    }
  }
}

/// How the work items stand: a count of each state, then a line each, those needing attention first.
fn status_text(db: &Db, items: &[&Item], container: Option<&Item>) -> String {
  if items.is_empty() {
    return match container {
      Some(container) => format!("There are no work items under {}.", item_link(container)),
      None => "There are no work items.".to_owned(),
    };
  }
  let mut counts: Vec<(&str, usize)> = Vec::new();
  let mut count = |state: &'static str| match counts.iter_mut().find(|(name, _)| *name == state) {
    Some((_, n)) => *n += 1,
    None => counts.push((state, 1)),
  };
  let mut lines = Vec::new();
  for item in items {
    let stale = is_stale(db, item);
    count(match status(item) {
      None => "not run",
      Some(WorkStatus::Queued) => "queued",
      Some(WorkStatus::Running) => "running",
      Some(WorkStatus::Done) => "done",
      Some(WorkStatus::Irrelevant) => "found nothing relevant",
      Some(WorkStatus::Failed) => "failed",
    });
    if stale {
      count("out of date");
    }
    let settled = matches!(status(item), Some(WorkStatus::Done | WorkStatus::Irrelevant)) && !stale;
    lines.push((settled, format!("- {}: {}", named(db, item), work_state(db, item))));
  }
  // Stable, so each group keeps the order the items are in.
  lines.sort_by_key(|(settled, _)| *settled);
  let under = container.map(|container| format!(" under {}", item_link(container))).unwrap_or_default();
  let counts = counts.iter().map(|(state, n)| format!("{n} {state}")).collect::<Vec<_>>().join(", ");
  let mut text = format!("{}{under}: {counts}.\n", plural(items.len(), "work item"));
  for (_, line) in lines.iter().take(MAX_STATUS_LINES) {
    text.push_str(line);
    text.push('\n');
  }
  if lines.len() > MAX_STATUS_LINES {
    text.push_str(&format!("… and {} more.\n", lines.len() - MAX_STATUS_LINES));
  }
  text.push_str("Read an answer with infumap_get_fragment, by its work item's link.");
  text
}

/// The activity line for a call's result, and the part of the result to show.
pub(super) fn activity(result: &str) -> (String, Value) {
  match serde_json::from_str::<Value>(result) {
    Ok(parsed) => {
      if let Some(error) = parsed.get("error").and_then(Value::as_str) {
        return (error.to_owned(), parsed);
      }
      let summary = parsed.get("summary").and_then(Value::as_str).map_or_else(|| "Completed".to_owned(), labels);
      (summary, parsed)
    }
    // A status is text: its first line counts the work items.
    Err(_) => (labels(result.lines().next().unwrap_or("")), json!({ "text": result })),
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Mutex;

  use infusdk::item::work::{WorkAnswerType, WorkFields, WorkInput, WorkRun};
  use infusdk::item::{TableColumn, TableFlags};
  use infusdk::util::geometry::{GRID_SIZE, Vector};

  use super::*;
  use crate::web::routes::command::chat::add;
  use crate::web::routes::command::chat::container_fragments::{container_fragments, work_fragments};
  use crate::web::routes::command::scope::test_db::TestDb;

  fn link(id: &Uid) -> String {
    format!("infumap://{id}")
  }

  /// A table "Filings" with columns Filing | Questions, and two rows.
  async fn filings(t: &mut TestDb, parent: &Uid) -> (Uid, Uid, Uid) {
    let columns = ["Filing", "Questions"]
      .iter()
      .map(|name| TableColumn { width_gr: 6 * GRID_SIZE, name: (*name).to_owned(), align: None })
      .collect();
    let table = Item::new_table(
      parent,
      vec![],
      Vector { x: 0, y: 0 },
      12 * GRID_SIZE,
      8 * GRID_SIZE,
      RelationshipToParent::Child,
      "Filings",
      TableFlags::ShowColHeader,
      columns,
      2,
      "",
    );
    let table = t.add(table).await;
    let first = t.note(&table, "2023 annual report", RelationshipToParent::Child).await;
    let second = t.note(&table, "2024 annual report", RelationshipToParent::Child).await;
    (table, first, second)
  }

  async fn add_call(db: &Arc<tokio::sync::Mutex<Db>>, user_id: &Uid, granted: &HashSet<Uid>, call: Value) -> Value {
    let (result, _) = add::run(db, None, None, user_id, None, granted, &call).await;
    serde_json::from_str(&result).unwrap()
  }

  fn problems(result: &Value) -> Vec<String> {
    result["problems"]
      .as_array()
      .map(|problems| {
        problems
          .iter()
          .map(|p| format!("{}: {}", p["path"].as_str().unwrap(), p["message"].as_str().unwrap()))
          .collect()
      })
      .unwrap_or_default()
  }

  #[test]
  fn calls_are_read_strictly() {
    let id = "0123456789abcdef0123456789abcdef";
    let call = |value: Value| parse(&value);
    assert_eq!(
      call(json!({"action": "fill", "item": link(&id.to_owned())})),
      Ok(Call::Fill { item: id.to_owned(), container: None })
    );
    assert_eq!(
      call(json!({"action": "run", "container": id, "which": "stale"})),
      Ok(Call::Run { target: Target::Container(id.to_owned()), which: Which::Stale })
    );
    assert_eq!(
      call(json!({"action": "status", "items": [id]})),
      Ok(Call::Status { target: Target::Items(vec![id.to_owned()]) })
    );
    assert!(call(json!({"action": "run", "item": id, "which": "stale"})).unwrap_err().contains("\"which\""));
    assert!(call(json!({"action": "run", "item": id, "container": id})).unwrap_err().contains("one of"));
    assert!(call(json!({"action": "fill"})).unwrap_err().contains("\"item\""));
    assert!(call(json!({"action": "go"})).unwrap_err().contains("\"action\""));
    assert!(call(json!({"action": "run", "item": "x"})).unwrap_err().contains("infumap://"));
    assert!(call(json!({"action": "run", "item": id, "wait": true})).unwrap_err().contains("\"wait\""));
  }

  /// The pipeline a chat builds: a work item in one cell, filled down its column, then run.
  #[tokio::test]
  async fn a_chat_makes_a_work_item_fills_its_column_and_runs_it() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Research").await;
    let (table, first, second) = filings(&mut t, &page).await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let granted = HashSet::from([page.clone()]);

    let made = add_call(&db, &user_id, &granted, json!({"additions": [{"at": {"attachTo": link(&first), "index": 0}, "items": [
      {"type": "work", "title": "Questions", "instruction": "List the questions an investor would ask.", "answer": "composite",
       "allowNotRelevant": true, "inputs": [{"attached": true}]}]}]})).await;
    let cell = made["created"][0]["link"]
      .as_str()
      .unwrap_or_else(|| panic!("{made}"))
      .trim_start_matches("infumap://")
      .to_owned();
    {
      let db = db.lock().await;
      let work = db.item.get(&cell).unwrap().work.clone().unwrap();
      assert_eq!(work.inputs, Some(vec![WorkInput::Attached]));
      let answer = work.answer.unwrap();
      assert_eq!((answer.answer_type, answer.allow_irrelevant), (WorkAnswerType::Composite, true));
      assert_eq!(work.run, None);
    }

    let fill = json!({"action": "fill", "item": link(&cell)});
    let shown = preview(&*db.lock().await, &user_id, None, &granted, &fill);
    assert_eq!(
      shown["summary"],
      "Added 1 work item to column \"Questions\" of Filings, each a copy of Questions. They haven't run: run them with \"run\".",
      "{shown}"
    );
    let filled: Value =
      serde_json::from_str(&run(&db, &user_id, None, &granted, &fill, async |_| Ok(0)).await).unwrap();
    assert_eq!((filled["added"].as_u64(), filled["skipped"].as_u64()), (Some(1), Some(0)), "{filled}");
    let inheritor = {
      let db = db.lock().await;
      let attachments = db.item.get_attachments(&second).unwrap();
      let copy = attachments[0].work.as_ref().unwrap();
      assert_eq!(copy.archetype_id, None);
      assert_eq!(copy.instruction.as_deref(), Some("List the questions an investor would ask."));
      attachments[0].id.clone()
    };

    let queued = Arc::new(Mutex::new(Vec::new()));
    let enqueue = {
      let queued = queued.clone();
      async move |ids: Vec<Uid>| -> Result<usize, String> {
        let count = ids.len();
        queued.lock().unwrap().extend(ids);
        Ok(count)
      }
    };
    let call = json!({"action": "run", "container": link(&table)});
    let shown = preview(&*db.lock().await, &user_id, None, &granted, &call);
    assert_eq!(shown["entries"][0]["label"], "Run 2 work items", "{shown}");
    let result: Value = serde_json::from_str(&run(&db, &user_id, None, &granted, &call, enqueue).await).unwrap();
    assert_eq!(result["queued"], 2, "{result}");
    assert!(
      result["summary"].as_str().unwrap().starts_with("Queued 2 never run work items under [Filings]"),
      "{result}"
    );
    assert_eq!(queued.lock().unwrap().iter().collect::<HashSet<_>>(), HashSet::from([&cell, &inheritor]));

    let status =
      run(&db, &user_id, None, &granted, &json!({"action": "status", "container": link(&table)}), async |_| Ok(0))
        .await;
    assert!(status.starts_with("2 work items under [Filings]"), "{status}");
    assert!(status.contains(": 2 not run."), "{status}");
    assert!(status.contains("[Questions](infumap://") && status.contains(" on [2024 annual report]"), "{status}");
  }

  /// A recipe on its table: made by a chat, inherited from, named in the table's listing, and never run.
  #[tokio::test]
  async fn a_chat_makes_a_recipe_on_a_table_and_work_items_that_use_it() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Research").await;
    let (table, first, second) = filings(&mut t, &page).await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let granted = HashSet::from([page.clone()]);
    let created = |result: &Value, index: usize| {
      result["created"][index]["link"]
        .as_str()
        .unwrap_or_else(|| panic!("{result}"))
        .trim_start_matches("infumap://")
        .to_owned()
    };

    // {"attached": true} is for the work items using it: the recipe is attached to the table, not to a row.
    let made = add_call(
      &db,
      &user_id,
      &granted,
      json!({"additions": [{"at": {"attachTo": link(&table)}, "items": [
      {"type": "work", "recipe": true, "instruction": "List the questions.", "inputs": [{"attached": true}]}]}]}),
    )
    .await;
    let recipe = created(&made, 0);
    assert!(db.lock().await.item.get(&recipe).unwrap().work.as_ref().unwrap().recipe);

    let made = add_call(
      &db,
      &user_id,
      &granted,
      json!({"additions": [{"at": {"attachTo": link(&first), "index": 0}, "items": [
      {"type": "work", "instruction": "Standalone."}]}]}),
    )
    .await;
    let standalone = created(&made, 0);
    let refused = add_call(
      &db,
      &user_id,
      &granted,
      json!({"additions": [{"at": {"attachTo": link(&second), "index": 0}, "items": [
      {"type": "work", "archetype": link(&standalone)}]}]}),
    )
    .await;
    assert!(
      problems(&refused).iter().any(|problem| problem.contains("Only a recipe can be inherited from")),
      "{refused}"
    );
    let made = add_call(
      &db,
      &user_id,
      &granted,
      json!({"additions": [{"at": {"attachTo": link(&second), "index": 0}, "items": [
      {"type": "work", "archetype": link(&recipe)}]}]}),
    )
    .await;
    created(&made, 0);

    let access = Access { user_id: &user_id, scope: None, granted: Some(&granted) };
    let listing = container_fragments(&db, &access, &table, false).await.unwrap();
    let text = &listing.fragments[0].text;
    assert!(
      text.contains(&format!(
        "\nRecipes: [List the questions.](infumap://{recipe}) (recipe, used by 1 work item: 1 not run)\nColumns: "
      )),
      "{text}"
    );
    let fragments = {
      let db = db.lock().await;
      work_fragments(&db, db.item.get(&recipe).unwrap())
    };
    assert_eq!(
      fragments,
      vec!["Instruction: List the questions.\n\nA recipe: it never runs, and work items inherit from it. It is used by 1 work item: 1 not run.".to_owned()]
    );

    let call = json!({"action": "run", "item": link(&recipe)});
    let result = run(&db, &user_id, None, &granted, &call, async |_| Ok(1)).await;
    assert!(result.contains("is a recipe, which never runs"), "{result}");
    let call = json!({"action": "run", "container": link(&table), "which": "all"});
    let shown = preview(&*db.lock().await, &user_id, None, &granted, &call);
    assert_eq!(shown["entries"][0]["label"], "Run 2 work items", "the recipe isn't among them: {shown}");
  }

  #[tokio::test]
  async fn a_work_item_in_a_call_is_checked_where_it_goes() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Research").await;
    let other = t.page(&home, "Private").await;
    let note = t.note(&page, "A filing", RelationshipToParent::Child).await;
    let hidden = t.note(&other, "Elsewhere", RelationshipToParent::Child).await;
    let user_id = t.user_id.clone();
    let scope =
      crate::web::routes::command::scope::resolve_item_scope(&t.db, &t.user_id, std::slice::from_ref(&page)).unwrap();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let granted = HashSet::from([page.clone()]);
    let into = |item: Value| json!({"additions": [{"at": {"into": link(&page)}, "items": [item]}]});
    let found = async |call: Value| {
      let (result, _) = add::run(&db, None, None, &user_id, Some(&scope), &granted, &call).await;
      problems(&serde_json::from_str(&result).unwrap())
    };

    let some = found(into(json!({"type": "work"}))).await;
    assert!(some[0].contains("needs \"instruction\", or \"archetype\""), "{some:?}");
    let some = found(into(json!({"type": "work", "instruction": "Ask.", "inputs": [{"attached": true}]}))).await;
    assert!(some[0].starts_with("additions[0].items[0].inputs[0]: {\"attached\": true} reads"), "{some:?}");
    let some = found(into(json!({"type": "work", "instruction": "Ask.", "inputs": [{"item": link(&hidden)}]}))).await;
    assert!(some[0].contains("outside this chat's scope"), "{some:?}");
    let some = found(into(json!({"type": "work", "instruction": "Ask.", "inputs": [{"children": link(&note)}]}))).await;
    assert!(some[0].ends_with("is not a page, table or composite."), "{some:?}");
    let some = found(into(json!({"type": "work", "archetype": link(&note)}))).await;
    assert!(some[0].ends_with("is not a work item."), "{some:?}");
    let some =
      found(into(json!({"type": "work", "instruction": "Ask.", "inputs": [{"item": link(&note), "index": 1}]}))).await;
    assert!(some[0].contains("\"index\" goes with \"column\""), "{some:?}");
    let some = found(into(json!({"type": "work", "instruction": "Ask.", "allowNotRelevant": true}))).await;
    assert!(some[0].contains("goes with \"answer\""), "{some:?}");
    let attach = json!({"additions": [{"at": {"attachTo": link(&note)}, "items": [
      {"type": "work", "instruction": "Ask.", "inputs": [{"parent": true}]}]}]});
    assert!(found(attach).await[0].contains("{\"parent\": true} reads the container"));

    let fine = into(json!({"type": "work", "instruction": "Summarize.", "inputs": [{"children": link(&page)}]}));
    assert_eq!(found(fine).await, Vec::<String>::new());
  }

  #[tokio::test]
  async fn fill_and_run_need_somewhere_the_chat_may_write() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Research").await;
    let inner = t.page(&page, "Inside").await;
    let (_, first, _) = filings(&mut t, &page).await;
    let fields = WorkFields {
      instruction: Some("Ask.".to_owned()),
      inputs: Some(vec![WorkInput::Attached]),
      ..Default::default()
    };
    let cell = t
      .add(Item::new_work(
        &first,
        vec![],
        Vector { x: 0, y: 0 },
        6 * GRID_SIZE,
        RelationshipToParent::Attachment,
        fields.clone(),
      ))
      .await;
    let nested = t
      .add(Item::new_work(&inner, vec![], Vector { x: 0, y: 0 }, 6 * GRID_SIZE, RelationshipToParent::Child, fields))
      .await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let nothing = HashSet::new();
    let error =
      |result: String| serde_json::from_str::<Value>(&result).unwrap()["error"].as_str().unwrap_or("").to_owned();

    let refused =
      run(&db, &user_id, None, &nothing, &json!({"action": "fill", "item": link(&cell)}), async |_| Ok(0)).await;
    assert!(error(refused).starts_with("This chat can change only"));
    let refused =
      run(&db, &user_id, None, &nothing, &json!({"action": "run", "item": link(&cell)}), async |_| Ok(0)).await;
    assert!(error(refused).starts_with("This chat can change only"));
    assert!(db.lock().await.item.get(&cell).unwrap().work.as_ref().unwrap().run.is_none());

    // Under a granted page, the work items of pages inside it are left alone.
    let granted = HashSet::from([page.clone()]);
    let queued = Arc::new(Mutex::new(Vec::new()));
    let enqueue = {
      let queued = queued.clone();
      async move |ids: Vec<Uid>| -> Result<usize, String> {
        queued.lock().unwrap().extend(ids.clone());
        Ok(ids.len())
      }
    };
    let result =
      run(&db, &user_id, None, &granted, &json!({"action": "run", "container": link(&page), "which": "all"}), enqueue)
        .await;
    assert_eq!(serde_json::from_str::<Value>(&result).unwrap()["queued"], 1, "{result}");
    assert_eq!(*queued.lock().unwrap(), vec![cell.clone()]);
    assert!(!queued.lock().unwrap().contains(&nested));

    let failing = run(&db, &user_id, None, &granted, &json!({"action": "run", "item": link(&cell)}), async |_| {
      Err("No runner.".to_owned())
    })
    .await;
    assert_eq!(error(failing), "No runner.");
  }

  #[tokio::test]
  async fn a_work_item_reads_as_its_answer_with_its_state() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Research").await;
    let (table, first, second) = filings(&mut t, &page).await;
    let answered = WorkFields {
      instruction: Some("List the questions.".to_owned()),
      run: Some(WorkRun { status: WorkStatus::Done, error: None, ran_at: Some(1), ran_with: None, recipe: None }),
      ..Default::default()
    };
    let cell = t
      .add(Item::new_work(
        &first,
        vec![],
        Vector { x: 0, y: 0 },
        6 * GRID_SIZE,
        RelationshipToParent::Attachment,
        answered,
      ))
      .await;
    let text = "Why did margins fall, and what is the debt?";
    crate::web::routes::command::work_items::test_answers::give_note(&mut t.db, &cell, text).await;
    let failed = WorkFields {
      instruction: Some("List the questions.".to_owned()),
      run: Some(WorkRun {
        status: WorkStatus::Failed,
        error: Some("The model timed out.".to_owned()),
        ran_at: None,
        ran_with: None,
        recipe: None,
      }),
      ..Default::default()
    };
    let other = t
      .add(Item::new_work(
        &second,
        vec![],
        Vector { x: 0, y: 0 },
        6 * GRID_SIZE,
        RelationshipToParent::Attachment,
        failed,
      ))
      .await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let granted = HashSet::from([page.clone()]);
    let access = Access { user_id: &user_id, scope: None, granted: Some(&granted) };

    let listing = container_fragments(&db, &access, &table, false).await.unwrap();
    let text = listing.fragments.iter().map(|fragment| fragment.text.clone()).collect::<Vec<_>>().join("\n");
    assert!(text.contains("| Why did margins fall, and what is the debt?"), "{text}");
    assert!(text.contains("(work item, failed: The model timed out)"), "{text}");

    let db = db.lock().await;
    let fragments = work_fragments(&db, db.item.get(&other).unwrap());
    assert_eq!(
      fragments,
      vec!["Instruction: List the questions.\n\nNo answer: failed: The model timed out.".to_owned()]
    );
    let fragments = work_fragments(&db, db.item.get(&cell).unwrap());
    assert_eq!(
      fragments[0],
      "Instruction: List the questions.\n\nAnswer:\nWhy did margins fall, and what is the debt?"
    );
    let _ = other;
  }
}

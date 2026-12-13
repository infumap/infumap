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

//! The `infumap_work` chat tool: a model applies a recipe, fills like a work item, runs work items, replaces them with
//! their answers (detach), and asks how they stand. Work items and recipes are made with `infumap_add`, and their answers read with the read tools.
//!
//! Apply, fill, edit, remove, run and detach are writes, under the same grant as `infumap_add` and `infumap_update`: apply and fill
//! add work items to places the chat may change, a run writes the answers of work items on one, and detach replaces
//! work items there with their answers. An edit checks the inheriting work items too. Removal also requires
//! the chat's own record of creating the work item. Making work items and
//! running them are separate steps, which apply and fill do one after the other when asked to. Running never waits: the
//! runner works through the queue in the background, and "status" says how far it has got.

mod repair;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infusdk::item::work::{WorkInput, WorkStatus};
use infusdk::item::{Item, ItemType, RelationshipToParent, is_container_item_type};
use infusdk::util::uid::Uid;
use serde_json::{Value, json};

use super::add::InputSpec;
use super::column::Column;
use super::container_fragments::{Access, item_label, item_link, work_state};
use super::grant::Grant;
use super::preview::{Entry, labels, preview_json};
use super::{OpenAiToolFunctionSpec, OpenAiToolSpec, item_id_argument};
use crate::storage::db::Db;
use crate::web::routes::command::scope::ResolvedScope;
use crate::web::routes::command::work_items::{
  ApplyTo, MakePreview, detach_each, detach_refusal, fill_like, inheritors, is_recipe, is_stale_for, left_summary,
  make_instances, preview_apply, preview_fill_like, readable_recipe, run_inputs, work_answer, work_items_under,
};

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
      description:
        "Edit or apply a recipe, remove work items this chat made, fill, run, replace work items with their answers \
        (detach), or see how they stand. How is in the system prompt's \"Work items\". Running never waits for \
        answers: check with \"status\" later."
          .to_owned(),
      parameters: json!({
        "type": "object",
        "properties": {
          "version": { "type": "integer", "enum": [crate::ai::write_contract::VERSION] },
          "action": { "type": "string", "enum": ["apply", "fill", "edit", "remove", "run", "detach", "status"] },
          "recipe": { "type": "string", "description": "For apply or edit: the recipe's infumap:// link." },
          "instruction": { "type": "string", "description": "For edit: the new instruction." },
          "inputs": { "type": "array", "items": { "type": "object" },
            "description": "For edit, replace inputs. Use {\"attached\":true} for the holder, {\"field\":\"Evidence\"} for a sibling, \
              or {\"children\":link,\"field\":\"Summary\"} across children." },
          "field": { "type": "string", "description": "For apply with items or container, create work only where this named attachment is missing. Omit table, column and rows." },
          "table": { "type": "string", "description": "For apply: the table whose column gets the work items." },
          "column": {
            "type": ["integer", "string"],
            "description": "For apply, use a unique heading or copy a column number from the table read. Column 0 is the row itself and cannot be filled."
          },
          "rows": {
            "type": "array",
            "items": { "type": "string" },
            "description": "For apply, with \"table\": only these rows' cells, by their items' infumap:// links."
          },
          "item": {
            "type": "string",
            "description": "For remove: one work item this chat made. For fill: the work item to copy. For run, \
              detach and status: a work item, or a recipe \
              for the work items using it."
          },
          "items": {
            "type": "array",
            "items": { "type": "string" },
            "description": "For remove: work items this chat made. For apply: attach one to each item. \
              For run, detach and status: work items."
          },
          "container": {
            "type": "string",
            "description": "For apply, target direct children of a page, composite or table. Use field for tables. For run, detach and status: \
              the work items under it."
          },
          "which": {
            "type": "string",
            "enum": ["unrun", "stale", "failed", "all"],
            "description": "For run, with \"container\" or a recipe: which of their work items to run. The default \
              is \"unrun\"."
          },
          "run": { "type": "boolean", "description": "For apply and fill: run the work items made, once made." }
        },
        "required": ["version", "action"],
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

/// Where a recipe is applied, as a call names it.
#[derive(Debug, PartialEq)]
enum Place {
  Column { table: Uid, column: Column, rows: Option<Vec<Uid>> },
  Container(Uid),
  Items(Vec<Uid>),
  ContainerField { container: Uid, field: String },
  ItemsField { items: Vec<Uid>, field: String },
}

#[derive(Debug, PartialEq)]
enum Call {
  Apply { recipe: Uid, place: Place, run: bool },
  Fill { item: Uid, run: bool },
  Edit { recipe: Uid, instruction: Option<String>, inputs: Option<Vec<InputSpec>> },
  Remove { items: Vec<Uid> },
  Run { target: Target, which: Option<Which> },
  Detach { target: Target },
  Status { target: Target },
}

fn link(value: &Value, field: &str) -> Result<Uid, String> {
  value
    .as_str()
    .and_then(item_id_argument)
    .ok_or(format!("\"{field}\" is an item's infumap:// link, from a read or an earlier result."))
}

fn links(value: &Value, field: &str) -> Result<Vec<Uid>, String> {
  match value {
    Value::Array(values) if !values.is_empty() => values.iter().map(|value| link(value, field)).collect(),
    _ => Err(format!("\"{field}\" is a list of infumap:// links.")),
  }
}

fn parse(arguments: &Value) -> Result<Call, String> {
  let Some(fields) = arguments.as_object() else { return Err("The arguments are an object.".to_owned()) };
  if let Some((path, example)) = crate::ai::write_contract::obsolete(arguments) {
    return Err(format!("{path} is incompatible with the current write tools. {example}"));
  }
  const KNOWN: [&str; 14] = [
    "version",
    "action",
    "recipe",
    "table",
    "column",
    "field",
    "rows",
    "item",
    "items",
    "container",
    "which",
    "run",
    "instruction",
    "inputs",
  ];
  if let Some(unknown) = fields.keys().find(|key| !KNOWN.contains(&key.as_str())) {
    return Err(format!(
      "There is no field \"{unknown}\". The fields are {}.",
      KNOWN.map(|k| format!("\"{k}\"")).join(", ")
    ));
  }
  let action = fields.get("action").and_then(Value::as_str);
  // Each action takes only its own fields, so a call that means something else is refused rather than half done.
  let allowed: &[&str] = match action {
    Some("apply") => &["recipe", "table", "column", "rows", "items", "container", "field", "run"],
    Some("fill") => &["item", "run"],
    Some("edit") => &["recipe", "instruction", "inputs"],
    Some("remove") => &["item", "items"],
    Some("run") => &["item", "items", "container", "which"],
    Some("detach") | Some("status") => &["item", "items", "container"],
    _ => {
      return Err(
        "\"action\" is \"apply\", \"fill\", \"edit\", \"remove\", \"run\", \"detach\" or \"status\".".to_owned(),
      );
    }
  };
  let action = action.unwrap_or_default();
  if let Some(field) =
    fields.keys().find(|key| *key != "version" && *key != "action" && !allowed.contains(&key.as_str()))
  {
    return Err(format!(
      "{action} takes {}, not \"{field}\".",
      allowed.iter().map(|k| format!("\"{k}\"")).collect::<Vec<_>>().join(", ")
    ));
  }
  let one = |field: &str| fields.get(field).map(|value| link(value, field)).transpose();
  let many = |field: &str| fields.get(field).map(|value| links(value, field)).transpose();
  let run = match fields.get("run") {
    None => false,
    Some(Value::Bool(run)) => *run,
    Some(_) => return Err("\"run\" is true or false.".to_owned()),
  };
  let which = match fields.get("which").map(|value| value.as_str()) {
    None => None,
    Some(Some("unrun")) => Some(Which::Unrun),
    Some(Some("stale")) => Some(Which::Stale),
    Some(Some("failed")) => Some(Which::Failed),
    Some(Some("all")) => Some(Which::All),
    Some(_) => return Err("\"which\" is \"unrun\", \"stale\", \"failed\" or \"all\".".to_owned()),
  };
  // A run, detach or status names its work items one way: one (or a recipe), several, or what is under a container.
  let target = || match (one("item")?, many("items")?, one("container")?) {
    (Some(item), None, None) => Ok(Target::Items(vec![item])),
    (None, Some(items), None) => Ok(Target::Items(items)),
    (None, None, Some(container)) => Ok(Target::Container(container)),
    _ => Err("Name the work items with one of \"item\", \"items\" or \"container\".".to_owned()),
  };
  match action {
    "edit" => {
      let recipe = one("recipe")?.ok_or("Edit needs the recipe's link in \"recipe\".")?;
      let instruction = fields
        .get("instruction")
        .map(|value| {
          value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .ok_or("\"instruction\" must be nonempty text.")
        })
        .transpose()?;
      let inputs = fields.get("inputs").map(super::add::parse_work_inputs).transpose()?;
      if instruction.is_none() && inputs.is_none() {
        return Err("Give a new \"instruction\", \"inputs\", or both.".to_owned());
      }
      Ok(Call::Edit { recipe, instruction, inputs })
    }
    "remove" => match (one("item")?, many("items")?) {
      (Some(item), None) => Ok(Call::Remove { items: vec![item] }),
      (None, Some(items)) => Ok(Call::Remove { items }),
      _ => Err("Remove needs \"item\" or \"items\" naming the work items to trash.".to_owned()),
    },
    "apply" => {
      let recipe = one("recipe")?.ok_or("Apply needs \"recipe\": the recipe's link.")?;
      if let Some(value) = fields.get("field") {
        let field = value
          .as_str()
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .ok_or("Give a nonempty output field name, such as \"Summary\".")?
          .to_owned();
        if ["table", "column", "rows"].iter().any(|key| fields.contains_key(*key)) {
          return Err(
            "For a field, use container with the table link or items with row links. Omit table, column and rows."
              .to_owned(),
          );
        }
        let place = match (one("container")?, many("items")?) {
          (Some(container), None) => Place::ContainerField { container, field },
          (None, Some(items)) => Place::ItemsField { items, field },
          _ => return Err("Apply a field to either items (a list of links) or container (one link).".to_owned()),
        };
        return Ok(Call::Apply { recipe, place, run });
      }
      let column = fields.get("column").map(Column::parse).transpose()?;
      let place = match (one("table")?, column, many("rows")?, one("container")?, many("items")?) {
        (Some(table), Some(column), rows, None, None) => Place::Column { table, column, rows },
        (Some(_), None, _, None, None) => return Err("With \"table\", name the \"column\" too.".to_owned()),
        (None, None, None, Some(container), None) => Place::Container(container),
        (None, None, None, None, Some(items)) => Place::Items(items),
        _ => {
          return Err(
            "Apply to one of: a \"table\" and its \"column\" (and optionally \"rows\"), a \"container\", or \"items\"."
              .to_owned(),
          );
        }
      };
      Ok(Call::Apply { recipe, place, run })
    }
    "fill" => Ok(Call::Fill { item: one("item")?.ok_or("A fill needs \"item\": the work item to copy.")?, run }),
    "run" => {
      let target = target()?;
      if which.is_some() && matches!(&target, Target::Items(items) if items.len() > 1) {
        return Err("\"which\" picks from the work items under a \"container\", or using a recipe.".to_owned());
      }
      Ok(Call::Run { target, which })
    }
    "detach" => Ok(Call::Detach { target: target()? }),
    _ => Ok(Call::Status { target: target()? }),
  }
}

/// The item a link names, as the chat may see it: a link item stands for its target.
fn find<'a>(db: &'a Db, grant: &Grant, id: &Uid) -> Result<&'a Item, String> {
  let access = grant.access();
  db.item
    .get(id)
    .ok()
    .filter(|item| access.can_read(db, item))
    .and_then(|item| access.content(db, item))
    .ok_or_else(|| "This chat cannot read that item. Attach it or send a message from its page.".to_owned())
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
  if !grant.access().can_read_contents(db, item) {
    return Err("This chat cannot read inside that page. Attach it or send a message from it.".to_owned());
  }
  if !is_container_item_type(item.item_type) {
    return Err(format!("{} is not a page, table or composite.", item_link(item)));
  }
  Ok(item)
}

/// Where the work items a run, detach or status names come from.
enum Source<'a> {
  /// Named one by one.
  Named,
  /// Under a container.
  Container(&'a Item),
  /// Using a recipe, wherever they are.
  Recipe(&'a Item),
}

impl Source<'_> {
  /// " under [Filings]", " using [Questions]", or nothing.
  fn phrase(&self) -> String {
    match self {
      Source::Named => String::new(),
      Source::Container(container) => format!(" under {}", item_link(container)),
      Source::Recipe(recipe) => format!(" using {}", item_link(recipe)),
    }
  }

  fn picks(&self) -> bool {
    !matches!(self, Source::Named)
  }
}

/// The work items a run, detach or status names that the chat may see, in order. A recipe named alone stands for the work items
/// using it, through recipes that inherit from it, as far as the chat can see them.
fn targets<'a>(db: &'a Db, grant: &Grant, target: &Target) -> Result<(Vec<&'a Item>, Source<'a>), String> {
  match target {
    Target::Items(ids) => {
      let mut seen = HashSet::new();
      let items = ids.iter().map(|id| find_work_item(db, grant, id)).collect::<Result<Vec<_>, _>>()?;
      if let [recipe] = items[..]
        && is_recipe(recipe)
      {
        let mut instances = inheritors(db, &recipe.owner_id, &recipe.id)
          .into_iter()
          .filter(|item| !is_recipe(item) && grant.access().can_read(db, item))
          .collect::<Vec<_>>();
        // Inheritors come in no particular order; by id, a status lists them the same way each time.
        instances.sort_by(|a, b| a.id.cmp(&b.id));
        return Ok((instances, Source::Recipe(recipe)));
      }
      // Among others, a recipe is a mistake rather than a way of naming its work items.
      if let Some(recipe) = items.iter().find(|item| is_recipe(item)) {
        return Err(format!(
          "{} is a recipe, which never runs and has no answer. Name it alone for the work items using it.",
          item_link(recipe)
        ));
      }
      Ok((items.into_iter().filter(|item| seen.insert(item.id.clone())).collect(), Source::Named))
    }
    Target::Container(id) => {
      let container = find_container(db, grant, id)?;
      let access = grant.access();
      let mut found = Vec::new();
      work_items_under(db, &access, container, &mut found).map_err(|e| e.message().to_owned())?;
      Ok((found, Source::Container(container)))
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
fn named(db: &Db, access: &Access, item: &Item) -> String {
  let holder = (item.relationship_to_parent == RelationshipToParent::Attachment)
    .then(|| item.parent_id.as_ref().and_then(|id| db.item.get(id).ok()))
    .flatten()
    .filter(|holder| access.can_read(db, holder));
  let mut name = item_link(item);
  if let Some(field) = &item.field {
    name.push_str(&format!(" (field {})", Value::from(field.clone())));
  }
  if let Some(holder) = holder {
    name.push_str(&format!(" on {}", item_link(holder)));
  }
  name
}

fn plural(count: usize, one: &str) -> String {
  format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

/// What a run would queue: the work items it names that the chat may change, less those queued or running already.
struct RunPlan<'a> {
  queue: Vec<&'a Item>,
  pending: usize,
  /// Picked, but where the chat may not write: left alone.
  unwritable: usize,
  source: Source<'a>,
}

fn plan_run<'a>(db: &'a Db, grant: &Grant, target: &Target, which: Option<Which>) -> Result<RunPlan<'a>, String> {
  let (items, source) = targets(db, grant, target)?;
  if let Source::Container(container) = source
    && !grant.writable(db, container)
  {
    return Err(grant.unwritable_message(db, container, "run"));
  }
  if which.is_some() && !source.picks() {
    return Err("\"which\" picks from the work items under a \"container\", or using a recipe.".to_owned());
  }
  let which = which.unwrap_or(Which::Unrun);
  let mut plan = RunPlan { queue: Vec::new(), pending: 0, unwritable: 0, source };
  for item in items {
    let picked = match which {
      Which::Unrun => status(item).is_none(),
      Which::Stale => is_stale_for(db, &grant.access(), item),
      Which::Failed => status(item) == Some(WorkStatus::Failed),
      Which::All => true,
    };
    if plan.source.picks() && !picked {
      continue;
    }
    // Named one by one, each must be changeable. Under a container, those in pages inside it are left alone, as the
    // chat may change only what is directly on a granted page; so are a recipe's work items on pages not granted.
    if !grant.writable(db, item) {
      if !plan.source.picks() {
        return Err(grant.unwritable_message(db, item, "run"));
      }
      plan.unwritable += 1;
      continue;
    }
    if pending(item) {
      plan.pending += 1;
    } else {
      run_inputs(db, &grant.access(), item)?;
      plan.queue.push(item);
    }
  }
  Ok(plan)
}

/// What a run's summary says, taken from its plan under the lock, so it can be written once the queueing is done.
struct RunFacts {
  /// " under [Filings]", " using [Questions]", or empty for work items named one by one.
  from: String,
  names: Vec<String>,
  pending: usize,
  unwritable: usize,
}

impl RunPlan<'_> {
  fn facts(&self, db: &Db, access: &Access) -> RunFacts {
    RunFacts {
      from: self.source.phrase(),
      names: self.queue.iter().map(|item| named(db, access, item)).collect(),
      pending: self.pending,
      unwritable: self.unwritable,
    }
  }
}

fn run_summary(facts: &RunFacts, which: Option<Which>, queued: usize) -> String {
  let mut summary = if !facts.from.is_empty() {
    let kind = match which.unwrap_or(Which::Unrun) {
      Which::Unrun => "never run ",
      Which::Stale => "out-of-date ",
      Which::Failed => "failed ",
      Which::All => "",
    };
    let work_items = if queued == 1 { "work item" } else { "work items" };
    format!("Queued {queued} {kind}{work_items}{}.", facts.from)
  } else if facts.names.is_empty() {
    "Queued nothing.".to_owned()
  } else {
    format!("Queued {}: {}.", plural(queued, "work item"), facts.names.join(", "))
  };
  if facts.pending > 0 {
    let were = if facts.pending == 1 { "1 was".to_owned() } else { format!("{} were", facts.pending) };
    summary.push_str(&format!(" {were} already queued or running, and left as they are."));
  }
  if facts.unwritable > 0 {
    summary.push_str(&format!(
      " {} on pages this chat can't change {} left alone.",
      plural(facts.unwritable, "work item"),
      if facts.unwritable == 1 { "was" } else { "were" }
    ));
  }
  if queued > 0 {
    summary.push_str(" They run in the background; check with \"status\" before reading their answers.");
  }
  summary
}

/// What a detach would do: of the work items it names that the chat may change, those it would replace with their
/// answers, and those it would leave, with why.
struct DetachPlan<'a> {
  replace: Vec<&'a Item>,
  left: Vec<(&'a Item, String)>,
  /// Picked, but where the chat may not write: left alone.
  unwritable: usize,
  source: Source<'a>,
}

fn plan_detach<'a>(db: &'a Db, grant: &Grant, target: &Target) -> Result<DetachPlan<'a>, String> {
  let (items, source) = targets(db, grant, target)?;
  if let Source::Container(container) = source
    && !grant.writable(db, container)
  {
    return Err(grant.unwritable_message(db, container, "changed"));
  }
  let mut plan = DetachPlan { replace: Vec::new(), left: Vec::new(), unwritable: 0, source };
  for item in items {
    // As for a run: named one by one, each must be changeable; picked, those the chat can't change are left alone.
    if !grant.writable(db, item) {
      if !plan.source.picks() {
        return Err(grant.unwritable_message(db, item, "changed"));
      }
      plan.unwritable += 1;
      continue;
    }
    match detach_refusal(db, item) {
      Some(why) => plan.left.push((item, why)),
      None => plan.replace.push(item),
    }
  }
  Ok(plan)
}

/// What a detach did, or would do: `replaced` work items replaced, and why each of the rest was left.
fn detach_summary(from: &str, replaced: usize, left: &[&str], unwritable: usize) -> String {
  let mut summary = format!(
    "Replaced {}{from} with {}.",
    plural(replaced, "work item"),
    if replaced == 1 { "its answer" } else { "their answers" }
  );
  if !left.is_empty() {
    summary.push_str(&format!(" Left {}: {}", left.len(), left_summary(left)));
  }
  if unwritable > 0 {
    summary.push_str(&format!(
      " {} on pages this chat can't change {} left alone.",
      plural(unwritable, "work item"),
      if unwritable == 1 { "was" } else { "were" }
    ));
  }
  if replaced > 0 {
    summary.push_str(
      " Each answer is now an ordinary item, under its work item's link, that can be read and changed; the work item \
       and its recipe are gone.",
    );
  }
  summary
}

fn source_label(db: &Db, access: &Access, id: &Uid) -> String {
  db.item
    .get(id)
    .ok()
    .filter(|item| access.can_read(db, item))
    .and_then(|item| access.content(db, item))
    .map(item_label)
    .unwrap_or_else(|| "unavailable".to_owned())
}

/// Add, edit and run approvals describe the same input in the same terms.
pub(super) fn input_label(db: &Db, access: &Access, input: &WorkInput) -> String {
  let label = |id: &Uid| source_label(db, access, id);
  match input {
    WorkInput::Attached => "attached item in each placement".to_owned(),
    WorkInput::Parent => "parent container".to_owned(),
    WorkInput::Cell(name) => format!("old cell “{name}” needs repair"),
    WorkInput::Field(field) => format!("field {field:?} on the same item"),
    WorkInput::ChildrenField { container_id, field } => {
      format!("field {field:?} on each child of {}", label(container_id))
    }
    WorkInput::Item(id) => label(id),
    WorkInput::Children(id) => format!("children and attachments of {}", label(id)),
    WorkInput::Column { table_id, index } => format!("old column {index} of {} needs repair", label(table_id)),
    WorkInput::DeletedColumn { .. } => "deleted column needs repair".to_owned(),
  }
}

/// A batch often has the same recipe in every row. Group by what will actually be sent,
/// keeping overrides separate even when the work items inherit from the same recipe.
fn run_preview(
  db: &Db,
  grant: &Grant,
  context: &super::WriteContext,
  summary: &str,
  first: Entry,
  sources: &[&Item],
  replacing: usize,
) -> Value {
  let access = grant.access();
  let chat = context.chat.and_then(|(data, _)| data.work_model.as_ref());
  let mut entries = vec![first];
  let mut warnings = Vec::new();
  let mut groups = HashMap::new();
  for source in sources {
    let recipe = match readable_recipe(db, &access, source) {
      Ok(recipe) => recipe,
      Err(message) => return json!({ "problems": [message] }),
    };
    let inputs = recipe
      .inputs
      .iter()
      .flat_map(|inputs| &inputs.value)
      .map(|input| input_label(db, &access, input))
      .collect::<Vec<_>>();
    let selected =
      recipe.model.as_ref().map(|model| (model.value.backend.as_str(), model.value.model.as_str())).or_else(|| {
        context
          .default_model
          .as_ref()
          .map(|model| (model.backend.as_str(), model.model.as_deref().unwrap_or("provider default")))
      });
    let model = match selected {
      Some((backend, model)) => format!("{backend} / {model}"),
      None => "no default model available".to_owned(),
    };
    let instruction = recipe.instruction.as_ref().map_or("", |instruction| instruction.value.trim());
    let mut lines = vec![
      format!("Instruction: {instruction}"),
      format!("Inputs: {}", if inputs.is_empty() { "none".to_owned() } else { inputs.join(", ") }),
      format!("Model: {model}{}", if recipe.model.is_none() { " (account default at run time)" } else { "" }),
    ];
    let recipe_id = if is_recipe(source) { Some(&source.id) } else { recipe.chain.first() };
    if let Some(id) = recipe_id {
      lines.insert(0, format!("Recipe: {}", source_label(db, &access, id)));
    }
    if let Some((index, count)) = groups.get_mut(&lines) {
      *count += 1;
      let entry: &mut Entry = &mut entries[*index];
      entry.label = format!("{count} work items");
      continue;
    }
    if let Some(chat) = chat
      && selected != Some((&chat.backend[..], &chat.model[..]))
    {
      let warning = format!("Work uses {model}. This chat uses {} / {}.", chat.backend, chat.model);
      if !warnings.contains(&warning) {
        warnings.push(warning);
      }
    }
    groups.insert(lines.clone(), (entries.len(), 1usize));
    entries.push(Entry { label: item_label(source), lines });
  }
  if replacing > 0 {
    warnings.push(format!("This run can replace {}.", plural(replacing, "existing answer")));
  } else if let Some(entry) = entries.get_mut(1) {
    entry.lines.push("No existing answers will be replaced.".to_owned());
  }
  preview_json(summary, entries, &warnings)
}

fn made_preview(db: &Db, grant: &Grant, context: &super::WriteContext, planned: &Planned, run: bool) -> Value {
  let mut summary = made_summary(db, planned);
  if planned.preview.added > 0 {
    summary.push_str(if run { " These will be queued to run." } else { " They haven't run: run them with \"run\"." });
  }
  let first = Entry { label: item_label(planned.from), lines: made_lines(planned, run) };
  if run && planned.preview.added > 0 {
    run_preview(db, grant, context, &summary, first, &[planned.from], 0)
  } else {
    preview_json(&summary, vec![first], &[])
  }
}

/// What a call would do, for the user to approve: planned as it would run, without writing anything.
pub(super) fn preview<'a>(
  db: &Db,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  context: impl Into<super::WriteContext<'a>>,
  arguments: &Value,
) -> Value {
  let context = context.into();
  let grant = Grant { user_id, scope, granted: context.granted };
  let refused = |message: String| json!({ "problems": [labels(&message)] });
  match parse(arguments) {
    Err(message) => refused(message),
    Ok(Call::Edit { recipe, instruction, inputs }) => match repair::edit(db, &grant, &recipe, instruction, inputs) {
      Ok(edit) => edit.preview(db, &grant),
      Err(message) => refused(message),
    },
    Ok(Call::Remove { items }) => match repair::remove(db, &grant, &context.created_work(), &items) {
      Ok(plan) => repair::remove_preview(db, &grant, &plan),
      Err(message) => refused(message),
    },
    Ok(Call::Apply { recipe, place, run }) => match plan_apply(db, &grant, &recipe, &place) {
      Err(message) => refused(message),
      Ok(planned) => made_preview(db, &grant, &context, &planned, run),
    },
    Ok(Call::Fill { item, run }) => match plan_fill(db, &grant, &item) {
      Err(message) => refused(message),
      Ok(planned) => made_preview(db, &grant, &context, &planned, run),
    },
    Ok(Call::Run { target, which }) => match plan_run(db, &grant, &target, which) {
      Err(message) => refused(message),
      Ok(plan) => {
        let summary = run_summary(&plan.facts(db, &grant.access()), which, plan.queue.len());
        let mut names = plan
          .queue
          .iter()
          .take(MAX_PREVIEW_LABELS)
          .map(|item| labels(&named(db, &grant.access(), item)))
          .collect::<Vec<_>>();
        if plan.queue.len() > MAX_PREVIEW_LABELS {
          names.push(format!("and {} more", plan.queue.len() - MAX_PREVIEW_LABELS));
        }
        let label = format!("Run {}", plural(plan.queue.len(), "work item"));
        let lines = if names.is_empty() { vec!["nothing to run".to_owned()] } else { vec![names.join(", ")] };
        let replacing = plan.queue.iter().filter(|item| work_answer(db, item).is_some()).count();
        run_preview(db, &grant, &context, &summary, Entry { label, lines }, &plan.queue, replacing)
      }
    },
    Ok(Call::Detach { target }) => match plan_detach(db, &grant, &target) {
      Err(message) => refused(message),
      Ok(plan) => {
        let left = plan.left.iter().map(|(_, why)| why.as_str()).collect::<Vec<_>>();
        let summary = detach_summary(&plan.source.phrase(), plan.replace.len(), &left, plan.unwritable);
        let mut names = plan
          .replace
          .iter()
          .take(MAX_PREVIEW_LABELS)
          .map(|item| labels(&named(db, &grant.access(), item)))
          .collect::<Vec<_>>();
        if plan.replace.len() > MAX_PREVIEW_LABELS {
          names.push(format!("and {} more", plan.replace.len() - MAX_PREVIEW_LABELS));
        }
        let with = if plan.replace.len() == 1 { "its answer" } else { "their answers" };
        let label = format!("Replace {} with {with}", plural(plan.replace.len(), "work item"));
        let mut lines = if names.is_empty() { vec!["nothing to replace".to_owned()] } else { vec![names.join(", ")] };
        if !left.is_empty() {
          lines.push(format!("{} left: {}", plural(left.len(), "work item"), left_summary(&left)));
        }
        // Detach writes no undo: what made the answer is gone, and a run can't make the same answer again anyway.
        let warnings = match plan.replace.is_empty() {
          true => vec![],
          false => vec!["This can't be undone.".to_owned()],
        };
        preview_json(&summary, vec![Entry { label, lines }], &warnings)
      }
    },
    // Status only reads, so it is never asked about; this is here for completeness.
    Ok(Call::Status { .. }) => preview_json("Reads how the work items stand.", vec![], &[]),
  }
}

/// Work items to make, checked as the chat may write there: what they come from (the recipe, or the work item copied),
/// whether they are a recipe's, and what making them would do.
struct Planned<'a> {
  from: &'a Item,
  applying: bool,
  /// The ids the server takes: for apply, the place; for fill, the work item.
  to: Option<ApplyTo>,
  preview: MakePreview,
  /// For items picked one by one: how many.
  items: usize,
}

fn plan_apply<'a>(db: &'a Db, grant: &Grant, recipe: &Uid, place: &Place) -> Result<Planned<'a>, String> {
  let recipe = find_work_item(db, grant, recipe)?;
  if !is_recipe(recipe) {
    return Err(format!(
      "{} is not a recipe. To copy it into the places beside it, use \"fill\"; to make a recipe, add a work item with \
       \"recipe\": true.",
      item_link(recipe)
    ));
  }
  readable_recipe(db, &grant.access(), recipe)?;
  let writable = |item: &Item| match grant.writable(db, item) {
    true => Ok(()),
    false => Err(grant.unwritable_message(db, item, "added to")),
  };
  let (to, items) = match place {
    Place::Column { table, column, rows } => {
      let table = find_container(db, grant, table)?;
      writable(table)?;
      let column = column.in_table(table)?;
      let rows = match rows {
        None => None,
        Some(rows) => {
          Some(rows.iter().map(|row| find(db, grant, row).map(|row| row.id.clone())).collect::<Result<_, _>>()?)
        }
      };
      (ApplyTo::Column { table: table.id.clone(), column, rows }, 0)
    }
    Place::Container(container) | Place::ContainerField { container, .. } => {
      let container = find_container(db, grant, container)?;
      writable(container)?;
      let id = container.id.clone();
      let target = match place {
        Place::ContainerField { field, .. } => ApplyTo::ContainerField { container: id, field: field.clone() },
        _ => ApplyTo::Container(id),
      };
      (target, 0)
    }
    Place::Items(items) | Place::ItemsField { items, .. } => {
      let mut ids = Vec::new();
      for id in items {
        let item = find(db, grant, id)?;
        if matches!(place, Place::ItemsField { .. }) && &item.id != id {
          return Err("A link has no fields of its own. Give the original item's link in items.".to_owned());
        }
        writable(item)?;
        ids.push(item.id.clone());
      }
      let count = ids.iter().collect::<HashSet<_>>().len();
      let target = match place {
        Place::ItemsField { field, .. } => ApplyTo::ItemsField { items: ids, field: field.clone() },
        _ => ApplyTo::Items(ids),
      };
      (target, count)
    }
  };
  let preview = preview_apply(db, grant, &recipe.id, &to).map_err(|e| e.message().to_owned())?;
  Ok(Planned { from: recipe, applying: true, to: Some(to), preview, items })
}

/// Where a fill goes, checked as the chat may write there.
fn plan_fill<'a>(db: &'a Db, grant: &Grant, item: &Uid) -> Result<Planned<'a>, String> {
  let source = find_work_item(db, grant, item)?;
  if is_recipe(source) {
    return Err(format!(
      "{} is a recipe: apply it, to a table's column, a container or items, rather than fill like it.",
      item_link(source)
    ));
  }
  readable_recipe(db, &grant.access(), source)?;
  let preview = preview_fill_like(db, grant, &source.id).map_err(|e| e.message().to_owned())?;
  if let Some(container_id) = &preview.container_id {
    let target = db.item.get(container_id).map_err(|e| e.message().to_owned())?;
    if !grant.writable(db, target) {
      return Err(grant.unwritable_message(db, target, "filled"));
    }
  }
  Ok(Planned { from: source, applying: false, to: None, preview, items: 0 })
}

/// Where the work items went: "column \"Questions\" of [Filings]", "the items of [Research]", "3 items".
fn made_place(db: &Db, planned: &Planned) -> String {
  let into = planned.preview.container_id.as_ref().and_then(|id| db.item.get(id).ok()).map(item_link);
  if let Some(field) = &planned.preview.field {
    let targets = match (&planned.to, into) {
      (_, Some(link)) => format!("children of {link}"),
      (Some(ApplyTo::ItemsField { items, .. }), _) if planned.items <= MAX_PREVIEW_LABELS => {
        let mut seen = HashSet::new();
        items
          .iter()
          .filter(|id| seen.insert(*id))
          .filter_map(|id| db.item.get(id).ok())
          .map(item_link)
          .collect::<Vec<_>>()
          .join(", ")
      }
      _ => plural(planned.items, "item"),
    };
    return format!("field {field:?} on {targets}");
  }
  match (&planned.preview.column, into) {
    (Some(column), Some(into)) => format!("{column} of {into}"),
    (None, Some(into)) => format!("the items of {into}"),
    _ => plural(planned.items, "item"),
  }
}

fn made_summary(db: &Db, planned: &Planned) -> String {
  let added = planned.preview.added;
  let made_as = match (planned.applying, planned.from.work.as_ref().and_then(|work| work.archetype_id.as_ref())) {
    (true, _) => format!("each using the recipe {}", item_link(planned.from)),
    (false, Some(recipe)) => match db.item.get(recipe) {
      Ok(recipe) => format!("each like {}, using the recipe {}", item_link(planned.from), item_link(recipe)),
      Err(_) => format!("each like {}", item_link(planned.from)),
    },
    (false, None) => format!("each like {}", item_link(planned.from)),
  };
  let mut summary = format!("Added {} to {}, {made_as}.", plural(added, "work item"), made_place(db, planned));
  let skipped = planned.preview.skipped;
  if skipped > 0 {
    summary.push_str(&match planned.preview.column {
      _ if planned.preview.field.is_some() => format!(" Skipped {} already occupied.", plural(skipped, "field")),
      Some(_) => format!(" Skipped {} already holding something.", plural(skipped, "cell")),
      None => format!(" Skipped {} that already had one.", plural(skipped, "item")),
    });
  }
  if planned.preview.ineligible > 0 {
    summary.push_str(&format!(
      " Skipped {} unable to hold attachments, including links.",
      plural(planned.preview.ineligible, "item")
    ));
  }
  if planned.preview.unwritable > 0 {
    summary
      .push_str(&format!(" Left {} outside this chat's write access.", plural(planned.preview.unwritable, "place")));
  }
  summary
}

fn made_lines(planned: &Planned, run: bool) -> Vec<String> {
  let mut line = format!("{} added", plural(planned.preview.added, "work item"));
  if !planned.applying {
    line.push_str(", each like this one");
  }
  if planned.preview.skipped > 0 {
    line.push_str(&format!(", {} skipped", plural(planned.preview.skipped, "place")));
  }
  let mut lines = vec![line];
  if planned.preview.ineligible > 0 {
    lines.push(format!("{} cannot hold attachments", plural(planned.preview.ineligible, "item")));
  }
  if planned.preview.unwritable > 0 {
    lines.push(format!("{} outside this chat's write access", plural(planned.preview.unwritable, "place")));
  }
  if run && planned.preview.added > 0 {
    lines.push("and run".to_owned());
  }
  lines
}

/// Runs a call: the result for the model. `enqueue` queues work items with the server's runner, returning how many it
/// queued, or why it can't.
pub(super) async fn run<'a>(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  context: impl Into<super::WriteContext<'a>>,
  arguments: &Value,
  enqueue: impl AsyncFnOnce(Vec<Uid>) -> Result<usize, String>,
) -> String {
  let error = |message: String| json!({ "error": message }).to_string();
  let call = match parse(arguments) {
    Ok(call) => call,
    Err(message) => return error(message),
  };
  let context = context.into();
  let grant = Grant { user_id, scope, granted: context.granted };
  match call {
    Call::Edit { recipe, instruction, inputs } => {
      let mut db = db.lock().await;
      let edit = match repair::edit(&db, &grant, &recipe, instruction, inputs) {
        Ok(edit) => edit,
        Err(message) => return error(message),
      };
      let (summary, follow_up) = match edit.write(&mut db).await {
        Ok(result) => result,
        Err(e) => return error(e.message().to_owned()),
      };
      drop(db);
      follow_up.queue();
      json!({ "summary": summary }).to_string()
    }
    Call::Remove { items } => {
      let mut db = db.lock().await;
      let plan = match repair::remove(&db, &grant, &context.created_work(), &items) {
        Ok(plan) => plan,
        Err(message) => return error(message),
      };
      let count = plan.items.len();
      let done = match repair::write_removal(&mut db, &grant, plan).await {
        Ok(done) => done,
        Err(e) => return error(e.message().to_owned()),
      };
      drop(db);
      done.finish();
      json!({ "summary": format!("Moved {} to Trash.", plural(count, "work item")), "removed": count }).to_string()
    }
    Call::Apply { .. } | Call::Fill { .. } => {
      let run = matches!(call, Call::Apply { run: true, .. } | Call::Fill { run: true, .. });
      let (mut summary, made, field) = {
        let mut db = db.lock().await;
        let planned = match &call {
          Call::Apply { recipe, place, .. } => plan_apply(&db, &grant, recipe, place),
          Call::Fill { item, .. } => plan_fill(&db, &grant, item),
          _ => unreachable!(),
        };
        let (summary, from, to, field) = match planned {
          // Say what was written first. Queueing can fail after the work items exist.
          Ok(planned) => (made_summary(&db, &planned), planned.from.id.clone(), planned.to, planned.preview.field),
          Err(message) => return error(message),
        };
        let made = match to {
          Some(to) => make_instances(&mut db, &grant, &from, &to).await,
          None => fill_like(&mut db, &grant, &from).await,
        };
        match made {
          Ok(made) => (summary, made, field),
          Err(e) => return error(e.message().to_owned()),
        }
      };
      // The lock is released first: queueing writes each work item's status, under the lock itself. The work items are
      // made already, so a runner that can't take them leaves them unrun, which the result says.
      context.record_work(made.ids.clone());
      let queued = match run && !made.ids.is_empty() {
        true => enqueue(made.ids.clone()).await,
        false => Ok(0),
      };
      if !run && !made.ids.is_empty() {
        summary.push_str(" They haven't run: run them with \"run\".");
      }
      let links = made.ids.iter().take(MAX_PREVIEW_LABELS).map(|id| format!("infumap://{id}")).collect::<Vec<_>>();
      let mut result = json!({ "summary": summary, "added": made.ids.len(), "items": links,
        "skipped": made.skipped, "ineligible": made.ineligible, "unwritable": made.unwritable, "queued": 0 });
      if let Some(field) = field {
        result["field"] = Value::String(field);
      }
      if made.ids.len() > links.len() {
        result["more"] = json!(made.ids.len() - links.len());
      }
      match queued {
        Ok(count) => {
          result["queued"] = json!(count);
          if run && !made.ids.is_empty() {
            result["summary"] =
              Value::String(format!("{summary} Queued {count}. Check status before reading the answers."));
          }
        }
        Err(message) => {
          result["error"] =
            Value::String(format!("Added {}, but couldn't run them: {message}", plural(made.ids.len(), "work item")));
        }
      }
      result.to_string()
    }
    Call::Run { target, which } => {
      let (ids, facts) = {
        let db = db.lock().await;
        match plan_run(&db, &grant, &target, which) {
          Ok(plan) => {
            (plan.queue.iter().map(|item| item.id.clone()).collect::<Vec<_>>(), plan.facts(&db, &grant.access()))
          }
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
    Call::Detach { target } => {
      let mut db = db.lock().await;
      let (ids, mut left, unwritable, from) = match plan_detach(&db, &grant, &target) {
        Ok(plan) => (
          plan.replace.iter().map(|item| item.id.clone()).collect::<Vec<_>>(),
          plan.left.iter().map(|(item, why)| (item.id.clone(), why.clone())).collect::<Vec<_>>(),
          plan.unwritable,
          plan.source.phrase(),
        ),
        Err(message) => return error(message),
      };
      let done = match detach_each(&mut db, &user_id.to_owned(), ids).await {
        Ok(done) => done,
        Err(e) => return error(e.message().to_owned()),
      };
      // Planned under the same hold of the lock, so detach leaves none the plan didn't: a guard.
      left.extend(done.skipped.into_iter().map(|skipped| (skipped.id, skipped.why)));
      let whys = left.iter().map(|(_, why)| why.as_str()).collect::<Vec<_>>();
      let summary = detach_summary(&from, done.detached.len(), &whys, unwritable);
      let left = left
        .iter()
        .take(MAX_STATUS_LINES)
        .map(|(id, why)| match db.item.get(id) {
          Ok(item) => json!({ "item": named(&db, &grant.access(), item), "why": why }),
          Err(_) => json!({ "item": format!("infumap://{id}"), "why": why }),
        })
        .collect::<Vec<_>>();
      json!({ "summary": summary, "replaced": done.detached.len(), "left": left }).to_string()
    }
    Call::Status { target } => {
      let db = db.lock().await;
      match targets(&db, &grant, &target) {
        Ok((items, source)) => status_text(&db, &grant.access(), &items, &source),
        Err(message) => error(message),
      }
    }
  }
}

/// How the work items stand: a count of each state, then a line each, those needing attention first.
fn status_text(db: &Db, access: &Access, items: &[&Item], source: &Source) -> String {
  if items.is_empty() {
    return match source {
      Source::Named => "There are no work items.".to_owned(),
      Source::Container(container) => format!("There are no work items under {}.", item_link(container)),
      Source::Recipe(recipe) => format!("No work items use {}.", item_link(recipe)),
    };
  }
  let mut counts: Vec<(&str, usize)> = Vec::new();
  let mut count = |state: &'static str| match counts.iter_mut().find(|(name, _)| *name == state) {
    Some((_, n)) => *n += 1,
    None => counts.push((state, 1)),
  };
  let mut lines = Vec::new();
  for item in items {
    let stale = is_stale_for(db, access, item);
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
    lines.push((settled, format!("- {}: {}", named(db, access, item), work_state(db, access, item))));
  }
  // Stable, so each group keeps the order the items are in.
  lines.sort_by_key(|(settled, _)| *settled);
  let under = source.phrase();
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
      .map(|name| TableColumn { width_gr: 6 * GRID_SIZE, name: (*name).to_owned(), field: None, align: None })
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
    let (result, _) = add::run(db, None, None, user_id, None, granted, &call, None).await;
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
      Ok(Call::Fill { item: id.to_owned(), run: false })
    );
    assert_eq!(
      call(json!({"action": "run", "container": id, "which": "stale"})),
      Ok(Call::Run { target: Target::Container(id.to_owned()), which: Some(Which::Stale) })
    );
    assert_eq!(
      call(json!({"action": "status", "items": [id]})),
      Ok(Call::Status { target: Target::Items(vec![id.to_owned()]) })
    );
    // One item may be a recipe, which stands for its work items: whether it is one is checked when planned.
    assert_eq!(
      call(json!({"action": "run", "item": id, "which": "stale"})),
      Ok(Call::Run { target: Target::Items(vec![id.to_owned()]), which: Some(Which::Stale) })
    );
    assert!(call(json!({"action": "run", "items": [id, id], "which": "stale"})).unwrap_err().contains("\"which\""));
    assert_eq!(
      call(json!({"action": "apply", "recipe": id, "table": id, "column": "Questions", "rows": [id], "run": true})),
      Ok(Call::Apply {
        recipe: id.to_owned(),
        place: Place::Column {
          table: id.to_owned(),
          column: Column::Name("Questions".to_owned()),
          rows: Some(vec![id.to_owned()])
        },
        run: true
      })
    );
    assert_eq!(
      call(json!({"action": "apply", "recipe": id, "items": [id]})),
      Ok(Call::Apply { recipe: id.to_owned(), place: Place::Items(vec![id.to_owned()]), run: false })
    );
    assert!(call(json!({"action": "apply", "recipe": id, "table": id})).unwrap_err().contains("\"column\""));
    assert!(
      call(json!({"action": "apply", "recipe": id, "container": id, "items": [id]})).unwrap_err().contains("one of")
    );
    assert!(call(json!({"action": "apply", "table": id, "column": 1})).unwrap_err().contains("\"recipe\""));
    assert!(call(json!({"action": "fill", "item": id, "container": id})).unwrap_err().contains("not \"container\""));
    assert!(call(json!({"action": "status", "item": id, "run": true})).unwrap_err().contains("not \"run\""));
    assert!(call(json!({"action": "fill", "item": id, "run": "yes"})).unwrap_err().contains("true or false"));
    assert!(call(json!({"action": "run", "item": id, "container": id})).unwrap_err().contains("one of"));
    assert!(call(json!({"action": "fill"})).unwrap_err().contains("\"item\""));
    assert!(call(json!({"action": "go"})).unwrap_err().contains("\"action\""));
    assert!(call(json!({"action": "run", "item": "x"})).unwrap_err().contains("infumap://"));
    assert!(call(json!({"action": "run", "item": id, "wait": true})).unwrap_err().contains("\"wait\""));
    assert_eq!(
      call(json!({"action": "detach", "container": id})),
      Ok(Call::Detach { target: Target::Container(id.to_owned()) })
    );
    assert!(call(json!({"action": "detach", "item": id, "which": "all"})).unwrap_err().contains("not \"which\""));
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
      "Added 1 work item to column \"Questions\" of Filings, each like Questions. They haven't run: run them with \"run\".",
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

    // A recipe named alone stands for the work items using it; among others, it is a mistake.
    let call = json!({"action": "run", "item": link(&recipe)});
    let result = run(&db, &user_id, None, &granted, &call, async |ids: Vec<Uid>| Ok(ids.len())).await;
    assert!(result.contains("Queued 1 never run work item using [List the questions.]"), "{result}");
    let call = json!({"action": "run", "items": [link(&recipe), link(&standalone)]});
    let result = run(&db, &user_id, None, &granted, &call, async |_| Ok(0)).await;
    assert!(result.contains("is a recipe, which never runs and has no answer. Name it alone"), "{result}");
    let call = json!({"action": "run", "item": link(&standalone), "which": "all"});
    let result = run(&db, &user_id, None, &granted, &call, async |_| Ok(0)).await;
    assert!(result.contains("picks from the work items under"), "{result}");
    let call = json!({"action": "run", "container": link(&table), "which": "all"});
    let shown = preview(&*db.lock().await, &user_id, None, &granted, &call);
    assert_eq!(shown["entries"][0]["label"], "Run 2 work items", "the recipe isn't among them: {shown}");
  }

  /// The usual way with a recipe: tried on one row, then applied to the column and run, made and queued in one call.
  #[tokio::test]
  async fn a_chat_tries_a_recipe_on_one_row_then_applies_it_to_the_column_and_runs_it() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Research").await;
    let (table, first, second) = filings(&mut t, &page).await;
    let third = t.note(&table, "2025 annual report", RelationshipToParent::Child).await;
    let recipe = WorkFields {
      recipe: true,
      instruction: Some("List the questions.".to_owned()),
      inputs: Some(vec![WorkInput::Attached]),
      ..Default::default()
    };
    let recipe = t
      .add(Item::new_work(
        &table,
        vec![],
        Vector { x: 0, y: 0 },
        6 * GRID_SIZE,
        RelationshipToParent::Attachment,
        recipe,
      ))
      .await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let granted = HashSet::from([page.clone()]);
    let queued = Arc::new(Mutex::new(Vec::new()));
    let enqueue = || {
      let queued = queued.clone();
      async move |ids: Vec<Uid>| -> Result<usize, String> {
        queued.lock().unwrap().extend(ids.clone());
        Ok(ids.len())
      }
    };
    let call = |extra: Value| {
      let mut call = json!({"action": "apply", "recipe": link(&recipe), "table": link(&table), "column": "Questions"});
      call.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
      call
    };

    let one_row = call(json!({"rows": [link(&first)], "run": true}));
    let shown = preview(&*db.lock().await, &user_id, None, &granted, &one_row);
    assert_eq!(shown["entries"][0]["lines"], json!(["1 work item added", "and run"]), "{shown}");
    let result: Value = serde_json::from_str(&run(&db, &user_id, None, &granted, &one_row, enqueue()).await).unwrap();
    assert_eq!((result["added"].as_u64(), result["queued"].as_u64()), (Some(1), Some(1)), "{result}");
    assert!(
      result["summary"].as_str().unwrap().starts_with("Added 1 work item to column \"Questions\" of [Filings]"),
      "{result}"
    );

    // The rest of the column; the row tried is skipped, as its cell now holds something.
    let column = call(json!({"run": true}));
    let shown = preview(&*db.lock().await, &user_id, None, &granted, &column);
    assert!(
      shown["summary"]
        .as_str()
        .unwrap()
        .contains("each using the recipe List the questions.. Skipped 1 cell already holding something."),
      "{shown}"
    );
    let result: Value = serde_json::from_str(&run(&db, &user_id, None, &granted, &column, enqueue()).await).unwrap();
    assert_eq!(
      (result["added"].as_u64(), result["skipped"].as_u64(), result["queued"].as_u64()),
      (Some(2), Some(1), Some(2))
    );
    assert_eq!(queued.lock().unwrap().len(), 3);
    {
      let db = db.lock().await;
      for row in [&first, &second, &third] {
        let cells = db.item.get_attachments(row).unwrap();
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0].work.as_ref().unwrap().archetype_id.as_ref(), Some(&recipe));
      }
    }

    // Status on the recipe counts the work items using it, wherever they are.
    let status =
      run(&db, &user_id, None, &granted, &json!({"action": "status", "item": link(&recipe)}), async |_| Ok(0)).await;
    assert!(status.starts_with("3 work items using [List the questions.]"), "{status}");

    // Unnamed columns go by number, and the row items' own column is refused.
    let refused = run(&db, &user_id, None, &granted, &call(json!({"column": 0})), async |_| Ok(0)).await;
    assert!(refused.contains("Column 0 is the rows' own items"), "{refused}");
    let refused = run(&db, &user_id, None, &granted, &call(json!({"column": "Due"})), async |_| Ok(0)).await;
    assert!(
      refused.contains("has no column \\\"Due\\\". Its columns are 0 \\\"Filing\\\", 1 \\\"Questions\\\""),
      "{refused}"
    );
    // Where the chat may not write, nothing is made.
    let refused = run(&db, &user_id, None, &HashSet::new(), &call(json!({})), async |_| Ok(0)).await;
    assert!(refused.contains("This chat can change only"), "{refused}");
    // A runner that can't take them leaves them made, and says so.
    let fourth = {
      let mut db = db.lock().await;
      let note = Item::new_note(
        &table,
        vec![255],
        Vector { x: 0, y: 0 },
        GRID_SIZE,
        RelationshipToParent::Child,
        "2026",
        infusdk::item::NoteFlags::None,
        None,
      );
      let note = Item { owner_id: user_id.clone(), ..note };
      let id = note.id.clone();
      db.item.add(note).await.unwrap();
      id
    };
    let failing = run(&db, &user_id, None, &granted, &column, async |_| Err("No runner.".to_owned())).await;
    assert!(failing.contains("Added 1 work item, but couldn't run them: No runner."), "{failing}");
    assert_eq!(db.lock().await.item.get_attachments(&fourth).unwrap().len(), 1);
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
      let (result, _) = add::run(&db, None, None, &user_id, Some(&scope), &granted, &call, None).await;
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
      run: Some(WorkRun {
        status: WorkStatus::Done,
        error: None,
        ran_at: Some(1),
        ran_with: None,
        recipe: None,
        model: None,
      }),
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
        model: None,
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

  fn bullets(entries: &[&str]) -> Value {
    json!({ "notes": entries.iter().map(|text| json!({ "text": text, "style": "bullet" })).collect::<Vec<_>>() })
  }

  /// "Detach all" from a chat: a recipe's work items replaced with their answers where the chat may write, the rest
  /// left and said why; and the refusals that point a chat at it.
  #[tokio::test]
  async fn a_chat_replaces_a_recipes_work_items_with_their_answers_and_is_told_what_was_left() {
    use crate::web::routes::command::chat::update;
    use crate::web::routes::command::work_items::test_answers::give_answer;

    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Research").await;
    let (table, first, second) = filings(&mut t, &page).await;
    let third = t.note(&table, "2025 annual report", RelationshipToParent::Child).await;
    let work = async |t: &mut TestDb, parent: &Uid, relationship: RelationshipToParent, fields: WorkFields| {
      t.add(Item::new_work(parent, vec![], Vector { x: 0, y: 0 }, 6 * GRID_SIZE, relationship, fields)).await
    };
    let recipe = WorkFields { instruction: Some("Ask.".to_owned()), recipe: true, ..WorkFields::default() };
    let recipe = work(&mut t, &table, RelationshipToParent::Attachment, recipe).await;
    {
      let mut item = t.db.item.get(&recipe).unwrap().clone();
      item.title = Some("Questions".to_owned());
      t.db.item.update(&item).await.unwrap();
    }
    let inherits = || WorkFields { archetype_id: Some(recipe.clone()), ..WorkFields::default() };
    let answered = work(&mut t, &first, RelationshipToParent::Attachment, inherits()).await;
    let answer = give_answer(&mut t.db, &answered, WorkAnswerType::Composite, bullets(&["One?", "Two?"])).await;
    let unanswered = work(&mut t, &second, RelationshipToParent::Attachment, inherits()).await;
    // A composite cell, whose work item's composite answer becomes notes in it.
    let cell = t
      .add(Item::new_composite(&third, vec![], Vector { x: 0, y: 0 }, 6 * GRID_SIZE, RelationshipToParent::Attachment))
      .await;
    let in_composite = work(&mut t, &cell, RelationshipToParent::Child, inherits()).await;
    give_answer(&mut t.db, &in_composite, WorkAnswerType::Composite, bullets(&["Kept?", "Also?"])).await;
    let shown_through = t
      .add(Item::new_link(
        &page,
        vec![],
        Vector { x: 0, y: 0 },
        GRID_SIZE,
        GRID_SIZE,
        RelationshipToParent::Child,
        &answer,
      ))
      .await;
    let elsewhere = t.page(&home, "Elsewhere").await;
    let ungranted = work(&mut t, &elsewhere, RelationshipToParent::Child, inherits()).await;
    give_answer(&mut t.db, &ungranted, WorkAnswerType::Composite, bullets(&["Not here."])).await;
    let answer_note = t.db.item.get_children(&answer).unwrap()[0].id.clone();
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let granted = HashSet::from([page.clone()]);
    let update_problems = async |call: Value| {
      let (result, _) = update::run(&db, &user_id, None, &granted, &call).await;
      problems(&serde_json::from_str(&result).unwrap())
    };

    // What a chat is told when it tries to change a work item or an answer, before it knows about detach.
    let refused = update_problems(json!({"changes": [{"item": link(&unanswered), "set": {"title": "Asked"}}]})).await;
    assert!(refused[0].contains("is a work item, which infumap_update can't change, move or trash"), "{refused:?}");
    assert!(refused[0].contains("\"detach\""), "{refused:?}");
    let refused = update_problems(json!({"changes": [{"item": link(&answer_note), "set": {"text": "Three?"}}]})).await;
    assert!(refused[0].contains(&format!("the work item [untitled work item]({})", link(&answered))), "{refused:?}");
    assert!(refused[0].contains("infumap_work \"detach\""), "{refused:?}");

    let call = json!({"action": "detach", "item": link(&recipe)});
    let shown = preview(&*db.lock().await, &user_id, None, &granted, &call);
    let summary = shown["summary"].as_str().unwrap();
    assert!(
      summary.starts_with(
        "Replaced 2 work items using Questions with their answers. Left 1: 1 had no answer to keep. 1 work item on \
         pages this chat can't change was left alone."
      ),
      "{shown}"
    );
    assert_eq!(shown["entries"][0]["label"], "Replace 2 work items with their answers", "{shown}");
    assert_eq!(shown["warnings"], json!(["This can't be undone."]), "{shown}");

    let result: Value =
      serde_json::from_str(&run(&db, &user_id, None, &granted, &call, async |_| Ok(0)).await).unwrap();
    assert_eq!(result["replaced"], 2, "{result}");
    assert_eq!(
      result["left"],
      json!([{ "item": format!("[untitled work item]({}) on [2024 annual report]({})", link(&unanswered), link(&second)),
               "why": "There is no answer to keep." }]),
      "{result}"
    );
    let db = db.lock().await;
    let titles = |id: &Uid| {
      let mut children = db.item.get_children(id).unwrap();
      children.sort_by(|a, b| a.ordering.cmp(&b.ordering));
      children.iter().map(|child| child.title.clone().unwrap_or_default()).collect::<Vec<_>>()
    };
    assert_eq!(db.item.get(&answered).unwrap().item_type, ItemType::Composite);
    assert_eq!(titles(&answered), vec!["One?", "Two?"]);
    assert_eq!(db.item.get(&shown_through).unwrap().link_to.as_ref(), Some(&answered));
    assert_eq!(titles(&cell), vec!["Kept?", "Also?"]);
    assert_eq!(db.item.get(&in_composite).unwrap().item_type, ItemType::Note);
    assert_eq!(db.item.get(&unanswered).unwrap().item_type, ItemType::Work);
    assert_eq!(db.item.get(&ungranted).unwrap().item_type, ItemType::Work);
    assert!(is_recipe(db.item.get(&recipe).unwrap()));
  }

  /// A work item a chat makes runs on the chat's model, not on whatever the user's default is when it runs; one using
  /// a recipe takes the recipe's.
  #[tokio::test]
  async fn work_items_a_chat_makes_get_its_model_unless_they_use_a_recipe() {
    use infusdk::item::work::WorkModel;

    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let page = t.page(&home, "Research").await;
    let (table, first, second) = filings(&mut t, &page).await;
    let user_id = t.user_id.clone();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let granted = HashSet::from([page.clone()]);
    let chat_model = WorkModel { backend: "mbp".to_owned(), model: "q6".to_owned(), reasoning_effort: None };
    let add = async |call: Value| -> Value {
      let (result, _) = add::run(&db, None, None, &user_id, None, &granted, &call, Some(&chat_model)).await;
      serde_json::from_str(&result).unwrap()
    };
    let created = |result: &Value| {
      result["created"][0]["link"]
        .as_str()
        .unwrap_or_else(|| panic!("{result}"))
        .trim_start_matches("infumap://")
        .to_owned()
    };
    let model_of = async |id: &Uid| db.lock().await.item.get(id).unwrap().work.as_ref().unwrap().model.clone();

    let recipe = created(
      &add(json!({"additions": [{"at": {"attachTo": link(&table)}, "items": [
      {"type": "work", "recipe": true, "instruction": "Ask.", "inputs": [{"attached": true}]}]}]}))
      .await,
    );
    assert_eq!(model_of(&recipe).await, Some(chat_model.clone()));
    let standalone = created(
      &add(json!({"additions": [{"at": {"attachTo": link(&first), "index": 0}, "items": [
      {"type": "work", "instruction": "Alone."}]}]}))
      .await,
    );
    assert_eq!(model_of(&standalone).await, Some(chat_model.clone()));
    let using = created(
      &add(json!({"additions": [{"at": {"attachTo": link(&second), "index": 0}, "items": [
      {"type": "work", "archetype": link(&recipe)}]}]}))
      .await,
    );
    assert_eq!(model_of(&using).await, None, "it takes the recipe's");
  }
}

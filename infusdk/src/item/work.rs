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

//! The fields of a work item: a stored, re-runnable model request with one answer.
//!
//! Standalone work and recipes own their definition. An instance stores only a direct recipe
//! reference alongside its own run state. The stored reference retains the name `archetypeId`.
//!
//! The run fields are kept together in `workRun`, because only the server writes them: a client's copy may lag behind
//! a running work item, so the server keeps its own run fields in place of whatever a client sends, and one field is
//! simpler to keep than five.
//!
//! In JSON the fields stay flat on the item, as every other item field does. In Rust they are grouped, so the many
//! item constructors carry one `work: None` rather than six.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::util::infu::InfuResult;
use crate::util::uid::{Uid, is_uid};

/// Only for interpreting legacy item logs through v45.
pub const MAX_ARCHETYPE_DEPTH: usize = 8;
pub const ARCHETYPE_ID_FIELD: &str = "archetypeId";
pub const INSTRUCTION_FIELD: &str = "instruction";
pub const WORK_ANSWER_FIELD: &str = "workAnswer";
pub const WORK_INPUTS_FIELD: &str = "workInputs";
pub const WORK_TOOLS_FIELD: &str = "workTools";
pub const WORK_MODEL_FIELD: &str = "workModel";
pub const WORK_SOURCES_CHANGED_FIELD: &str = "workSourcesChanged";
pub const WORK_RUN_FIELD: &str = "workRun";
pub const WORK_EXECUTION_FIELD: &str = "workExecution";
pub const WORK_RECIPE_FIELD: &str = "workRecipe";

pub const WORK_JSON_FIELDS: [&str; 9] = [
  WORK_SOURCES_CHANGED_FIELD,
  ARCHETYPE_ID_FIELD,
  INSTRUCTION_FIELD,
  WORK_ANSWER_FIELD,
  WORK_INPUTS_FIELD,
  WORK_MODEL_FIELD,
  WORK_TOOLS_FIELD,
  WORK_RUN_FIELD,
  WORK_RECIPE_FIELD,
];

/// A chat's disclosure policy, also captured when it queues work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyMode {
  Private,
  #[default]
  Guarded,
  Unrestricted,
}

/// Only opaque grant IDs travel with the job. Resolve the topic text from the
/// originating live chat at review time so revocations apply after a restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkTopics {
  pub chat: Uid,
  pub ids: Vec<Uid>,
}

/// The live turn that queued work. This is independent of the chat's topic permissions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkChatOrigin {
  pub query_item_id: Uid,
  pub request_id: String,
}

/// Server-only identity and authority for one pending run. Stored in the same log record as the queue transition.
/// Absence on a pending item means the run predates access tracking and cannot safely resume.
/// Batch IDs default only because replay reads past queue entries even for runs that have since finished.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WorkExecution {
  Owner {
    #[serde(default, rename = "batchId")]
    batch_id: Uid,
  },
  Chat {
    #[serde(default, rename = "batchId")]
    batch_id: Uid,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<WorkChatOrigin>,
    user_id: Uid,
    scope: WorkScope,
    granted: Vec<Uid>,
    excluded: Vec<Uid>,
    /// Jobs queued before disclosure tracking resume with Guarded restrictions.
    #[serde(default, rename = "privacyMode")]
    privacy_mode: PrivacyMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    topics: Option<WorkTopics>,
  },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WorkScope {
  Everything,
  Items { ids: Vec<Uid> },
  Collection { id: Uid, roots: Vec<Uid> },
  EverythingExcept { id: Uid },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkFields {
  pub archetype_id: Option<Uid>,
  pub instruction: Option<String>,
  pub answer: Option<WorkAnswer>,
  pub inputs: Option<Vec<WorkInput>>,
  pub model: Option<WorkModel>,
  /// Read-only sources available to the model, by capability id.
  pub tools: Vec<String>,
  pub run: Option<WorkRun>,
  /// Migration can change a source even for runs predating input stamps.
  /// Preserve the original run and clear this only on a successful rerun.
  pub sources_changed: bool,
  /// A shared definition never runs. Relative inputs resolve at its instances.
  pub recipe: bool,
}

/// Use a canonical order so selecting the same sources in another order leaves the recipe stamp unchanged.
pub fn parse_work_tools(value: &Value) -> Result<Vec<String>, String> {
  let mut tools: Vec<String> =
    serde_json::from_value(value.clone()).map_err(|_| "Tools must be an array of source ids.".to_owned())?;
  if tools.iter().any(|id| {
    !(1..=32).contains(&id.len())
      || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
      || id == "infumap_write"
  }) {
    return Err("Use infumap_data or the id of a read-only tool source.".to_owned());
  }
  tools.sort();
  tools.dedup();
  Ok(tools)
}

impl WorkFields {
  pub fn has_definition(&self) -> bool {
    self.instruction.is_some()
      || self.answer.is_some()
      || self.inputs.is_some()
      || self.model.is_some()
      || !self.tools.is_empty()
  }

  // Validate final states only. Historical log entries may still contain overrides.
  pub fn validate_definition(&self) -> InfuResult<()> {
    if self.archetype_id.is_some() {
      if self.recipe {
        return Err("A recipe cannot use another recipe.".into());
      }
      if self.has_definition() {
        return Err(
          "A recipe instance cannot change its settings. Edit the recipe or make the work item independent.".into(),
        );
      }
    }
    if self.recipe && self.run.is_some() {
      return Err("A recipe cannot have a run.".into());
    }
    Ok(())
  }

  pub fn repair_hint(&self) -> Option<String> {
    for (index, input) in self.inputs.iter().flatten().enumerate() {
      if let Some(hint) = input.repair_hint() {
        return Some(format!("workInputs[{index}] needs repair. {hint}"));
      }
    }
    self.answer.as_ref()?.repair_hint()
  }
}

/// The model that runs a work item, as the chat model picker selects one: a provider, one of its models, and
/// optionally a reasoning effort. Not one string: OpenRouter's model ids contain '/', so any joined form would need
/// escaping.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkModel {
  pub backend: String,
  pub model: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub reasoning_effort: Option<String>,
}

/// The item type a work item's answer is. Each is a type the user knows; the form the model gives it in is the
/// server's business.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkAnswerType {
  Note,
  Markdown,
  Composite,
  Table,
  Rating,
}

impl WorkAnswerType {
  pub fn as_str(self) -> &'static str {
    match self {
      WorkAnswerType::Note => "note",
      WorkAnswerType::Markdown => "markdown",
      WorkAnswerType::Composite => "composite",
      WorkAnswerType::Table => "table",
      WorkAnswerType::Rating => "rating",
    }
  }
}

/// What a work item's answer is: its item type, with that type's settings. An object rather than a bare type so each
/// type can carry its own settings: `columns` for a table now, a layout for a page later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkAnswer {
  #[serde(rename = "type")]
  pub answer_type: WorkAnswerType,
  /// A table's column names, first column first. An answer must have exactly these. Unset, the model names them.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub columns: Option<Vec<String>>,
  /// The answer may be "not relevant", which leaves no answer, rather than an answer of the type.
  #[serde(default)]
  pub allow_irrelevant: bool,
}

/// The default answer is a note.
impl Default for WorkAnswer {
  fn default() -> Self {
    WorkAnswer { answer_type: WorkAnswerType::Note, columns: None, allow_irrelevant: false }
  }
}

impl WorkAnswer {
  /// v44 allowed differently cased keys in a fixed answer. Keep them readable
  /// for repair, but never build a table with two fields sharing a name.
  pub fn repair_hint(&self) -> Option<String> {
    let names = self.columns.as_ref()?;
    super::table_row::validate_column_names(names.iter().map(String::as_str)).err().map(|error| {
      format!("workAnswer.columns needs repair. {error} Use distinct field names such as [\"Company\", \"Rating\"].")
    })
  }

  /// Why the setting can't be used, if it can't: `columns` only for a table, each named, once, on one line. Rows of a
  /// table answer are objects keyed by column name, so a name can't repeat.
  pub fn validate(&self) -> Result<(), String> {
    let Some(columns) = &self.columns else {
      return Ok(());
    };
    if self.answer_type != WorkAnswerType::Table {
      return Err("\"columns\" is only for a table answer.".to_owned());
    }
    if columns.is_empty() {
      return Err("A table answer's \"columns\" needs at least one column.".to_owned());
    }
    for (index, name) in columns.iter().enumerate() {
      if name.trim().is_empty() || name.trim() != name {
        return Err("Each column has a name, with no space around it.".to_owned());
      }
      if name.contains(['\n', '\r']) {
        return Err("A column's name is one line.".to_owned());
      }
      if columns[..index].contains(name) {
        return Err(format!("The column name {} is given twice.", Value::String(name.clone())));
      }
    }
    Ok(())
  }
}

/// A reference to what a work item reads. Relative references resolve from where the work item is, so a copy of it
/// in another row reads that row: this is what makes fill and duplication work.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum WorkInput {
  /// The item this work item is attached to: for a table cell, the row item.
  Attached,
  /// The container this work item is a child of.
  Parent,
  /// The named column of the row this work item is attached to.
  Cell(String),
  /// A sibling attachment on the holder, independent of any table view.
  Field(String),
  /// The named attachment on each direct child, including readable linked holders.
  ChildrenField {
    container_id: Uid,
    field: String,
  },
  Item(Uid),
  /// The container's children, in order, each with its attachments.
  Children(Uid),
  /// The cell in column `index` of each row of the table, counted as the table's columns are: 0 is the row item.
  Column {
    table_id: Uid,
    index: i64,
  },
  /// A column input whose column was deleted with its cells: `index` is where it was, and `name` what it was called
  /// ("" if unnamed). It reads nothing, and a run fails saying which column went. A deleted column isn't remapped onto
  /// a neighbour, which would make the work item read something else without saying so; choosing a column again
  /// makes it an ordinary column input.
  DeletedColumn {
    table_id: Uid,
    index: i64,
    name: String,
  },
}

impl WorkInput {
  /// The original selector is also the durable repair marker. It remains
  /// readable on disk and cannot accidentally start following a new heading.
  pub fn repair_hint(&self) -> Option<&'static str> {
    match self {
      Self::Cell(_) => {
        Some(r#"Replace "cell" with {"attached":true} for the row or {"field":"Summary"} for a sibling."#)
      }
      Self::Column { .. } | Self::DeletedColumn { .. } => Some(
        r#"Replace "column" after checking the sources. For a field across rows use {"children":"infumap://<table_id>","field":"Summary"}."#,
      ),
      _ => None,
    }
  }

  pub fn to_json(&self) -> Value {
    let mut map = Map::new();
    match self {
      WorkInput::Attached => {
        map.insert("attached".to_owned(), Value::Bool(true));
      }
      WorkInput::Parent => {
        map.insert("parent".to_owned(), Value::Bool(true));
      }
      WorkInput::Cell(name) => {
        map.insert("cell".to_owned(), Value::String(name.clone()));
      }
      WorkInput::Field(field) => {
        map.insert("field".to_owned(), Value::String(field.clone()));
      }
      WorkInput::ChildrenField { container_id, field } => {
        map.insert("children".to_owned(), Value::String(container_id.clone()));
        map.insert("field".to_owned(), Value::String(field.clone()));
      }
      WorkInput::Item(id) => {
        map.insert("item".to_owned(), Value::String(id.clone()));
      }
      WorkInput::Children(id) => {
        map.insert("children".to_owned(), Value::String(id.clone()));
      }
      WorkInput::Column { table_id, index } => {
        map.insert("column".to_owned(), Value::String(table_id.clone()));
        map.insert("index".to_owned(), Value::Number((*index).into()));
      }
      WorkInput::DeletedColumn { table_id, index, name } => {
        map.insert("column".to_owned(), Value::String(table_id.clone()));
        map.insert("index".to_owned(), Value::Number((*index).into()));
        map.insert("deleted".to_owned(), Value::String(name.clone()));
      }
    }
    Value::Object(map)
  }

  pub fn from_json(value: &Value) -> InfuResult<WorkInput> {
    let map = value.as_object().ok_or("A work input must be an object.")?;
    let uid = |field: &str| -> InfuResult<Uid> {
      match map.get(field) {
        Some(Value::String(id)) if is_uid(id) => Ok(id.clone()),
        _ => Err(format!("Work input '{}' must be an item id.", field).into()),
      }
    };
    let expect_keys = |keys: &[&str]| -> InfuResult<()> {
      if map.len() != keys.len() || !keys.iter().all(|key| map.contains_key(*key)) {
        return Err(format!("A work input has unexpected fields: {}.", Value::Object(map.clone())).into());
      }
      Ok(())
    };
    if map.contains_key("attached") {
      expect_keys(&["attached"])?;
      if map.get("attached") != Some(&Value::Bool(true)) {
        return Err("Work input 'attached' must be true.".into());
      }
      Ok(WorkInput::Attached)
    } else if map.contains_key("parent") {
      expect_keys(&["parent"])?;
      if map.get("parent") != Some(&Value::Bool(true)) {
        return Err("Work input 'parent' must be true.".into());
      }
      Ok(WorkInput::Parent)
    } else if map.contains_key("cell") {
      expect_keys(&["cell"])?;
      let name = map["cell"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or("Work input 'cell' must name a column.")?;
      Ok(WorkInput::Cell(name.to_owned()))
    } else if map.contains_key("item") {
      expect_keys(&["item"])?;
      Ok(WorkInput::Item(uid("item")?))
    } else if let Some(field) = map.get("field") {
      let field = field
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("Work input 'field' must be a nonempty attachment name.")?
        .to_owned();
      if map.contains_key("children") {
        expect_keys(&["children", "field"])?;
        Ok(WorkInput::ChildrenField { container_id: uid("children")?, field })
      } else {
        expect_keys(&["field"])?;
        Ok(WorkInput::Field(field))
      }
    } else if map.contains_key("children") {
      expect_keys(&["children"])?;
      Ok(WorkInput::Children(uid("children")?))
    } else if map.contains_key("column") {
      let deleted = map.contains_key("deleted");
      expect_keys(if deleted { &["column", "index", "deleted"] } else { &["column", "index"] })?;
      let index = map
        .get("index")
        .and_then(Value::as_i64)
        .filter(|index| *index >= 0)
        .ok_or("Work input 'index' must be a column number, 0 or more.")?;
      let table_id = uid("column")?;
      if deleted {
        let name =
          map.get("deleted").and_then(Value::as_str).ok_or("Work input 'deleted' must be the column's name.")?;
        return Ok(WorkInput::DeletedColumn { table_id, index, name: name.to_owned() });
      }
      Ok(WorkInput::Column { table_id, index })
    } else {
      Err(format!("Unknown work input: {}.", value).into())
    }
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkStatus {
  Queued,
  Running,
  Done,
  Irrelevant,
  Failed,
}

impl WorkStatus {
  pub fn as_str(&self) -> &'static str {
    match self {
      WorkStatus::Queued => "queued",
      WorkStatus::Running => "running",
      WorkStatus::Done => "done",
      WorkStatus::Irrelevant => "irrelevant",
      WorkStatus::Failed => "failed",
    }
  }
}

/// An input a run read, as it was then. A work item is stale once one of these reads differently, or is gone.
///
/// The stamp is a hash of what the item's text is made of, not its lastModifiedDate: a client edit doesn't change
/// that date, so a note edited after the run would look unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
// Not deny_unknown_fields: runs recorded before stamps carry a lastModifiedDate, which is ignored.
#[serde(rename_all = "camelCase")]
pub struct WorkRead {
  pub id: Uid,
  /// Absent in runs recorded before stamps. Such a read only counts as changed when the item is gone.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub stamp: Option<String>,
}

/// What the server records about running a work item. No `workRun` means it has never been queued. The answer itself
/// is an item, the work item's only child: none until a run gives one, none after a run finds nothing relevant, and
/// kept while a re-run is queued or running, or after one fails, so the work item doesn't go blank.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkRun {
  pub status: WorkStatus,
  /// Why the last run failed. Only when failed.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub error: Option<String>,
  /// When the answer shown was produced.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub ran_at: Option<i64>,
  /// The inputs the run that produced the answer shown read, in the order read.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub ran_with: Option<Vec<WorkRead>>,
  /// Hash the definition by value so making an instance independent preserves freshness.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub recipe: Option<String>,
  /// The model the run that produced the answer shown was sent to: the provider, the model id as sent (a default
  /// already resolved to one), and the reasoning effort asked for. Not part of `recipe` when it came from the user's
  /// default rather than the work item or its recipe.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub model: Option<WorkModel>,
}

impl WorkRun {
  pub fn validate(&self, item_id: &str) -> InfuResult<()> {
    let invalid = |reason: &str| -> InfuResult<()> {
      Err(format!("'{}' of work item '{}' is invalid: {}.", WORK_RUN_FIELD, item_id, reason).into())
    };
    if self.error.is_some() && self.status != WorkStatus::Failed {
      invalid("only a failed run has an error")?;
    }
    if let Some(ran_with) = &self.ran_with {
      if let Some(read) = ran_with.iter().find(|read| !is_uid(&read.id)) {
        invalid(&format!("'{}' is not an item id", read.id))?;
      }
    }
    Ok(())
  }
}

fn archetype_id_from_value(value: &Value, item_id: &str) -> InfuResult<Uid> {
  match value {
    Value::String(id) if is_uid(id) => {
      if id == item_id {
        return Err(format!("Work item '{}' cannot be its own recipe.", item_id).into());
      }
      Ok(id.clone())
    }
    _ => Err(format!("'{}' of work item '{}' must be an item id.", ARCHETYPE_ID_FIELD, item_id).into()),
  }
}

fn string_from_value(value: &Value, field: &str, item_id: &str) -> InfuResult<String> {
  value.as_str().map(str::to_owned).ok_or(format!("'{}' of work item '{}' must be a string.", field, item_id).into())
}

fn inputs_from_value(value: &Value, item_id: &str) -> InfuResult<Vec<WorkInput>> {
  value
    .as_array()
    .ok_or(format!("'{}' of work item '{}' must be an array.", WORK_INPUTS_FIELD, item_id))?
    .iter()
    .map(WorkInput::from_json)
    .collect()
}

fn model_from_value(value: &Value, item_id: &str) -> InfuResult<WorkModel> {
  let model: WorkModel = serde_json::from_value(value.clone())
    .map_err(|e| format!("'{}' of work item '{}' is invalid: {}.", WORK_MODEL_FIELD, item_id, e))?;
  if model.backend.trim().is_empty() || model.model.trim().is_empty() {
    return Err(format!("'{}' of work item '{}' needs a provider and a model.", WORK_MODEL_FIELD, item_id).into());
  }
  Ok(model)
}

fn run_from_value(value: &Value, item_id: &str) -> InfuResult<WorkRun> {
  let run: WorkRun = serde_json::from_value(value.clone())
    .map_err(|e| format!("'{}' of work item '{}' is invalid: {}.", WORK_RUN_FIELD, item_id, e))?;
  run.validate(item_id)?;
  Ok(run)
}

fn answer_from_value(value: &Value, item_id: &str) -> InfuResult<WorkAnswer> {
  let invalid = |e: String| format!("'{}' of work item '{}' is invalid: {}", WORK_ANSWER_FIELD, item_id, e);
  let answer: WorkAnswer = serde_json::from_value(value.clone()).map_err(|e| invalid(format!("{e}.")))?;
  answer.validate().map_err(invalid)?;
  Ok(answer)
}

/// Sets one field from its JSON value, null clearing it.
fn set_field(fields: &mut WorkFields, field: &str, value: &Value, item_id: &str) -> InfuResult<()> {
  let null = value.is_null();
  match field {
    ARCHETYPE_ID_FIELD => {
      fields.archetype_id = if null { None } else { Some(archetype_id_from_value(value, item_id)?) };
    }
    INSTRUCTION_FIELD => {
      fields.instruction = if null { None } else { Some(string_from_value(value, INSTRUCTION_FIELD, item_id)?) };
    }
    WORK_ANSWER_FIELD => {
      fields.answer = if null { None } else { Some(answer_from_value(value, item_id)?) };
    }
    WORK_INPUTS_FIELD => {
      fields.inputs = if null { None } else { Some(inputs_from_value(value, item_id)?) };
    }
    WORK_TOOLS_FIELD => {
      fields.tools = if null { Vec::new() } else { parse_work_tools(value)? };
    }
    WORK_MODEL_FIELD => {
      fields.model = if null { None } else { Some(model_from_value(value, item_id)?) };
    }
    WORK_SOURCES_CHANGED_FIELD => {
      fields.sources_changed = !null && value.as_bool().ok_or("workSourcesChanged must be a boolean.")?;
    }
    WORK_RUN_FIELD => {
      fields.run = if null { None } else { Some(run_from_value(value, item_id)?) };
    }
    // Stored as true or absent; false is read as absent, as null is.
    WORK_RECIPE_FIELD => {
      fields.recipe = match value {
        Value::Null => false,
        Value::Bool(recipe) => *recipe,
        _ => return Err(format!("'{}' of work item '{}' must be true or false.", WORK_RECIPE_FIELD, item_id).into()),
      };
    }
    _ => return Err(format!("'{}' is not a work item field.", field).into()),
  }
  Ok(())
}

fn not_work_item_err(map: &Map<String, Value>, item_type: &str, item_id: &str) -> InfuResult<()> {
  match WORK_JSON_FIELDS.iter().find(|field| map.contains_key(**field)) {
    Some(field) => {
      Err(format!("'{}' field is not valid for item type '{}' - item '{}'.", field, item_type, item_id).into())
    }
    None => Ok(()),
  }
}

/// The work fields of an item read whole, `Some` exactly for a work item.
pub fn work_fields_from_json(
  map: &Map<String, Value>,
  is_work_item: bool,
  item_type: &str,
  item_id: &str,
) -> InfuResult<Option<WorkFields>> {
  if !is_work_item {
    not_work_item_err(map, item_type, item_id)?;
    return Ok(None);
  }
  let mut fields = WorkFields::default();
  for field in WORK_JSON_FIELDS {
    if let Some(value) = map.get(field) {
      set_field(&mut fields, field, value, item_id)?;
    }
  }
  Ok(Some(fields))
}

pub fn work_fields_to_json(fields: &WorkFields, result: &mut Map<String, Value>) -> InfuResult<()> {
  for (field, value) in work_field_values(fields)? {
    if !value.is_null() {
      result.insert(field.to_owned(), value);
    }
  }
  Ok(())
}

/// Each field's JSON value, null when unset.
fn work_field_values(fields: &WorkFields) -> InfuResult<[(&'static str, Value); 9]> {
  Ok([
    (WORK_SOURCES_CHANGED_FIELD, if fields.sources_changed { Value::Bool(true) } else { Value::Null }),
    (ARCHETYPE_ID_FIELD, fields.archetype_id.clone().map(Value::String).unwrap_or(Value::Null)),
    (INSTRUCTION_FIELD, fields.instruction.clone().map(Value::String).unwrap_or(Value::Null)),
    (WORK_ANSWER_FIELD, fields.answer.as_ref().map(serde_json::to_value).transpose()?.unwrap_or(Value::Null)),
    (
      WORK_INPUTS_FIELD,
      fields
        .inputs
        .as_ref()
        .map(|inputs| Value::Array(inputs.iter().map(WorkInput::to_json).collect()))
        .unwrap_or(Value::Null),
    ),
    (WORK_TOOLS_FIELD, if fields.tools.is_empty() { Value::Null } else { serde_json::to_value(&fields.tools)? }),
    (WORK_MODEL_FIELD, fields.model.as_ref().map(serde_json::to_value).transpose()?.unwrap_or(Value::Null)),
    (WORK_RUN_FIELD, fields.run.as_ref().map(serde_json::to_value).transpose()?.unwrap_or(Value::Null)),
    (WORK_RECIPE_FIELD, if fields.recipe { Value::Bool(true) } else { Value::Null }),
  ])
}

/// Adds to an update record each work field that differs, as null where it was cleared.
pub fn insert_work_fields_update(
  old: &Option<WorkFields>,
  new: &Option<WorkFields>,
  result: &mut Map<String, Value>,
) -> InfuResult<()> {
  if old == new {
    return Ok(());
  }
  let empty = WorkFields::default();
  let old_values = work_field_values(old.as_ref().unwrap_or(&empty))?;
  let new_values = work_field_values(new.as_ref().unwrap_or(&empty))?;
  for ((field, old_value), (_, new_value)) in old_values.into_iter().zip(new_values) {
    if old_value != new_value {
      result.insert(field.to_owned(), new_value);
    }
  }
  Ok(())
}

/// Applies the work fields of an update record.
pub fn apply_work_fields_update(
  fields: &mut Option<WorkFields>,
  map: &Map<String, Value>,
  is_work_item: bool,
  item_type: &str,
  item_id: &str,
) -> InfuResult<()> {
  if !is_work_item {
    return not_work_item_err(map, item_type, item_id);
  }
  let fields = fields.get_or_insert_with(WorkFields::default);
  for field in WORK_JSON_FIELDS {
    if let Some(value) = map.get(field) {
      set_field(fields, field, value, item_id)?;
    }
  }
  Ok(())
}

/// The work fields as one canonical string, for the item's content hash.
pub fn work_fields_hash_string(fields: &WorkFields) -> InfuResult<String> {
  let mut map = Map::new();
  work_fields_to_json(fields, &mut map)?;
  Ok(Value::Object(map).to_string())
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::util::uid::new_uid;
  use serde_json::json;

  #[test]
  fn queued_chat_work_without_a_privacy_mode_resumes_guarded() {
    let queued = WorkExecution::Chat {
      batch_id: new_uid(),
      origin: None,
      user_id: new_uid(),
      scope: WorkScope::Everything,
      granted: vec![],
      excluded: vec![],
      privacy_mode: PrivacyMode::Guarded,
      topics: None,
    };
    let mut old = serde_json::to_value(&queued).unwrap();
    assert_eq!(old.as_object_mut().unwrap().remove("privacyMode"), Some(json!("guarded")));
    assert_eq!(serde_json::from_value::<WorkExecution>(old).unwrap(), queued);
    let mut current = queued;
    let WorkExecution::Chat { topics, .. } = &mut current else { unreachable!() };
    *topics = Some(WorkTopics { chat: new_uid(), ids: vec![new_uid()] });
    assert_eq!(serde_json::from_value::<WorkExecution>(serde_json::to_value(&current).unwrap()).unwrap(), current);
  }

  #[test]
  fn inputs_round_trip() {
    let table = new_uid();
    let inputs = vec![
      WorkInput::Attached,
      WorkInput::Parent,
      WorkInput::Item(new_uid()),
      WorkInput::Children(new_uid()),
      WorkInput::Column { table_id: table.clone(), index: 2 },
      WorkInput::DeletedColumn { table_id: table.clone(), index: 2, name: "Questions".to_owned() },
    ];
    for input in inputs {
      assert_eq!(WorkInput::from_json(&input.to_json()).unwrap(), input);
    }
    assert_eq!(
      WorkInput::from_json(&json!({"column": table, "index": 0})).unwrap(),
      WorkInput::Column { table_id: table, index: 0 }
    );
  }

  #[test]
  fn malformed_inputs_are_refused() {
    let id = new_uid();
    for bad in [
      json!("attached"),
      json!({}),
      json!({"attached": false}),
      json!({"attached": true, "parent": true}),
      json!({"item": "not-an-id"}),
      json!({"item": id, "index": 1}),
      json!({"column": id}),
      json!({"column": id, "index": -1}),
      json!({"sibling": true}),
    ] {
      assert!(WorkInput::from_json(&bad).is_err(), "accepted {}", bad);
    }
  }

  #[test]
  fn run_rules() {
    let id = new_uid();
    let error_when_done = json!({"status": "done", "error": "boom"});
    assert!(run_from_value(&error_when_done, &id).is_err());
    let unknown_status = json!({"status": "paused"});
    assert!(run_from_value(&unknown_status, &id).is_err());
    // The answer is an item now: a run recorded with one in it is refused.
    let with_result = json!({"status": "done", "result": "x"});
    assert!(run_from_value(&with_result, &id).is_err());

    let failed = json!({"status": "failed", "error": "timeout", "ranAt": 5});
    let run = run_from_value(&failed, &id).unwrap();
    assert_eq!(serde_json::to_value(&run).unwrap(), failed);
  }

  #[test]
  fn answer_rules() {
    let id = new_uid();
    let table = json!({"type": "table", "columns": ["Company", "Date"], "allowIrrelevant": true});
    let answer = answer_from_value(&table, &id).unwrap();
    assert_eq!(answer.answer_type, WorkAnswerType::Table);
    assert_eq!(serde_json::to_value(&answer).unwrap(), table);
    assert_eq!(
      serde_json::to_value(answer_from_value(&json!({"type": "note"}), &id).unwrap()).unwrap(),
      json!({"type": "note", "allowIrrelevant": false})
    );
    for bad in [
      json!({"type": "list"}),
      json!({"kind": "text"}),
      json!({"type": "note", "columns": ["A"]}),
      json!({"type": "table", "columns": []}),
      json!({"type": "table", "columns": ["A", "A"]}),
      json!({"type": "table", "columns": [" A"]}),
      json!({"type": "table", "columns": ["A\nB"]}),
    ] {
      assert!(answer_from_value(&bad, &id).is_err(), "accepted {}", bad);
    }
  }

  #[test]
  fn model_round_trip() {
    let id = new_uid();
    let value = json!({"backend": "openrouter", "model": "qwen/qwen3-235b", "reasoningEffort": "low"});
    let model = model_from_value(&value, &id).unwrap();
    assert_eq!(serde_json::to_value(&model).unwrap(), value);
    for bad in [json!("openrouter/qwen"), json!({"backend": "x", "model": " "}), json!({"backend": "x"})] {
      assert!(model_from_value(&bad, &id).is_err(), "accepted {}", bad);
    }
  }

  #[test]
  fn recipe_mark_is_true_or_absent() {
    let id = new_uid();
    let mut fields = WorkFields::default();
    set_field(&mut fields, WORK_RECIPE_FIELD, &Value::Bool(true), &id).unwrap();
    assert!(fields.recipe);
    let mut map = Map::new();
    work_fields_to_json(&fields, &mut map).unwrap();
    assert_eq!(map.get(WORK_RECIPE_FIELD), Some(&Value::Bool(true)));

    let mut update = Map::new();
    insert_work_fields_update(&Some(fields.clone()), &Some(WorkFields::default()), &mut update).unwrap();
    assert_eq!(update.get(WORK_RECIPE_FIELD), Some(&Value::Null));
    let mut cleared = Some(fields);
    apply_work_fields_update(&mut cleared, &update, true, "work", &id).unwrap();
    assert!(!cleared.unwrap().recipe);

    set_field(&mut WorkFields::default(), WORK_RECIPE_FIELD, &Value::Bool(false), &id).unwrap();
    assert!(set_field(&mut WorkFields::default(), WORK_RECIPE_FIELD, &json!("yes"), &id).is_err());
  }

  #[test]
  fn archetype_cannot_be_self() {
    let id = new_uid();
    let mut fields = WorkFields::default();
    assert!(set_field(&mut fields, ARCHETYPE_ID_FIELD, &Value::String(id.clone()), &id).is_err());
  }
}

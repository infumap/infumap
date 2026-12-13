// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Replay pre-v45 items before inferring anything from their tables. A later update
//! can move an attachment, change a heading, or replace a link's target.

use std::collections::{BTreeMap, HashMap};

use infusdk::db::kv_store::{JsonLogSerializable, LogReplayObserver};
use infusdk::item::legacy_table::{self, LegacyColumn};
use infusdk::item::table_row::{RowAttachment, RowCell};
use infusdk::item::work::WorkInput;
use infusdk::item::{ArrangeAlgorithm, Item, ItemType, RelationshipToParent};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::{Uid, is_empty_uid, is_uid};
use serde::Serialize;
use serde_json::{Map, Value};

use super::{ContainerVersionReplayState, FieldClaims};

mod calls;
mod candidate;
pub(crate) use candidate::convert;
mod repairs;
mod resolve;

/// Only the side map contains the actual old columns. The projected items must
/// never be serialized as the converted account.
pub(super) struct LegacyLog {
  pub(super) items: HashMap<Uid, Item>,
  columns: BTreeMap<Uid, Vec<LegacyColumn>>,
  versions: ContainerVersionReplayState,
}

impl LegacyLog {
  pub(super) fn new() -> Self {
    Self { items: HashMap::new(), columns: BTreeMap::new(), versions: ContainerVersionReplayState::new() }
  }

  pub(super) fn apply(&mut self, record: &Map<String, Value>) -> InfuResult<()> {
    let kind = record.get("__recordType").and_then(Value::as_str).ok_or("Missing item log record type.")?;
    if kind == "containerVersion" {
      self.versions.on_custom_record(record)?;
      return Ok(());
    }
    let id = record.get("id").and_then(Value::as_str).ok_or("Missing item log record ID.")?;
    let columns = legacy_table::read_columns(record)?;
    // Keep the presence of tableColumns for the item type checks. Only the legacy
    // decoder can distinguish an unbound heading from an attachment field here.
    let mut projection;
    let projected = if columns.is_some() {
      projection = record.clone();
      projection.insert("tableColumns".to_owned(), Value::Array(Vec::new()));
      &projection
    } else {
      record
    };
    match kind {
      "entry" | "replace" => {
        let item = Item::from_json(projected)?;
        match (kind, self.items.get(id)) {
          ("entry", None) => self.versions.on_entry(&item)?,
          ("replace", Some(old)) => self.versions.on_replace(old, &item)?,
          ("entry", _) => return Err(format!("Duplicate entry for item '{id}'.").into()),
          _ => return Err(format!("Replacement for unknown item '{id}'.").into()),
        }
        // Replacing a table with another item type discards all of its column settings.
        self.columns.remove(id);
        self.items.insert(item.id.clone(), item);
      }
      "update" => {
        let item = self.items.get_mut(id).ok_or_else(|| format!("Update for unknown item '{id}'."))?;
        let old = item.clone();
        item.apply_json_update(projected)?;
        self.versions.on_update(&old, item, record)?;
      }
      "delete" => {
        let item = self.items.remove(id).ok_or_else(|| format!("Delete for unknown item '{id}'."))?;
        self.columns.remove(id);
        self.versions.on_delete(&item)?;
        return Ok(());
      }
      _ => return Err(format!("Unknown item log record type '{kind}'.").into()),
    }
    if let Some(columns) = columns {
      self.columns.insert(id.to_owned(), columns);
    }
    Ok(())
  }

  fn replay_v44(
    descriptor: &Map<String, Value>,
    records: impl Iterator<Item = InfuResult<Map<String, Value>>>,
  ) -> InfuResult<Self> {
    let mut log = Self::new();
    log.versions.on_descriptor(descriptor, 44, Item::value_type_identifier())?;
    for (index, record) in records.enumerate() {
      record.and_then(|r| log.apply(&r)).map_err(|e| format!("Item log record {}: {e}", index + 2))?;
    }
    Ok(log)
  }

  fn snapshot(&self) -> InfuResult<Snapshot<'_>> {
    let mut children = HashMap::<&Uid, Vec<&Item>>::new();
    let mut attachments = BTreeMap::<&Uid, Vec<&Item>>::new();
    let mut work = BTreeMap::new();
    let mut claims = FieldClaims::default();
    // Index final relationships directly. A traversal from home would miss trash,
    // detached subtrees and tables beneath work items.
    for item in self.items.values() {
      if let Some(fields) = &item.work {
        work.insert(
          &item.id,
          WorkSources {
            recipe: fields.recipe,
            archetype_id: fields.archetype_id.as_ref(),
            inputs: fields.inputs.as_deref(),
          },
        );
      }
      let Some(parent) = &item.parent_id else { continue };
      match item.relationship_to_parent {
        RelationshipToParent::Attachment => {
          claims.claim(item)?;
          attachments.entry(parent).or_default().push(item);
        }
        RelationshipToParent::Child if self.columns.contains_key(parent) => {
          children.entry(parent).or_default().push(item);
        }
        _ => {}
      }
    }
    for group in attachments.values_mut().chain(children.values_mut()) {
      group.sort_unstable_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
    }
    let attachments: Attachments<'_> = attachments
      .into_iter()
      .map(|(id, items)| {
        (
          id,
          items
            .into_iter()
            .map(|item| RowAttachment {
              id: &item.id,
              field: item.field.as_deref(),
              placeholder: item.item_type == ItemType::Placeholder,
            })
            .collect(),
        )
      })
      .collect();
    let mut tables = BTreeMap::new();
    for (id, columns) in &self.columns {
      let table = &self.items[id];
      let active = table.item_type == ItemType::Table || table.arrange_algorithm == Some(ArrangeAlgorithm::Table);
      let visible = table.number_of_visible_columns.map_or(columns.len(), |n| n.max(0) as usize).min(columns.len());
      let mut rows = Vec::new();
      if active {
        for row in children.get(id).into_iter().flatten() {
          rows.push(self.resolve_row(table, row, columns, visible, &attachments)?);
        }
      }
      let columns = columns
        .iter()
        .enumerate()
        .map(|(index, column)| Column {
          caption: &column.caption,
          binding: column.field.as_deref(),
          proposed_name: if index == 0 { None } else { column.field.as_deref().or_else(|| trimmed_caption(column)) },
        })
        .collect();
      tables.insert(id, Table { active, visible, columns, rows });
    }
    Ok(Snapshot { tables, attachments, work })
  }

  fn resolve_row<'a>(
    &'a self,
    table: &Item,
    row: &'a Item,
    columns: &'a [LegacyColumn],
    visible: usize,
    attachments: &Attachments<'a>,
  ) -> InfuResult<Row<'a>> {
    // Follow only the row link, exactly once. An attachment link or work item
    // retains its own ID even if it displays different content.
    let holder = if row.item_type == ItemType::Link {
      row
        .link_to
        .as_ref()
        .filter(|target| is_uid(target) && !is_empty_uid(target))
        .and_then(|target| self.items.get(target))
        .filter(|target| target.item_type != ItemType::Link)
    } else {
      Some(row)
    };
    let Some(holder) = holder.filter(|h| h.owner_id == table.owner_id && row.owner_id == table.owner_id) else {
      return Ok(Row::Unavailable { row_id: &row.id });
    };
    let values = attachments.get(&holder.id).into_iter().flatten().copied();
    let mapping = legacy_table::resolve_row(&row.id, &holder.id, columns, visible, values)
      .map_err(|error| format!("Table '{}', row '{}': {error}", table.id, row.id))?;
    let cells = mapping
      .cells
      .into_iter()
      .enumerate()
      .map(|(index, cell)| match cell {
        RowCell::Row(id) => Cell::Row(id),
        RowCell::Attachment(id) => {
          let item = &self.items[id];
          let field = item.field.as_deref();
          // Keep the slot of an occupied blank heading for later name allocation.
          // Never reassign an existing field or infer through a foreign placement.
          let proposal = if field.is_none() && columns[index].field.is_none() && item.owner_id == holder.owner_id {
            trimmed_caption(&columns[index])
          } else {
            None
          };
          Cell::Value { id, field, proposal }
        }
        RowCell::Replace(id) => Cell::Gap(id),
        RowCell::Field(_) | RowCell::Append { .. } => Cell::Empty,
      })
      .collect();
    Ok(Row::Resolved { row_id: &row.id, holder_id: &holder.id, cells, leftovers: mapping.leftovers })
  }
}

type Attachments<'a> = BTreeMap<&'a Uid, Vec<RowAttachment<'a>>>;

fn trimmed_caption(column: &LegacyColumn) -> Option<&str> {
  let name = column.caption.trim();
  (!name.is_empty()).then_some(name)
}

/// Report only structural data. Never serialize an Item, a recipe instruction,
/// the content of an attachment or a remote target URL into the preview.
#[derive(Serialize)]
struct Snapshot<'a> {
  tables: BTreeMap<&'a Uid, Table<'a>>,
  attachments: Attachments<'a>,
  work: BTreeMap<&'a Uid, WorkSources<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkSources<'a> {
  recipe: bool,
  archetype_id: Option<&'a Uid>,
  #[serde(serialize_with = "serialize_inputs")]
  inputs: Option<&'a [WorkInput]>,
}

fn serialize_inputs<S: serde::Serializer>(inputs: &Option<&[WorkInput]>, serializer: S) -> Result<S::Ok, S::Error> {
  inputs.map(|values| values.iter().map(WorkInput::to_json).collect::<Vec<_>>()).serialize(serializer)
}

#[derive(Serialize)]
struct Table<'a> {
  active: bool,
  visible: usize,
  // Each row's cells use the same indices as these columns, including column zero.
  columns: Vec<Column<'a>>,
  rows: Vec<Row<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Column<'a> {
  caption: &'a str,
  binding: Option<&'a str>,
  proposed_name: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Row<'a> {
  Resolved {
    row_id: &'a Uid,
    holder_id: &'a Uid,
    cells: Vec<Cell<'a>>,
    // Hidden cells also appear here, in their original attachment order.
    leftovers: Vec<&'a Uid>,
  },
  Unavailable {
    row_id: &'a Uid,
  },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum Cell<'a> {
  Row(&'a Uid),
  Value { id: &'a Uid, field: Option<&'a str>, proposal: Option<&'a str> },
  Gap(&'a Uid),
  Empty,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Plan<'a> {
  owner_id: Option<&'a Uid>,
  totals: Totals,
  #[serde(flatten)]
  original: Snapshot<'a>,
  resolution: resolve::Resolution<'a>,
  work_repairs: BTreeMap<&'a Uid, repairs::WorkRepair<'a>>,
  call_repairs: Vec<calls::CallRepair<'a>>,
  gaps: candidate::Gaps<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Totals {
  live_items: usize,
  active_tables: usize,
  retained_layouts: usize,
  rows: usize,
  attachments: usize,
  new_fields: usize,
  table_findings: usize,
  changed_cells: usize,
  work_repairs: usize,
  affected_recipes: usize,
  stale_answers: usize,
  stopped_runs: usize,
  call_repairs: usize,
  retired_gaps: usize,
  referenced_gaps: usize,
}

impl LegacyLog {
  fn plan(&self, source: &std::path::Path) -> InfuResult<Plan<'_>> {
    let owner_id = self.items.values().next().map(|item| &item.owner_id);
    if self.items.values().any(|item| Some(&item.owner_id) != owner_id) {
      return Err("Cannot prepare a private table report for a log with multiple owners.".into());
    }
    if let Some(dir_id) = source
      .parent()
      .and_then(|p| p.file_name())
      .and_then(|s| s.to_str())
      .and_then(|s| s.strip_prefix("user_"))
      .filter(|s| is_uid(s))
      && owner_id.is_some_and(|owner| owner != dir_id)
    {
      return Err("The item log owner does not match its account directory.".into());
    }
    let original = self.snapshot()?;
    let resolution = self.resolve_names(&original)?;
    let work_repairs = self.work_repairs(&original, &resolution)?;
    let mut gaps = self.table_gaps(&original)?;
    let call_repairs = self.call_repairs(source, &mut gaps)?;
    let active_tables = original.tables.values().filter(|t| t.active).count();
    let totals = Totals {
      live_items: self.items.len(),
      active_tables,
      retained_layouts: original.tables.len() - active_tables,
      rows: original.tables.values().map(|t| t.rows.len()).sum(),
      attachments: original.attachments.values().flatten().filter(|a| !a.placeholder).count(),
      new_fields: resolution.assignments.len(),
      table_findings: resolution.review_count(),
      changed_cells: resolution.changed_cells().count(),
      work_repairs: work_repairs.len(),
      affected_recipes: work_repairs.values().filter(|w| w.recipe).count(),
      stale_answers: work_repairs.values().filter(|w| w.mark_stale).count(),
      stopped_runs: work_repairs.values().filter(|w| w.pending.is_some()).count(),
      call_repairs: call_repairs.len(),
      retired_gaps: gaps.retired.len(),
      referenced_gaps: gaps.referenced.len(),
    };
    Ok(Plan { owner_id, totals, original, resolution, work_repairs, call_repairs, gaps })
  }
}

pub(crate) fn preview(
  source: &std::path::Path,
  descriptor: &Map<String, Value>,
  records: impl Iterator<Item = InfuResult<Map<String, Value>>>,
  writer: impl std::io::Write,
) -> InfuResult<()> {
  let log = LegacyLog::replay_v44(descriptor, records)?;
  serde_json::to_writer_pretty(writer, &log.plan(source)?)?;
  Ok(())
}

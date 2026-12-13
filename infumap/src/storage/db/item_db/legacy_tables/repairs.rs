// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Compare effective work definitions against the original placements. No
//! instruction, answer content, or model request belongs in this report.

use std::collections::{BTreeMap, HashMap, HashSet};

use infusdk::db::kv_store::JsonLogSerializable;
use infusdk::item::work::{MAX_ARCHETYPE_DEPTH, WorkInput, WorkStatus};
use infusdk::item::{Item, ItemType, RelationshipToParent};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::{LegacyLog, Snapshot, resolve::Resolution};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkRepair<'a> {
  pub(super) recipe: bool,
  needs_repair: bool,
  pub(super) mark_stale: bool,
  pub(super) pending: Option<WorkStatus>,
  advice: &'static str,
  #[serde(rename = "stopRun", serialize_with = "serialize_stop")]
  pub(super) update: Option<Map<String, Value>>,
  findings: Vec<Finding<'a>>,
}

// Keep the full SDK update in the plan. Only the disposition of the pending
// run belongs in the report, never the original execution scope or read stamps.
fn serialize_stop<S: serde::Serializer>(update: &Option<Map<String, Value>>, serializer: S) -> Result<S::Ok, S::Error> {
  update.as_ref().and_then(|map| map.get("workRun")).map(|run| &run["status"]).serialize(serializer)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Finding<'a> {
  defined_by: &'a Uid,
  path: String,
  original: Value,
  reason: &'static str,
  #[serde(skip_serializing_if = "Option::is_none")]
  suggestion: Option<Value>,
  #[serde(skip_serializing_if = "Option::is_none")]
  table_id: Option<&'a Uid>,
  #[serde(skip_serializing_if = "Option::is_none")]
  column: Option<usize>,
  #[serde(skip_serializing_if = "Option::is_none")]
  old_caption: Option<&'a str>,
  #[serde(skip_serializing_if = "Option::is_none")]
  new_name: Option<String>,
  #[serde(skip_serializing_if = "Vec::is_empty")]
  changed_rows: Vec<&'a Uid>,
}

impl<'a> Finding<'a> {
  fn new(defined_by: &'a Uid, path: String, original: Value, reason: &'static str) -> Self {
    Self {
      defined_by,
      path,
      original,
      reason,
      suggestion: None,
      table_id: None,
      column: None,
      old_caption: None,
      new_name: None,
      changed_rows: Vec::new(),
    }
  }
}

struct Sources<'a> {
  children: HashMap<&'a Uid, Vec<(&'a Uid, &'a Uid)>>,
  changes: HashMap<(&'a Uid, usize), Vec<&'a Uid>>,
  renamed: HashSet<&'a Uid>,
  changed: HashSet<&'a Uid>,
}

impl LegacyLog {
  fn sources<'a>(&'a self, plan: &Resolution<'a>) -> Sources<'a> {
    let mut sources =
      Sources { children: HashMap::new(), changes: HashMap::new(), renamed: HashSet::new(), changed: HashSet::new() };
    for (table, row, index) in plan.changed_cells() {
      sources.changes.entry((table, index)).or_default().push(row);
      sources.changed.insert(table);
    }
    for (&id, columns) in &plan.columns {
      if columns.iter().zip(&self.columns[id]).any(|(new, old)| new.name != old.caption) {
        sources.renamed.insert(id);
        sources.changed.insert(id);
      }
    }
    let mut changed_holders = HashSet::new();
    for &id in plan.assignments.keys() {
      sources.changed.insert(id);
      if let Some(holder) = &self.items[id].parent_id {
        changed_holders.insert(holder);
      }
    }
    // Children-field inputs also work on non-table containers. Index all
    // direct placements, respecting the same single, same-owner link hop.
    for row in self.items.values().filter(|item| item.relationship_to_parent == RelationshipToParent::Child) {
      let Some(parent) = row.parent_id.as_ref().and_then(|id| self.items.get(id)) else { continue };
      let holder = if row.item_type == ItemType::Link {
        let Some(target) = row.link_to.as_ref().and_then(|id| self.items.get(id)) else { continue };
        if target.item_type == ItemType::Link {
          continue;
        }
        target
      } else {
        row
      };
      if row.owner_id == parent.owner_id && holder.owner_id == parent.owner_id {
        sources.children.entry(&parent.id).or_default().push((&row.id, &holder.id));
      }
    }
    for rows in sources.children.values_mut() {
      rows.sort_unstable();
    }
    // A row's own text is unchanged when a sibling gets a name. A
    // container read includes its children's attachments, also through
    // links. Match the two levels included in work read stamps.
    for _ in 0..2 {
      let containers: Vec<_> = sources
        .children
        .iter()
        .filter_map(|(&parent, rows)| {
          rows
            .iter()
            .any(|(_, holder)| changed_holders.contains(holder) || sources.changed.contains(holder))
            .then_some(parent)
        })
        .collect();
      sources.changed.extend(containers);
    }
    for link in self.items.values().filter(|item| item.item_type == ItemType::Link) {
      if let Some(target) = link.link_to.as_ref().and_then(|id| self.items.get(id))
        && target.owner_id == link.owner_id
        && target.item_type != ItemType::Link
        && sources.changed.contains(&target.id)
        && !plan.assignments.contains_key(&target.id)
      {
        sources.changed.insert(&link.id);
      }
    }
    sources
  }

  pub(super) fn work_repairs<'a>(
    &'a self,
    snapshot: &Snapshot<'a>,
    plan: &Resolution<'a>,
  ) -> InfuResult<BTreeMap<&'a Uid, WorkRepair<'a>>> {
    let sources = self.sources(plan);
    let mut result = BTreeMap::new();
    for &id in snapshot.work.keys() {
      let item = &self.items[id];
      let work = item.work.as_ref().unwrap();
      // Resolve each property independently. An explicit empty input list
      // masks inherited inputs without masking an inherited answer schema.
      let mut chain = vec![item];
      while chain.len() <= MAX_ARCHETYPE_DEPTH {
        let Some(next) =
          chain.last().and_then(|i| i.work.as_ref()?.archetype_id.as_ref()).and_then(|id| self.items.get(id))
        else {
          break;
        };
        if next.owner_id != item.owner_id
          || !next.work.as_ref().is_some_and(|w| w.recipe)
          || chain.iter().any(|i| i.id == next.id)
        {
          break;
        }
        chain.push(next);
      }
      let mut findings = Vec::new();
      let mut needs_repair = false;
      if let Some((owner, answer)) = chain.iter().find_map(|i| Some((&i.id, i.work.as_ref()?.answer.as_ref()?)))
        && let Some(names) = &answer.columns
      {
        if answer.repair_hint().is_some() {
          needs_repair = true;
          findings.push(Finding::new(owner, "workAnswer.columns".into(), json!(names), "conflictingAnswerFields"));
        } else if let Some(&(table, _)) = sources.children.get(id).and_then(|children| children.first())
          && let Some(columns) = plan.columns.get(table)
          && sources.renamed.contains(table)
          && columns.iter().map(|c| &c.name).ne(names.iter())
        {
          // Keep a valid schema if the last answer needed a different field
          // name. Only the result needs review before the next run.
          let mut issue = Finding::new(owner, "workAnswer.columns".into(), json!(names), "changedAnswerColumns");
          issue.table_id = Some(table);
          findings.push(issue);
        }
      }
      if let Some((owner, inputs)) = chain.iter().find_map(|i| Some((&i.id, i.work.as_ref()?.inputs.as_ref()?))) {
        for (index, input) in inputs.iter().enumerate() {
          let mut issue = Finding::new(owner, format!("workInputs[{index}]"), input.to_json(), "changedSource");
          let holder = item
            .parent_id
            .as_ref()
            .filter(|_| !work.recipe && item.relationship_to_parent == RelationshipToParent::Attachment);
          let changed_field = |holder: &Uid, field: &str| {
            snapshot.attachments.get(holder).into_iter().flatten().any(|a| {
              (plan.assignments.get(a.id).is_some_and(|name| name.eq_ignore_ascii_case(field))
                || a.field.is_some_and(|name| name.eq_ignore_ascii_case(field)) && sources.changed.contains(a.id))
                && self.items[a.id].owner_id == item.owner_id
            })
          };
          match input {
            WorkInput::Cell(name) => {
              needs_repair = true;
              issue.reason = "legacyCell";
              let row = holder.and_then(|id| self.items.get(id));
              if let Some(row) = row.filter(|row| row.relationship_to_parent == RelationshipToParent::Child)
                && let Some(table) = &row.parent_id
                && let Some(view) = snapshot.tables.get(table).filter(|view| view.active)
                && self.items[table].owner_id == item.owner_id
              {
                issue.table_id = Some(table);
                let mut matches =
                  view.columns.iter().enumerate().filter(|(_, c)| c.caption.trim().eq_ignore_ascii_case(name));
                match (matches.next(), matches.next()) {
                  (Some((index, _)), None) => issue.column = Some(index),
                  (_, Some(_)) => issue.reason = "ambiguousCaption",
                  _ => issue.reason = "missingCaption",
                }
                if let Some(index) = issue.column {
                  if sources.changes.get(&(table, index)).is_some_and(|rows| rows.contains(&&row.id)) {
                    issue.changed_rows.push(&row.id);
                  }
                  issue.suggestion = Some(if index == 0 {
                    json!({"attached":true})
                  } else {
                    json!({"field":plan.columns[table][index].name})
                  });
                }
              }
            }
            WorkInput::Column { table_id, index } => {
              needs_repair = true;
              issue.reason = "legacyColumn";
              issue.table_id = Some(table_id);
              let index = *index as usize;
              if self.items.get(table_id).is_some_and(|table| table.owner_id == item.owner_id)
                && let Some(column) = plan.columns.get(table_id).and_then(|columns| columns.get(index))
              {
                issue.column = Some(index);
                issue.changed_rows = sources.changes.get(&(table_id, index)).cloned().unwrap_or_default();
                // A whole first column means row items only. "children" would
                // also include their attachments, so it isn't an equivalent.
                if index > 0 {
                  issue.suggestion = Some(json!({"children":table_id,"field":column.name}));
                }
              }
            }
            WorkInput::DeletedColumn { table_id, .. } => {
              needs_repair = true;
              issue.reason = "deletedColumn";
              issue.table_id = Some(table_id);
            }
            WorkInput::Field(field) => {
              let Some(id) = holder.filter(|id| changed_field(id, field)) else { continue };
              issue.changed_rows.push(id);
            }
            WorkInput::ChildrenField { container_id, field } => {
              issue.changed_rows = sources
                .children
                .get(container_id)
                .into_iter()
                .flatten()
                .filter_map(|&(row, holder)| (row != id && holder != id && changed_field(holder, field)).then_some(row))
                .collect();
              if issue.changed_rows.is_empty() {
                continue;
              }
            }
            _ => {
              let source = match input {
                WorkInput::Attached => holder,
                WorkInput::Parent if !work.recipe && item.relationship_to_parent == RelationshipToParent::Child => {
                  item.parent_id.as_ref()
                }
                WorkInput::Children(id) | WorkInput::Item(id) => Some(id),
                _ => None,
              };
              let Some(source) = source.filter(|id| sources.changed.contains(id)) else { continue };
              if sources.renamed.contains(source) {
                issue.reason = "renamedCaption";
              }
              if plan.columns.contains_key(source) {
                issue.table_id = Some(source);
              }
            }
          }
          if let (Some(table), Some(index)) = (issue.table_id, issue.column) {
            issue.old_caption = Some(&self.columns[table][index].caption);
            issue.new_name = Some(plan.columns[table][index].name.clone());
          }
          findings.push(issue);
        }
      }
      if findings.is_empty() {
        continue;
      }
      let pending =
        work.run.as_ref().map(|r| r.status).filter(|s| matches!(s, WorkStatus::Queued | WorkStatus::Running));
      let mark_stale = work.run.as_ref().is_some_and(|run| {
        matches!(run.status, WorkStatus::Done | WorkStatus::Irrelevant)
          || run.ran_at.is_some()
          || run.ran_with.is_some()
      }) || sources.children.get(id).is_some_and(|rows| !rows.is_empty());
      let update = if mark_stale || pending.is_some() {
        let mut updated = item.clone();
        let fields = updated.work.as_mut().unwrap();
        fields.sources_changed |= mark_stale;
        if let Some(run) = fields.run.as_mut().filter(|_| pending.is_some()) {
          run.status = WorkStatus::Failed;
          run.error = Some(
            if needs_repair {
              "Repair the work settings before running again."
            } else {
              "Table migration changed the sources. Review them and run again."
            }
            .to_owned(),
          );
          updated.work_execution = None;
        }
        Some(Item::create_json_update(item, &updated)?)
      } else {
        None
      };
      let advice = if needs_repair {
        "Repair each setting on its defining item. Check any suggested selector against the affected rows before running."
      } else {
        "Review changed sources and answer headings before rerunning this work."
      };
      result
        .insert(id, WorkRepair { recipe: work.recipe, needs_repair, mark_stale, pending, update, findings, advice });
    }
    Ok(result)
  }
}

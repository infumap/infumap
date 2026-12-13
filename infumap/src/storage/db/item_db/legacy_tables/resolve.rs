// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Plan the new headings and attachment fields against a single immutable v44 snapshot.

use std::collections::{BTreeMap, HashMap, HashSet};

use infusdk::item::legacy_table::LegacyColumn;
use infusdk::item::table_row::{RowAttachment, RowCell, TableRow, column_fields, resolve_table_row, validate_columns};
use infusdk::item::{Item, ItemType, RelationshipToParent, TableColumn};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use serde::Serialize;

use super::{Attachments, Cell, LegacyLog, Row, Snapshot, Table};

#[derive(Default, Serialize)]
pub(super) struct Resolution<'a> {
  pub(super) columns: BTreeMap<&'a Uid, Vec<TableColumn>>,
  // Only newly named attachments. Existing fields stay on the original items.
  pub(super) assignments: BTreeMap<&'a Uid, String>,
  review: Vec<Review<'a>>,
  placements: Vec<Placement<'a>>,
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Review<'a> {
  RetainedSettings {
    advice: &'static str,
    table_id: &'a Uid,
  },
  Column {
    advice: &'static str,
    table_id: &'a Uid,
    column: usize,
    caption: &'a str,
    name: String,
    issues: Vec<ColumnIssue>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    conflicts: Vec<ExistingValue<'a>>,
  },
  UnavailableRow {
    advice: &'static str,
    table_id: &'a Uid,
    row_id: &'a Uid,
  },
  ForeignAttachment {
    advice: &'static str,
    table_id: &'a Uid,
    holder_id: &'a Uid,
    attachment_id: &'a Uid,
  },
  AttachmentConflict {
    advice: &'static str,
    holder_id: &'a Uid,
    proposals: Vec<Proposal<'a>>,
  },
  FieldConflict {
    advice: &'static str,
    holder_id: &'a Uid,
    proposals: Vec<Proposal<'a>>,
  },
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExistingValue<'a> {
  holder_id: &'a Uid,
  attachment_id: &'a Uid,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum ColumnIssue {
  Blank,
  Default,
  Repeated,
  ExistingField,
  ReservedBinding,
  Adjusted,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Proposal<'a> {
  table_id: &'a Uid,
  row_id: &'a Uid,
  column: usize,
  attachment_id: &'a Uid,
  name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Placement<'a> {
  table_id: &'a Uid,
  row_id: &'a Uid,
  holder_id: &'a Uid,
  changes: Vec<CellChange<'a>>,
  inline: Vec<&'a Uid>,
  overflow: Vec<&'a Uid>,
}

#[derive(Serialize)]
struct CellChange<'a> {
  reason: &'static str,
  advice: &'static str,
  column: usize,
  before: Option<&'a Uid>,
  after: Option<&'a Uid>,
}

// A field anywhere on a holder could fill an old empty cell, even if it was
// never shown in this view. Reserve it across the entire table.
fn existing_fields<'a>(table: &Table<'a>, attachments: &Attachments<'a>) -> HashMap<String, Vec<ExistingValue<'a>>> {
  let mut holders = HashSet::new();
  let mut existing = HashMap::<String, Vec<ExistingValue>>::new();
  for row in &table.rows {
    let Row::Resolved { holder_id, .. } = row else { continue };
    if !holders.insert(*holder_id) {
      continue;
    }
    for value in attachments.get(holder_id).into_iter().flatten() {
      if let Some(field) = value.field {
        existing
          .entry(field.to_ascii_lowercase())
          .or_default()
          .push(ExistingValue { holder_id, attachment_id: value.id });
      }
    }
  }
  existing
}

fn resolve_columns<'a>(
  table_id: &'a Uid,
  table: &Table<'a>,
  original: &'a [LegacyColumn],
  attachments: &Attachments<'a>,
  review: &mut Vec<Review<'a>>,
) -> InfuResult<Vec<TableColumn>> {
  if !table.active && original.len() > 1 {
    review.push(Review::RetainedSettings {
      advice: "Check the saved headings before switching back to table layout.",
      table_id,
    });
  }
  let existing = existing_fields(table, attachments);
  let mut bindings = HashSet::new();
  let mut counts = HashMap::new();
  let mut reserved: HashSet<_> = existing.keys().cloned().collect();
  for column in original.iter().skip(1) {
    let caption = column.caption.trim().to_ascii_lowercase();
    if let Some(field) = &column.field {
      bindings.insert(field.to_ascii_lowercase());
      reserved.insert(field.to_ascii_lowercase());
    } else {
      // Protect literal headings from suffixes allocated to earlier columns.
      reserved.insert(caption.clone());
    }
    *counts.entry(caption).or_insert(0) += 1;
  }
  let mut claimed = HashSet::new();
  let mut columns = Vec::with_capacity(original.len());
  for (index, column) in original.iter().enumerate() {
    if index == 0 {
      columns.push(TableColumn { name: column.caption.clone(), width_gr: column.width_gr, align: column.align });
      continue;
    }
    let mut issues = Vec::new();
    let mut conflicts = Vec::new();
    let caption = column.caption.trim();
    let key = caption.to_ascii_lowercase();
    if caption.is_empty() {
      issues.push(ColumnIssue::Blank);
    } else {
      if key.strip_prefix("col ").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
        issues.push(ColumnIssue::Default);
      }
      if counts[&key] > 1 {
        issues.push(ColumnIssue::Repeated);
      }
    }
    let name = if let Some(binding) = &column.field {
      binding.clone()
    } else {
      let base = if caption.is_empty() { format!("col {index}") } else { caption.to_owned() };
      let key = base.to_ascii_lowercase();
      if let Some(values) = existing.get(&key) {
        conflicts = values.clone();
        issues.push(ColumnIssue::ExistingField);
      }
      if bindings.contains(&key) {
        issues.push(ColumnIssue::ReservedBinding);
      }
      if !caption.is_empty() && conflicts.is_empty() && !bindings.contains(&key) && claimed.insert(key) {
        base
      } else {
        let mut name = base.clone();
        let mut suffix = 2;
        while !reserved.insert(name.to_ascii_lowercase()) {
          name = format!("{base} ({suffix})");
          suffix += 1;
        }
        name
      }
    };
    if name != column.caption {
      issues.push(ColumnIssue::Adjusted);
    }
    if !issues.is_empty() {
      review.push(Review::Column {
        advice: "Check the chosen name against existing fields before renaming the column or its values.",
        table_id,
        column: index,
        caption: &column.caption,
        name: name.clone(),
        issues,
        conflicts,
      });
    }
    columns.push(TableColumn { name, width_gr: column.width_gr, align: column.align });
  }
  validate_columns(&columns)?;
  Ok(columns)
}

impl LegacyLog {
  pub(super) fn resolve_names<'a>(&'a self, snapshot: &Snapshot<'a>) -> InfuResult<Resolution<'a>> {
    let mut plan = Resolution::default();
    let mut proposals = BTreeMap::<&Uid, Vec<Proposal>>::new();
    for (&table_id, table) in &snapshot.tables {
      let columns = resolve_columns(table_id, table, &self.columns[table_id], &snapshot.attachments, &mut plan.review)?;
      let mut seen = HashSet::new();
      for row in &table.rows {
        let (row_id, holder_id, cells) = match row {
          Row::Resolved { row_id, holder_id, cells, .. } => (*row_id, *holder_id, cells),
          Row::Unavailable { row_id } => {
            plan.review.push(Review::UnavailableRow {
              advice: "Check the row link and inspect its target in the owning account.",
              table_id,
              row_id,
            });
            continue;
          }
        };
        // Repeated links have identical cells. A direct placement in the same
        // table must still get its higher priority, even if a link came first.
        if !seen.insert((holder_id, row_id == holder_id)) {
          continue;
        }
        for (column, cell) in cells.iter().enumerate().skip(1) {
          let Cell::Value { id, field: None, .. } = cell else { continue };
          if self.items[*id].owner_id != self.items[holder_id].owner_id {
            plan.review.push(Review::ForeignAttachment {
              advice: "Review this attachment with its owner before naming it.",
              table_id,
              holder_id,
              attachment_id: id,
            });
            continue;
          }
          // Use the occupied slot even when its original heading was blank.
          proposals.entry(holder_id).or_default().push(Proposal {
            table_id,
            row_id,
            column,
            attachment_id: id,
            name: columns[column].name.clone(),
          });
        }
      }
      plan.columns.insert(table_id, columns);
    }
    for (holder_id, candidates) in proposals {
      plan.resolve_holder(holder_id, candidates);
    }
    plan.compare_views(self, snapshot)?;
    Ok(plan)
  }
}

impl<'a> Resolution<'a> {
  pub(super) fn review_count(&self) -> usize {
    self.review.len()
  }

  pub(super) fn changed_cells(&self) -> impl Iterator<Item = (&'a Uid, &'a Uid, usize)> + '_ {
    self.placements.iter().flat_map(|row| row.changes.iter().map(|change| (row.table_id, row.row_id, change.column)))
  }

  fn resolve_holder(&mut self, holder_id: &'a Uid, proposals: Vec<Proposal<'a>>) {
    let mut by_attachment = BTreeMap::<&Uid, Vec<Proposal>>::new();
    for proposal in proposals {
      by_attachment.entry(proposal.attachment_id).or_default().push(proposal);
    }
    let mut by_field = BTreeMap::<String, Vec<Proposal>>::new();
    let mut ambiguous = HashSet::new();
    for (id, mut candidates) in by_attachment {
      let direct = candidates.iter().position(|p| p.row_id == holder_id);
      if candidates.iter().any(|p| !p.name.eq_ignore_ascii_case(&candidates[0].name)) {
        self.review.push(Review::AttachmentConflict {
          advice: "Choose one field for this attachment and align the linked views.",
          holder_id,
          proposals: candidates.clone(),
        });
        if direct.is_none() {
          // Keep these claims in the reverse check too. Discarding them now
          // could make a second, equally disputed attachment look unanimous.
          ambiguous.insert(id);
        }
      }
      if let Some(index) = direct {
        let winner = candidates.swap_remove(index);
        by_field.entry(winner.name.to_ascii_lowercase()).or_default().push(winner);
      } else {
        for proposal in candidates {
          by_field.entry(proposal.name.to_ascii_lowercase()).or_default().push(proposal);
        }
      }
    }
    for (_, candidates) in by_field {
      let first = &candidates[0];
      let winner = if candidates.iter().any(|p| p.attachment_id != first.attachment_id) {
        self.review.push(Review::FieldConflict {
          advice: "Choose one attachment for this field and give the other values distinct names.",
          holder_id,
          proposals: candidates.clone(),
        });
        let mut direct = candidates.iter().filter(|p| p.row_id == holder_id);
        let Some(only) = direct.next() else { continue };
        if direct.next().is_some() {
          continue;
        }
        only
      } else {
        // Agreeing links may use different casing. Preserve the spelling of
        // the lowest table ID, independent of the order of discovery.
        candidates.iter().min_by_key(|p| p.table_id).unwrap()
      };
      if !ambiguous.contains(winner.attachment_id) {
        self.assignments.insert(winner.attachment_id, winner.name.clone());
      }
    }
  }

  fn compare_views(&mut self, log: &'a LegacyLog, snapshot: &Snapshot<'a>) -> InfuResult<()> {
    let disputed: HashSet<_> = self
      .review
      .iter()
      .flat_map(|issue| match issue {
        Review::AttachmentConflict { proposals, .. } | Review::FieldConflict { proposals, .. } => proposals.as_slice(),
        _ => &[],
      })
      .map(|p| p.attachment_id)
      .collect();
    for (&table_id, table) in &snapshot.tables {
      for row in &table.rows {
        let Row::Resolved { row_id, holder_id, cells, .. } = row else { continue };
        let values = snapshot.attachments.get(holder_id).into_iter().flatten().map(|value| RowAttachment {
          field: value.field.or_else(|| self.assignments.get(value.id).map(String::as_str)),
          ..*value
        });
        let after = resolve_table_row(row_id, holder_id, column_fields(&self.columns[table_id]), table.visible, values)
          .map_err(|error| format!("Table '{table_id}', row '{row_id}' after field resolution: {error}"))?;
        let mut changes = Vec::new();
        // Compare every configured slot, including hidden columns and old
        // gaps that a field inferred through another view might now fill.
        for (column, cell) in cells.iter().enumerate().skip(1) {
          let before = match cell {
            Cell::Value { id, .. } => Some(*id),
            _ => None,
          };
          let after = after.attachment_id(column).map(|id| &log.items[id].id);
          if before != after {
            // Existing named placements must never move. Only a field
            // inferred in a different view can fill a previously empty slot.
            if before.is_some_and(|id| log.items[id].field.is_some() || !disputed.contains(id))
              || after.is_some_and(|id| !self.assignments.contains_key(id))
            {
              return Err(
                format!("Unexplained field change in table '{table_id}', row '{row_id}', column {column}.").into(),
              );
            }
            let reason = match (before, after) {
              (Some(_), Some(_)) => "anotherViewSelectedDifferentValue",
              (None, Some(_)) => "fieldInferredInAnotherView",
              (Some(id), None) if self.assignments.contains_key(id) => "anotherViewSelectedDifferentField",
              _ => "conflictingProposalsLeftValueUnnamed",
            };
            changes.push(CellChange {
              column,
              before,
              after,
              reason,
              advice: "Check the holder's fields and align the column with the intended attachment.",
            });
          }
        }
        let mut inline = Vec::new();
        let mut overflow = Vec::new();
        for id in after.leftovers {
          let item = &log.items[id];
          if item.field.is_some() || self.assignments.contains_key(id) {
            overflow.push(&item.id);
          } else {
            inline.push(&item.id);
          }
        }
        if !changes.is_empty() || !inline.is_empty() || !overflow.is_empty() {
          self.placements.push(Placement { table_id, row_id, holder_id, changes, inline, overflow });
        }
      }
    }
    Ok(())
  }

  pub(super) fn verify_views(&self, snapshot: &Snapshot<'_>, items: &HashMap<Uid, Item>) -> InfuResult<()> {
    let mut attachments = HashMap::<&Uid, Vec<&Item>>::new();
    for item in items.values().filter(|item| item.relationship_to_parent == RelationshipToParent::Attachment) {
      if let Some(parent) = &item.parent_id {
        attachments.entry(parent).or_default().push(item);
      }
    }
    for group in attachments.values_mut() {
      group.sort_unstable_by(|a, b| a.ordering.cmp(&b.ordering).then_with(|| a.id.cmp(&b.id)));
    }
    let mut reports: HashMap<_, _> = self.placements.iter().map(|p| ((p.table_id, p.row_id), p)).collect();
    for (&table_id, table) in &snapshot.tables {
      for row in &table.rows {
        let Row::Resolved { row_id, holder_id, cells, .. } = row else { continue };
        let values = attachments.get(holder_id).map(Vec::as_slice).unwrap_or_default();
        let mapped = TableRow::from_items(&items[table_id], &items[*row_id], &items[*holder_id], values, 0)?;
        let report = reports.remove(&(table_id, *row_id));
        let mut changes = report.into_iter().flat_map(|p| &p.changes);
        let error = || format!("Unexpected migration placement in table '{table_id}', row '{row_id}'.");
        if mapped.cells.len() != cells.len() || mapped.cells.first() != Some(&RowCell::Row(row_id)) {
          return Err(error().into());
        }
        for (column, cell) in cells.iter().enumerate().skip(1) {
          let before = if let Cell::Value { id, .. } = cell { Some(*id) } else { None };
          let after = mapped.attachment_id(column);
          if before != after
            && !changes.next().is_some_and(|c| c.column == column && c.before == before && c.after == after)
          {
            return Err(error().into());
          }
        }
        let (inline, overflow): (Vec<_>, Vec<_>) =
          mapped.leftovers.iter().copied().partition(|id| items[*id].field.is_none());
        if changes.next().is_some()
          || inline != report.map_or(&[][..], |p| p.inline.as_slice())
          || overflow != report.map_or(&[][..], |p| p.overflow.as_slice())
        {
          return Err(error().into());
        }
        // A hidden cell is also in overflow. Count each attachment once,
        // including values outside every configured column.
        let mut remaining: HashSet<_> =
          values.iter().filter(|v| v.item_type != ItemType::Placeholder).map(|v| &v.id).collect();
        for (_, id) in mapped.ordered_attachments() {
          if !remaining.remove(id) {
            return Err(error().into());
          }
        }
        if !remaining.is_empty() {
          return Err(error().into());
        }
      }
    }
    if !reports.is_empty() {
      return Err("Migration report contains an unknown placement.".into());
    }
    Ok(())
  }
}

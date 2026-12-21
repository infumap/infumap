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

//! An `infumap_update` call planned and written under one database lock, each item as the update-item command writes
//! it, so open views get the same container sync deltas and search the same indexing. The items a move makes and
//! deletes, including composites, are written as the add-item and delete-item commands write them.

use std::collections::{HashMap, HashSet};

use infusdk::item::{ItemType, RelationshipToParent};
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::Uid;
use tokio::sync::MutexGuard;

use super::plan::{UpdatePlan, plan};
use super::spec::UpdateCall;
use crate::ai::document_pipeline::dequeue_document_fragment_item_if_active;
use crate::ai::fragment::delete_item_fragment_artifacts;
use crate::ai::fragment_indexing::enqueue_item_search_index_removal;
use crate::ai::geo::delete_item_geo_artifacts;
use crate::ai::image_tagging::delete_item_image_tag_dir;
use crate::ai::text_extraction::delete_item_text_dir;
use crate::ai::title_indexing::enqueue_item_title_index_update;
use crate::storage::db::Db;
use crate::storage::db::container_sync::ContainerSyncDelta;
use crate::web::routes::command::item_ops::{UpdateFollowUp, after_item_update, write_item_update};
use crate::web::routes::command::workspace_tools::access::Grant;
use crate::web::routes::command::workspace_tools::fields::{Problem, ProblemCode};
use crate::web::routes::command::{
  add_attachment_snapshot_delta_for_parent, build_child_upsert_delta, flush_container_sync_changes,
  maybe_container_id_for_attachment_parent, merge_container_delta,
};

/// A call written.
pub struct Done {
  pub plan: UpdatePlan,
  user_id: Uid,
  follow_ups: Vec<UpdateFollowUp>,
  /// New items and attachment holders whose titles are to be indexed.
  indexed: Vec<Uid>,
}

impl Done {
  /// Queues the search indexing the updates leave. Call once the database lock is released, as the commands do: the
  /// indexers take the lock themselves.
  pub fn finish(self) -> UpdatePlan {
    for follow_up in self.follow_ups {
      follow_up.queue();
    }
    for item in &self.plan.deleted {
      enqueue_item_search_index_removal(&self.user_id, &item.id);
    }
    for id in &self.indexed {
      enqueue_item_title_index_update(&self.user_id, id);
    }
    self.plan
  }
}

/// Plans a call and, if it has no problems, writes it. With problems nothing is written.
///
/// Planning and writing happen under the one lock the caller holds, so nothing changes between the checks and the
/// writes. A failure part way through the writes leaves the items written so far, as for add.
pub async fn execute(
  db: &mut MutexGuard<'_, Db>,
  grant: &Grant<'_>,
  call: &UpdateCall,
  approved_rename: Option<&str>,
) -> InfuResult<Result<Done, Vec<Problem>>> {
  let plan = match plan(db, grant, call) {
    Ok(plan) => plan,
    Err(problems) => return Ok(Err(problems)),
  };
  if let Some(token) = approved_rename
    && plan.rename_token.as_deref() != Some(token)
  {
    return Ok(Err(vec![Problem {
      code: ProblemCode::InvalidInput,
      path: "changes[0].renameField".to_owned(),
      message: "The rename scope changed after preview. Review the table and request a new rename.".to_owned(),
    }]));
  }
  Ok(Ok(write_plan(db, grant, plan).await?))
}

pub(in crate::web::routes::command::workspace_tools) async fn write_plan(
  db: &mut MutexGuard<'_, Db>,
  grant: &Grant<'_>,
  plan: UpdatePlan,
) -> InfuResult<Done> {
  let staleness = crate::web::routes::command::work_items::StalenessWatch::before_fields(
    db,
    &grant.user_id.to_owned(),
    plan.created.iter().chain(&plan.deleted).chain(plan.items.iter().flat_map(|(a, b)| [a, b])),
  );
  // Create new composites before moving members into them. Delete old ones last.
  for item in &plan.created {
    db.item.add(item.clone()).await?;
  }
  let mut deltas = HashMap::new();
  let mut follow_ups = Vec::new();
  if plan.rename_token.is_some() {
    db.item.rename_fields(&grant.user_id.to_owned(), &plan.items).await?;
    for (old, item) in &plan.items {
      follow_ups.push(after_item_update(db, old, item, false, &mut deltas)?);
    }
  } else {
    for (old, item) in &plan.items {
      follow_ups.push(write_item_update(db, old, item, &mut deltas).await?);
    }
  }
  // Converting a composite can consume a heading note. Remove its associated data too.
  let data_dir = db.item.data_dir().to_owned();
  for item in &plan.deleted {
    db.item.remove(&item.id).await?;
    if item.item_type == ItemType::Note {
      dequeue_document_fragment_item_if_active(&item.id);
      delete_item_text_dir(&data_dir, &item.owner_id, &item.id).await?;
      delete_item_image_tag_dir(&data_dir, &item.owner_id, &item.id).await?;
      delete_item_geo_artifacts(&data_dir, &item.owner_id, &item.id).await?;
      delete_item_fragment_artifacts(&data_dir, &item.owner_id, &item.id).await?;
    }
  }

  // The deltas for made and deleted items, and attachment snapshots taken again once everything is written: the ones
  // each update recorded were taken part way, and a later snapshot replaces an earlier one.
  let created_ids = plan.created.iter().map(|item| &item.id).collect::<HashSet<_>>();
  let attachment_parents = plan
    .created
    .iter()
    .chain(plan.deleted.iter())
    .chain(plan.items.iter().flat_map(|(old, item)| [old, item]))
    .filter(|item| item.relationship_to_parent == RelationshipToParent::Attachment)
    .filter_map(|item| item.parent_id.as_ref())
    .collect::<HashSet<_>>();
  for item in &plan.created {
    let Some(parent_id) = item.parent_id.as_ref().filter(|parent_id| !created_ids.contains(parent_id)) else {
      continue;
    };
    if item.relationship_to_parent == RelationshipToParent::Child {
      merge_container_delta(&mut deltas, parent_id, build_child_upsert_delta(db, item)?);
    }
  }
  for item in &plan.deleted {
    if let Some(parent_id) =
      item.parent_id.as_ref().filter(|_| item.relationship_to_parent == RelationshipToParent::Child)
    {
      let mut delta = ContainerSyncDelta::default();
      delta.add_child_delete(&item.id);
      merge_container_delta(&mut deltas, parent_id, delta);
    }
  }
  for parent_id in attachment_parents {
    if db.item.get(parent_id).is_err() {
      continue;
    }
    if let Some(container_id) = maybe_container_id_for_attachment_parent(db, parent_id)? {
      let mut delta = ContainerSyncDelta::default();
      add_attachment_snapshot_delta_for_parent(db, &mut delta, parent_id)?;
      merge_container_delta(&mut deltas, &container_id, delta);
    }
  }
  // An item's attachments are part of what search matches for it. The update follow-ups index the parent an
  // attachment left. Also index the new holder and newly created composites.
  let mut indexed = Vec::<Uid>::new();
  let joined = plan.items.iter().filter(|(old, item)| old.parent_id != item.parent_id).map(|(_, item)| item);
  for item in plan.created.iter().chain(plan.deleted.iter()).chain(joined) {
    let id = match item.relationship_to_parent {
      RelationshipToParent::Attachment => item.parent_id.as_ref(),
      _ if created_ids.contains(&item.id) => Some(&item.id),
      _ => None,
    };
    if let Some(id) = id.filter(|id| !indexed.contains(id) && db.item.get(id).is_ok()) {
      indexed.push(id.clone());
    }
  }
  // A command returns the ack so the client that sent it knows it already has these versions. Here no client sent the
  // write: the chat's client asks for a container sync when the tool finishes, and gets the deltas like any other view.
  let _ = flush_container_sync_changes(db, &grant.user_id.to_owned(), deltas, Default::default());
  staleness.send_changes(db);
  Ok(Done { plan, user_id: grant.user_id.to_owned(), follow_ups, indexed })
}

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
//! it, so open views get the same container sync deltas and search the same indexing.

use std::collections::HashMap;

use infusdk::util::infu::InfuResult;
use tokio::sync::MutexGuard;

use super::plan::{UpdatePlan, plan};
use super::spec::UpdateCall;
use crate::storage::db::Db;
use crate::web::routes::command::chat::fields::Problem;
use crate::web::routes::command::chat::grant::Grant;
use crate::web::routes::command::flush_container_sync_changes;
use crate::web::routes::command::item_ops::{UpdateFollowUp, write_item_update};

/// A call written.
pub struct Done {
  pub plan: UpdatePlan,
  follow_ups: Vec<UpdateFollowUp>,
}

impl Done {
  /// Queues the search indexing the updates leave. Call once the database lock is released, as the commands do: the
  /// indexers take the lock themselves.
  pub fn finish(self) -> UpdatePlan {
    for follow_up in self.follow_ups {
      follow_up.queue();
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
) -> InfuResult<Result<Done, Vec<Problem>>> {
  let plan = match plan(db, grant, call) {
    Ok(plan) => plan,
    Err(problems) => return Ok(Err(problems)),
  };
  let mut deltas = HashMap::new();
  let mut follow_ups = Vec::new();
  for (old, item) in &plan.items {
    follow_ups.push(write_item_update(db, old, item, &mut deltas).await?);
  }
  // A command returns the ack so the client that sent it knows it already has these versions. Here no client sent the
  // write: the chat's client asks for a container sync when the tool finishes, and gets the deltas like any other view.
  let _ = flush_container_sync_changes(db, &grant.user_id.to_owned(), deltas, Default::default());
  Ok(Ok(Done { plan, follow_ups }))
}

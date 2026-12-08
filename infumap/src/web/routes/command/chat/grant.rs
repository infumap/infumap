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

//! What a chat may write to, which `infumap_add` and `infumap_update` share.

use std::collections::HashSet;

use infusdk::item::{Item, ItemType};
use infusdk::util::uid::Uid;

use crate::storage::db::Db;
use crate::web::routes::command::scope::ResolvedScope;

const MAX_ANCESTORS: usize = 64;

/// Where the chat may write: the user's items in the chat's scope, and items on what the user attached to a message in
/// this chat (see `writable`). A chat started from the chat panel has the page the user is on attached, often outside
/// a collection scope; adding to a table on that page is as natural as adding to the page.
///
/// This merges read and write authority, which a real feature must not do. It is the experiment's rule.
pub struct Grant<'a> {
  pub user_id: &'a str,
  pub scope: Option<&'a ResolvedScope>,
  pub attached: &'a HashSet<Uid>,
}

impl Grant<'_> {
  pub fn in_scope(&self, db: &Db, item: &Item) -> bool {
    self.scope.is_none_or(|scope| scope.contains(db, item))
  }

  /// Whether the chat may see `item`, to name it as a link's target or an anchor: in the scope, or the user attached
  /// it or something it is in.
  pub fn visible(&self, db: &Db, item: &Item) -> bool {
    self.in_scope(db, item) || ancestry(db, item).iter().any(|ancestor| self.attached.contains(&ancestor.id))
  }

  /// Whether the chat may change `item`, or add to it: in the scope, or on what the user attached, which is the
  /// attached item and what is in or attached to it up to the nearest page. So attaching a page lets the chat write to
  /// its own items, tables, rows, cells, composites and attachments, but not to the pages inside it, which the user may
  /// never have looked at: from the chat panel on Home, anything below would be almost the whole workspace.
  pub fn writable(&self, db: &Db, item: &Item) -> bool {
    self.in_scope(db, item) || reach(db, item).iter().any(|holder| self.attached.contains(&holder.id))
  }
}

/// The item and what holds it, up to and including the nearest page: itself, if it is a page.
pub fn reach<'a>(db: &'a Db, item: &'a Item) -> Vec<&'a Item> {
  let mut chain = ancestry(db, item);
  if let Some(page) = chain.iter().position(|holder| holder.item_type == ItemType::Page) {
    chain.truncate(page + 1);
  }
  chain
}

/// The item and what it is in or attached to, up to its root page.
pub fn ancestry<'a>(db: &'a Db, item: &'a Item) -> Vec<&'a Item> {
  let mut chain = vec![item];
  let mut seen = HashSet::from([&item.id]);
  let mut current = item;
  while let Some(parent) = current.parent_id.as_ref().and_then(|id| db.item.get(id).ok()) {
    if !seen.insert(&parent.id) || chain.len() > MAX_ANCESTORS {
      break;
    }
    chain.push(parent);
    current = parent;
  }
  chain
}

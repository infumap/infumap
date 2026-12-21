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

//! Scope limits discovery. Explicit grants permit direct access and bound workspace writes.

use std::collections::HashSet;

use infusdk::item::{Item, ItemType};
use infusdk::util::uid::Uid;

use crate::storage::db::Db;
use crate::web::routes::command::scope::{ResolvedScope, readable, resolve_content};
use crate::web::routes::command::workspace_tools::container_fragments::item_link;

/// The caller's readable items, restricted by scope and extended by explicit grants.
pub(in crate::web::routes::command) struct Access<'a> {
  pub user_id: &'a str,
  pub scope: Option<&'a ResolvedScope>,
  /// Items the caller was given, readable outside its scope with what is directly on them.
  pub granted: Option<&'a HashSet<Uid>>,
}

impl Access<'_> {
  pub fn restricted(&self) -> bool {
    self.scope.is_some() || self.granted.is_some()
  }

  /// Whether `item` may be read, or listed where it is. A page directly on something granted is listed, but its
  /// contents are not readable unless it is granted too (`can_read_contents`): the grant reaches as far as writes do.
  pub fn can_read(&self, db: &Db, item: &Item) -> bool {
    self.allowed(db, item)
      && (self.in_scope(db, item)
        || self.granted_holds(db, item)
        || (item.item_type == ItemType::Page
          && item
            .parent_id
            .as_ref()
            .and_then(|id| db.item.get(id).ok())
            .is_some_and(|parent| self.granted_holds(db, parent))))
  }

  /// Whether what is in a container may be read: it is in scope, or on something granted.
  pub fn can_read_contents(&self, db: &Db, container: &Item) -> bool {
    self.allowed(db, container) && (self.in_scope(db, container) || self.granted_holds(db, container))
  }

  fn allowed(&self, db: &Db, item: &Item) -> bool {
    readable(item, self.user_id) && !crate::ai::search_eligibility::is_in_trash(db, item)
  }

  fn in_scope(&self, db: &Db, item: &Item) -> bool {
    self.scope.is_none_or(|scope| scope.contains(db, item))
  }

  fn granted_holds(&self, db: &Db, item: &Item) -> bool {
    self.granted.is_some_and(|granted| holds(granted, db, item))
  }

  /// The item a placement displays. A link whose target is outside the scope has no content.
  pub fn content<'a>(&self, db: &'a Db, item: &'a Item) -> Option<&'a Item> {
    resolve_content(db, item, self.user_id).filter(|content| self.can_read(db, content))
  }
}

const MAX_ANCESTORS: usize = 64;

/// Where the chat may write: what the user gave it, never what its scope covers. The user gives the chat the page
/// each message is sent from (`UserRecord::sent_from`) and the items they attach to a message, and the chat has the
/// pages it made itself (see `granted_ids`). Each is granted for the rest of the chat, with what is in it or attached
/// to it up to the nearest page (`reach`).
///
/// A scope only limits what the model finds on its own. A collection of good sources, or everything except private
/// material shown in a demo, says what is worth reading, not what may be changed. An earlier rule also let a chat
/// limited to a collection or chosen items write anywhere in it, which let one instruction planted in a document the
/// model reads change, or trash, anything in the scope. What the user gives is chosen by their navigation and
/// gestures, which text the model reads can't choose.
pub struct Grant<'a> {
  pub user_id: &'a str,
  pub scope: Option<&'a ResolvedScope>,
  pub granted: &'a HashSet<Uid>,
}

impl Grant<'_> {
  pub fn access(&self) -> Access<'_> {
    Access { user_id: self.user_id, scope: self.scope, granted: Some(self.granted) }
  }

  pub fn in_scope(&self, db: &Db, item: &Item) -> bool {
    self.scope.is_none_or(|scope| scope.contains(db, item))
  }

  /// Whether the chat may see `item`, to name it as a link's target or an anchor: in the scope, or in or attached to
  /// something granted, at any depth.
  pub fn visible(&self, db: &Db, item: &Item) -> bool {
    self.in_scope(db, item) || ancestry(db, item).iter().any(|ancestor| self.granted.contains(&ancestor.id))
  }

  /// Whether the chat may change `item`, or add to it: it is on something granted, which is the granted item and what
  /// is in or attached to it up to the nearest page. So a granted page lets the chat write to its own items, tables,
  /// rows, cells, composites and attachments, but not to the pages inside it, which the user may never have looked
  /// at: from the chat panel on Home, anything below would be almost the whole workspace.
  /// Nothing in a work item's answer is, wherever it is: only a run changes an answer.
  pub fn writable(&self, db: &Db, item: &Item) -> bool {
    holds(self.granted, db, item) && super::super::work_items::answer_refusal(db, item).is_none()
  }

  /// Why the chat may see `item` but not write to it, for a problem's message. `done` is what writing would do: "added
  /// to", "changed".
  pub fn unwritable_message(&self, db: &Db, item: &Item, done: &str) -> String {
    // Not the UI's wording, which points at its Detach: what the chat can do instead is a call, on the work item.
    if let Some(work_item) = super::super::work_items::answer_holder(db, item) {
      return format!(
        "This is in the answer of the work item {}, which only a run changes. To change it, first replace the work \
         item with its answer, with infumap_work \"detach\"; for a new answer, run it again with infumap_work \"run\".",
        item_link(work_item)
      );
    }
    let page = reach(db, item)
      .last()
      .filter(|page| self.access().can_read(db, page))
      .map_or_else(|| "The containing page".to_owned(), |page| item_link(page));
    let inside = if ancestry(db, item).iter().any(|ancestor| self.granted.contains(&ancestor.id)) {
      format!(
        "{} is inside a page this chat can change, but only what is directly on such a page can be {done}: its \
               items, tables, composites and attachments, not the pages inside it. ",
        item_link(item)
      )
    } else {
      String::new()
    };
    format!(
      "{inside}This chat can change only what is directly on a page a user message was sent from, on an item the user \
       attached, or on a page this chat made. {page} is none of these. The user can send a message from it, or attach \
       it to one."
    )
  }
}

/// Whether `item` is on something granted: the item, or what it is in or attached to up to the nearest page, is one.
pub fn holds(granted: &HashSet<Uid>, db: &Db, item: &Item) -> bool {
  reach(db, item).iter().any(|holder| granted.contains(&holder.id))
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

/// Every page from `root` down, `root` included: granted together, they let a test write anywhere below it, as a chat
/// that was sent a message from each page could.
#[cfg(test)]
pub fn pages_below(db: &Db, root: &Uid) -> HashSet<Uid> {
  let mut pages = HashSet::new();
  let mut pending = vec![root.clone()];
  while let Some(id) = pending.pop() {
    if db.item.get(&id).is_ok_and(|item| item.item_type == ItemType::Page) {
      pages.insert(id.clone());
    }
    pending.extend(db.item.get_children(&id).unwrap_or_default().into_iter().map(|child| child.id.clone()));
    pending.extend(db.item.get_attachments(&id).unwrap_or_default().into_iter().map(|child| child.id.clone()));
  }
  pages
}

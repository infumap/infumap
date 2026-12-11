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

//! Answers for tests: given as a run gives them, and read back as text.

use infusdk::item::work::{WorkAnswer, WorkAnswerType};
use infusdk::item::{Item, ItemType};
use infusdk::util::uid::Uid;
use serde_json::{Value, json};

use super::answer::{ReadAnswer, build_answer, read_answer};
use super::work_answer;
use crate::storage::db::Db;

/// Gives a work item an answer, as the `answer` tool's `arguments` for `answer_type`. Returns the answer's id.
pub async fn give_answer(db: &mut Db, work_item_id: &Uid, answer_type: WorkAnswerType, arguments: Value) -> Uid {
  let answer = WorkAnswer { answer_type, ..WorkAnswer::default() };
  let Ok(ReadAnswer::Answer(spec)) = read_answer(&answer, &arguments) else { panic!("not an answer: {arguments}") };
  let work_item = db.item.get(work_item_id).unwrap().clone();
  let items = build_answer(spec, &work_item.owner_id, &work_item, None).unwrap();
  let id = items[0].id.clone();
  for item in items {
    db.item.add(item).await.unwrap();
  }
  id
}

/// A note answer.
pub async fn give_note(db: &mut Db, work_item_id: &Uid, text: &str) -> Uid {
  give_answer(db, work_item_id, WorkAnswerType::Note, json!({ "text": text })).await
}

/// A work item's answer as lines: a note's text; a composite's notes; a table's rows, cells joined by " | "; "rating N".
pub fn answer_text(db: &Db, work_item_id: &Uid) -> Option<String> {
  let answer = work_answer(db, db.item.get(work_item_id).ok()?)?;
  let title = |item: &Item| item.title.clone().unwrap_or_default();
  let in_order = |id: &Uid, attachments: bool| {
    let mut items = if attachments { db.item.get_attachments(id) } else { db.item.get_children(id) }.unwrap();
    items.sort_by(|a, b| a.ordering.cmp(&b.ordering));
    items
  };
  Some(match answer.item_type {
    ItemType::Note => title(answer),
    ItemType::Rating => format!("rating {}", answer.rating.unwrap_or(0)),
    ItemType::Composite => in_order(&answer.id, false).into_iter().map(title).collect::<Vec<_>>().join("\n"),
    ItemType::Table => in_order(&answer.id, false)
      .into_iter()
      .map(|row| {
        std::iter::once(title(row))
          .chain(in_order(&row.id, true).into_iter().map(title))
          .collect::<Vec<_>>()
          .join(" | ")
      })
      .collect::<Vec<_>>()
      .join("\n"),
    other => panic!("an answer can't be a {}", other.as_str()),
  })
}

// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;
use crate::ai::search_eligibility::is_in_trash;
use infusdk::item::work::WorkInput;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
  pub(super) table_id: Uid,
  pub(super) column: usize,
  pub(super) from: String,
  pub(super) to: String,
  pub(super) include_links: bool,
  // Only a second request confirming the exact preview can write.
  pub(super) confirm: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Preview {
  direct_rows: usize,
  pub(super) linked_rows: usize,
  pub(super) excluded_links: usize,
  linked_targets: Vec<String>,
  pub(super) conflicts: Vec<String>,
  pub(super) other_views: BTreeSet<String>,
  pub(super) references: BTreeSet<String>,
  pub(super) existing: usize,
  pub(super) values: Vec<Uid>,
  pub(super) token: String,
  applied: bool,
}

fn label(item: &Item) -> String {
  let title = item.title.as_deref().filter(|s| !s.is_empty()).unwrap_or("Untitled");
  format!("{} ({})", title.chars().take(80).collect::<String>(), item.id)
}

fn protected(db: &Db, item: &Item) -> bool {
  is_in_trash(db, item) || is_queries_subpage_item(item) || work_items::answer_refusal(db, item).is_some()
}

fn table_view(item: &Item) -> bool {
  item.item_type == ItemType::Table
    || (item.item_type == ItemType::Page && item.arrange_algorithm == Some(ArrangeAlgorithm::Table))
}

pub(super) fn plan(
  db: &Db,
  owner: &Uid,
  request: &Request,
  can_edit: impl Fn(&Item) -> bool,
  can_read: impl Fn(&Item) -> bool,
) -> InfuResult<(Preview, Vec<(Item, Item)>)> {
  let table = db.item.get(&request.table_id)?;
  if &table.owner_id != owner || !table_view(table) || protected(db, table) {
    return Err("Choose an editable table in your account.".into());
  }
  let mut updated = table.clone();
  let column =
    updated.table_columns.as_mut().and_then(|cols| cols.get_mut(request.column)).ok_or("Unknown field column.")?;
  if request.column == 0
    || column.name != request.from
    || request.to == request.from
    || request.to.contains(['\n', '\r'])
  {
    return Err("Choose a field column and a different name.".into());
  }
  column.name = request.to.clone();
  updated.validate_fields()?;
  let mut changes = vec![(table.clone(), updated)];
  let mut report = Preview::default();
  let mut holders = BTreeMap::new();
  let mut placements = BTreeSet::new();
  let mut linked = BTreeSet::new();
  // Use persisted direct rows only. Expanded descendants belong to another container.
  for row in db.item.get_children(&table.id)? {
    if &row.owner_id != owner {
      return Err("Unexpected row owner.".into());
    }
    if row.item_type == ItemType::Link {
      report.linked_rows += 1;
      let target = row.link_to.as_ref().and_then(|id| db.item.get(id).ok()).filter(|target| {
        &target.owner_id == owner && is_attachments_item_type(target.item_type) && !protected(db, target)
      });
      let Some(target) = target else {
        report.excluded_links += 1;
        continue;
      };
      placements.insert((row.id.clone(), target.id.clone()));
      linked.insert(target.id.clone());
      if request.include_links {
        holders.insert(target.id.clone(), target);
      }
    } else {
      report.direct_rows += 1;
      placements.insert((row.id.clone(), row.id.clone()));
      if is_attachments_item_type(row.item_type) {
        holders.insert(row.id.clone(), row);
      }
    }
  }
  for id in linked {
    let target = db.item.get(&id)?;
    if can_read(target) {
      report.linked_targets.push(label(target));
    }
  }
  let mut affected = BTreeSet::new();
  let mut sources = BTreeMap::new();
  let matches = |name: &str| name.eq_ignore_ascii_case(&request.from) || name.eq_ignore_ascii_case(&request.to);
  for (id, holder) in holders {
    if !can_edit(holder) {
      return Err("Row outside the write grant.".into());
    }
    if protected(db, holder) {
      report.conflicts.push(format!("Read-only row {}", label(holder)));
      continue;
    }
    let attachments = db.item.get_attachments(&id)?;
    let find =
      |name: &str| attachments.iter().copied().find(|a| a.field.as_ref().is_some_and(|f| f.eq_ignore_ascii_case(name)));
    let existing = find(&request.to);
    let original = find(&request.from);
    if original.into_iter().chain(existing).any(|value| !can_edit(value)) {
      return Err("Attachment outside the write grant.".into());
    }
    // Bind confirmation to the holder as well as the value. Moving the same value
    // between two direct rows can leave the counts and list of value IDs unchanged.
    sources.insert(id.clone(), (original.map(|v| &v.id), existing.map(|v| &v.id)));
    let Some(value) = original else {
      if existing.is_some() {
        report.existing += 1;
      }
      continue;
    };
    if existing.is_some_and(|other| other.id != value.id) {
      report.conflicts.push(format!("{} already has both fields.", label(holder)));
      continue;
    }
    if &value.owner_id != owner || protected(db, value) {
      report.conflicts.push(format!("Read-only value on {}", label(holder)));
      continue;
    }
    if value.field.as_ref() == Some(&request.to) {
      continue;
    }
    let mut renamed = value.clone();
    renamed.field = Some(request.to.clone());
    if let Some(reason) = work_items::recipe_change_refusal(db, Some(value), &renamed) {
      report.conflicts.push(format!("{} — {reason}", label(holder)));
      continue;
    }
    report.values.push(value.id.clone());
    if work_items::is_recipe(value) {
      report.references.insert(format!("Recipe attachment changing field — {}", label(value)));
    }
    // A table attached to an item can itself display that item via a link.
    if value.id == table.id {
      changes[0].1.field = renamed.field;
    } else {
      changes.push((value.clone(), renamed));
    }
    affected.insert(id);
  }

  // A holder can appear both in its own container and through one or more links.
  // Only report this account's views and definitions, including unloaded ones.
  let mut containers = BTreeSet::new();
  for row in db.item.user_items(owner) {
    if row.relationship_to_parent != RelationshipToParent::Child {
      continue;
    }
    if affected.contains(&row.id) || row.link_to.as_ref().is_some_and(|target| affected.contains(target)) {
      if let Some(parent) = &row.parent_id
        && can_read(row)
      {
        containers.insert(parent.clone());
      }
    }
  }
  for item in db.item.user_items(owner) {
    if item.id != table.id
      && containers.contains(&item.id)
      && table_view(item)
      && item.table_columns.iter().flatten().skip(1).any(|col| matches(&col.name))
      && can_read(item)
    {
      report.other_views.insert(label(item));
    }
    let Some(work) = &item.work else { continue };
    let references = work.inputs.iter().flatten().any(|input| match input {
      WorkInput::Field(field) | WorkInput::Cell(field) => {
        matches(field) && (work.recipe || item.parent_id.as_ref().is_some_and(|id| affected.contains(id)))
      }
      WorkInput::ChildrenField { container_id, field } => containers.contains(container_id) && matches(field),
      WorkInput::Column { table_id, index } => table_id == &table.id && *index == request.column as i64,
      _ => false,
    });
    if references && can_read(item) {
      let kind = if work.recipe { "Recipe" } else { "Work" };
      report.references.insert(format!("{kind} — {}", label(item)));
    }
  }
  db.item.validate_field_writes(changes.iter().map(|(_, item)| item))?;
  let scope =
    (&table.id, request.column, &request.from, &request.to, request.include_links, placements, sources, &report);
  report.token = format!("{:x}", Sha256::digest(serde_json::to_vec(&scope)?));
  Ok((report, changes))
}

pub(super) async fn handle(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json: &str,
  session: &Option<Session>,
) -> InfuResult<Option<String>> {
  let owner = &session.as_ref().ok_or("Sign in to rename a field.")?.user_id;
  let request: Request = serde_json::from_str(json)?;
  let mut db = db.lock().await;
  let (mut preview, mut changes) = plan(&db, owner, &request, |_| true, |_| true)?;
  if request.confirm.as_ref() != Some(&preview.token) || !preview.conflicts.is_empty() {
    return Ok(Some(serde_json::to_string(&preview)?));
  }
  let now = unix_now_secs_i64()?;
  for (_, item) in &mut changes {
    item.last_modified_date = now;
  }
  let watch = work_items::StalenessWatch::before_fields(&db, owner, changes.iter().map(|(old, _)| old));
  db.item.rename_fields(owner, &changes).await?;
  let mut deltas = HashMap::new();
  let mut follow = Vec::new();
  for (old, new) in &changes {
    follow.push(item_ops::after_item_update(&db, old, new, false, &mut deltas)?);
  }
  // Leave the initiating client subscribed to these changes too.
  flush_container_sync_changes(&mut db, owner, deltas, HashSet::new());
  watch.send_changes(&mut db);
  drop(db);
  for action in follow {
    action.queue();
  }
  preview.applied = true;
  Ok(Some(serde_json::to_string(&preview)?))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::storage::db::item_db::ItemDb;
  use crate::web::routes::command::scope::test_db::{TempDir, TestDb};
  use infusdk::item::TableFlags;
  use infusdk::item::work::WorkFields;
  use serde_json::json;

  async fn table(t: &mut TestDb, name: &str) -> Uid {
    let columns = ["Hotel", "Rating"]
      .into_iter()
      .map(|name| TableColumn { name: name.to_owned(), width_gr: 6 * GRID_SIZE, align: None })
      .collect();
    t.add(Item::new_table(
      &t.home_id.clone(),
      vec![],
      Vector { x: 0, y: 0 },
      12 * GRID_SIZE,
      8 * GRID_SIZE,
      RelationshipToParent::Child,
      name,
      TableFlags::ShowColHeader,
      columns,
      2,
      "",
    ))
    .await
  }

  async fn value(t: &mut TestDb, row: &Uid, field: &str, text: &str) -> Uid {
    let id = t.note(row, text, RelationshipToParent::Attachment).await;
    t.set_field(&id, field).await;
    id
  }

  fn heading<'a>(items: &'a ItemDb, table: &Uid) -> &'a str {
    &items.get(table).unwrap().table_columns.as_ref().unwrap()[1].name
  }

  struct Fixture {
    db: Arc<tokio::sync::Mutex<Db>>,
    table: Uid,
    session: Option<Session>,
    _dir: TempDir,
  }

  impl Fixture {
    fn new(t: TestDb, table: Uid) -> Self {
      let session = Some(Session {
        id: new_uid(),
        user_id: t.user_id,
        expires: i64::MAX,
        issued_at: 0,
        username: "test".to_owned(),
        successor_id: None,
        predecessor_id: None,
      });
      Self { db: Arc::new(tokio::sync::Mutex::new(t.db)), table, session, _dir: t.dir }
    }

    async fn rename(&self, include_links: bool, preview: Option<&Value>) -> Value {
      let mut request = json!({
        "tableId": self.table, "column": 1, "from": "Rating", "to": "Stars", "includeLinks": include_links
      });
      if let Some(preview) = preview {
        request["confirm"] = preview["token"].clone();
      }
      let result = handle(&self.db, &request.to_string(), &self.session).await.unwrap().unwrap();
      serde_json::from_str(&result).unwrap()
    }
  }

  #[tokio::test]
  async fn only_a_confirmed_rename_persists_the_heading_and_matching_values() {
    let mut t = TestDb::new().await;
    let hotels = table(&mut t, "Hotels").await;
    let first = t.note(&hotels, "Inn", RelationshipToParent::Child).await;
    let second = t.note(&hotels, "Lodge", RelationshipToParent::Child).await;
    let rating = value(&mut t, &first, "rating", "4").await;
    let other = value(&mut t, &first, "Notes", "Quiet").await;
    let existing = value(&mut t, &second, "Stars", "5").await;
    let f = Fixture::new(t, hotels);
    let preview = f.rename(false, None).await;
    assert_eq!(preview["applied"], false);
    assert_eq!(preview["values"], json!([rating]));
    assert_eq!(preview["existing"], 1);
    {
      let db = f.db.lock().await;
      assert_eq!(heading(&db.item, &f.table), "Rating");
      assert_eq!(db.item.get(&rating).unwrap().field.as_deref(), Some("rating"));
    }
    assert_eq!(f.rename(false, Some(&preview)).await["applied"], true);
    let db = f.db.lock().await;
    let mut reloaded = ItemDb::init(db.item.data_dir());
    reloaded.load_user_items(&f.session.as_ref().unwrap().user_id, false).await.unwrap();
    for items in [&db.item, &reloaded] {
      assert_eq!(heading(items, &f.table), "Stars");
      for (id, row, field, text) in
        [(&rating, &first, "Stars", "4"), (&other, &first, "Notes", "Quiet"), (&existing, &second, "Stars", "5")]
      {
        let cell = items.get(id).unwrap();
        assert_eq!(cell.parent_id.as_ref(), Some(row));
        assert_eq!(cell.field.as_deref(), Some(field));
        assert_eq!(cell.title.as_deref(), Some(text));
      }
    }
  }

  #[tokio::test]
  async fn moving_the_same_value_between_rows_invalidates_confirmation() {
    let mut t = TestDb::new().await;
    let hotels = table(&mut t, "Hotels").await;
    let first = t.note(&hotels, "Inn", RelationshipToParent::Child).await;
    let second = t.note(&hotels, "Lodge", RelationshipToParent::Child).await;
    let rating = value(&mut t, &first, "Rating", "4").await;
    let f = Fixture::new(t, hotels);
    let preview = f.rename(false, None).await;
    {
      let mut db = f.db.lock().await;
      let mut moved = db.item.get(&rating).unwrap().clone();
      moved.parent_id = Some(second);
      db.item.update(&moved).await.unwrap();
    }
    let fresh = f.rename(false, Some(&preview)).await;
    assert_eq!(fresh["values"], preview["values"]);
    assert_eq!(fresh["directRows"], preview["directRows"]);
    assert_ne!(fresh["token"], preview["token"]);
    assert_eq!(fresh["applied"], false);
    {
      let db = f.db.lock().await;
      assert_eq!(heading(&db.item, &f.table), "Rating");
      assert_eq!(db.item.get(&rating).unwrap().field.as_deref(), Some("Rating"));
    }
    assert_eq!(f.rename(false, Some(&fresh)).await["applied"], true);
  }

  #[tokio::test]
  async fn a_conflict_on_one_row_blocks_the_entire_confirmed_rename() {
    let mut t = TestDb::new().await;
    let hotels = table(&mut t, "Hotels").await;
    let first = t.note(&hotels, "Inn", RelationshipToParent::Child).await;
    let second = t.note(&hotels, "Lodge", RelationshipToParent::Child).await;
    let clean = value(&mut t, &first, "Rating", "4").await;
    let source = value(&mut t, &second, "Rating", "2").await;
    let occupied = value(&mut t, &second, "stars", "5").await;
    let f = Fixture::new(t, hotels);
    let preview = f.rename(false, None).await;
    assert_eq!(preview["values"], json!([clean]));
    let conflicts = preview["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert!(conflicts[0].as_str().unwrap().contains(&second));
    let refused = f.rename(false, Some(&preview)).await;
    assert_eq!(refused["applied"], false);
    assert_eq!(refused["token"], preview["token"]);
    assert_eq!(refused["conflicts"], preview["conflicts"]);
    let db = f.db.lock().await;
    assert_eq!(heading(&db.item, &f.table), "Rating");
    for id in [&clean, &source] {
      assert_eq!(db.item.get(id).unwrap().field.as_deref(), Some("Rating"));
    }
    assert_eq!(db.item.get(&occupied).unwrap().field.as_deref(), Some("stars"));
  }

  #[tokio::test]
  async fn including_linked_rows_requires_a_new_preview_and_changes_each_target_once() {
    let mut t = TestDb::new().await;
    let hotels = table(&mut t, "Hotels").await;
    let other = table(&mut t, "Nearby").await;
    let row = t.note(&other, "Inn", RelationshipToParent::Child).await;
    let rating = value(&mut t, &row, "Rating", "4").await;
    t.link(&hotels, &row).await;
    t.link(&hotels, &row).await;
    let f = Fixture::new(t, hotels);
    let direct = f.rename(false, None).await;
    assert_eq!(direct["linkedRows"], 2);
    assert_eq!(direct["values"], json!([]));
    let linked = f.rename(true, Some(&direct)).await;
    assert_eq!(linked["applied"], false);
    assert_eq!(linked["values"], json!([rating]));
    let views = linked["otherViews"].as_array().unwrap();
    assert_eq!(views.len(), 1);
    assert!(views[0].as_str().unwrap().contains(&other));
    assert_eq!(f.db.lock().await.item.get(&rating).unwrap().field.as_deref(), Some("Rating"));
    assert_eq!(f.rename(true, Some(&linked)).await["applied"], true);
    let db = f.db.lock().await;
    assert_eq!(heading(&db.item, &f.table), "Stars");
    assert_eq!(heading(&db.item, &other), "Rating");
    assert_eq!(db.item.get(&rating).unwrap().field.as_deref(), Some("Stars"));
  }

  #[tokio::test]
  async fn preview_identifies_affected_work_and_renaming_makes_only_its_answer_stale() {
    let mut t = TestDb::new().await;
    let hotels = table(&mut t, "Hotels").await;
    let row = t.note(&hotels, "Inn", RelationshipToParent::Child).await;
    value(&mut t, &row, "Rating", "4").await;
    value(&mut t, &row, "Notes", "Quiet").await;
    let mut readers = Vec::new();
    for (field, text) in [("Rating", "4"), ("Notes", "Quiet")] {
      let fields = WorkFields {
        instruction: Some("Summarize.".to_owned()),
        inputs: Some(vec![WorkInput::ChildrenField { container_id: hotels.clone(), field: field.to_owned() }]),
        ..Default::default()
      };
      let id = t
        .add(Item::new_work(
          &t.home_id.clone(),
          vec![],
          Vector { x: 0, y: 0 },
          6 * GRID_SIZE,
          RelationshipToParent::Child,
          fields,
        ))
        .await;
      work_items::test_answers::answer(&mut t.db, &id, text).await;
      assert!(!work_items::is_stale(&t.db, t.db.item.get(&id).unwrap()));
      readers.push(id);
    }
    let f = Fixture::new(t, hotels);
    let preview = f.rename(false, None).await;
    let references = preview["references"].as_array().unwrap();
    assert_eq!(references.len(), 1);
    assert!(references[0].as_str().unwrap().contains(&readers[0]));
    assert_eq!(f.rename(false, Some(&preview)).await["applied"], true);
    let db = f.db.lock().await;
    let affected = db.item.get(&readers[0]).unwrap();
    let unaffected = db.item.get(&readers[1]).unwrap();
    assert!(work_items::is_stale(&db, affected));
    assert!(!work_items::is_stale(&db, unaffected));
    assert_eq!(work_items::test_answers::answer_text(&db, &affected.id).as_deref(), Some("4"));
    assert_eq!(
      affected.work.as_ref().unwrap().inputs.as_ref().unwrap(),
      &[WorkInput::ChildrenField { container_id: f.table, field: "Rating".to_owned() }]
    );
  }
}

// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;
use infusdk::item::sort_order::{SortKey, SortOrder};
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
  table_id: Uid,
  column: usize,
  name: String,
  confirm: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
  values: Vec<Uid>,
  recipe_users: usize,
  token: String,
  applied: bool,
}

fn remove_heading(table: &Item, request: &Request) -> InfuResult<Item> {
  let mut updated = table.clone();
  let columns = updated.table_columns.as_mut().ok_or("Missing columns.")?;
  let visible = updated.number_of_visible_columns.ok_or("Missing visible column count.")?.max(0) as usize;
  let index = request.column;
  if index == 0 || index >= visible || columns.get(index).is_none_or(|c| c.name != request.name) {
    return Err("Choose a visible field column.".into());
  }
  columns.remove(index);
  updated.number_of_visible_columns = Some(visible as i64 - 1);

  // Match changeTableColumns in the browser. Keep sorting by the same field, falling
  // back to the row heading when the sorted field goes away.
  if let Some(order) = table.order_children_by.as_deref().and_then(SortOrder::parse)
    && order.col >= index
  {
    let key = if order.key == SortKey::Type { "type" } else { "value" };
    let col = if order.col == index || order.col >= visible { String::new() } else { format!("@{}", order.col - 1) };
    let direction = if order.descending { "DESC" } else { "ASC" };
    updated.order_children_by = Some(format!("{key}{col}[{direction}]"));
  }
  Ok(updated)
}

pub(super) async fn handle(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json: &str,
  session: &Option<Session>,
) -> InfuResult<Option<String>> {
  let owner = &session.as_ref().ok_or("Session is required to delete a column.")?.user_id;
  let request: Request = serde_json::from_str(json)?;
  let mut db = db.lock().await;
  let table = field_rename::editable_table(&db, owner, &request.table_id)?;
  let mut updated = remove_heading(table, &request)?;

  // The field belongs to the direct child. Never follow row links into another
  // container, or follow a cell link/work item to the content it displays.
  let mut values = Vec::new();
  let mut recipe_users = 0;
  for row in db.item.get_children(&table.id)? {
    if !is_attachments_item_type(row.item_type) {
      continue;
    }
    for value in db.item.get_attachments(&row.id)? {
      if !value.field.as_ref().is_some_and(|f| f.eq_ignore_ascii_case(&request.name)) {
        continue;
      }
      if &row.owner_id != owner
        || &value.owner_id != owner
        || field_rename::protected(&db, row)
        || field_rename::protected(&db, value)
        || (value.item_type == ItemType::Search
          && (!is_unpinned(value) || crate::ai::chat_transcripts::chat_is_locked(owner, &value.id)))
      {
        return Err("This column contains a protected attachment.".into());
      }
      if work_items::is_recipe(value) {
        recipe_users += work_items::instances(&db, value).len();
      }
      values.push(value);
    }
  }

  // Index iteration order can change on an unrelated edit. Confirm the actual
  // placements, so replacing or moving a value with the same count needs review.
  values.sort_unstable_by_key(|value| &value.id);
  let cells = values.iter().map(|v| (&v.parent_id, &v.id, v.last_modified_date)).collect::<Vec<_>>();
  let scope = (&table.id, request.column, &request.name, &cells, recipe_users);
  let token = format!("{:x}", Sha256::digest(serde_json::to_vec(&scope)?));
  let mut preview =
    Preview { values: values.iter().map(|v| v.id.clone()).collect(), recipe_users, token, applied: false };
  if request.confirm.as_ref() != Some(&preview.token) {
    return Ok(Some(serde_json::to_string(&preview)?));
  }

  let now = unix_now_secs_i64()?;
  updated.last_modified_date = now;
  let mut changes = vec![(table.clone(), updated)];
  let trash = &db.user.get(owner).ok_or("Missing account.")?.trash_page_id;
  let last = db.item.get_children(trash)?.into_iter().map(|v| &v.ordering).max();
  let mut ordering = last.map_or_else(new_ordering, new_ordering_after);
  for value in values {
    let mut moved = value.clone();
    moved.parent_id = Some(trash.clone());
    moved.relationship_to_parent = RelationshipToParent::Child;
    moved.field = None;
    moved.pinned_to = None;
    moved.group_id = None;
    moved.ordering = ordering;
    moved.spatial_position_gr = Some(Vector { x: 0, y: 0 });
    moved.last_modified_date = now;
    ordering = new_ordering_after(&moved.ordering);
    changes.push((value.clone(), moved));
  }

  let watch = work_items::StalenessWatch::before_fields(&db, owner, changes.iter().flat_map(|(old, new)| [old, new]));
  db.item.delete_table_column(owner, &changes).await?;
  if !preview.values.is_empty() {
    db.container_sync.record_trash_change(owner);
  }
  item_ops::finish_field_changes(db, owner, &changes, watch)?;
  preview.applied = true;
  Ok(Some(serde_json::to_string(&preview)?))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::storage::db::item_db::ItemDb;
  use infusdk::item::RelationshipToParent::{Attachment, Child};
  use infusdk::item::TableFlags;
  use infusdk::item::work::WorkFields;
  use serde_json::json;
  use tokio::sync::Mutex;

  fn columns() -> Vec<TableColumn> {
    ["Name", "Price", "Notes", "Hidden"]
      .into_iter()
      .map(|name| TableColumn { name: name.to_owned(), width_gr: 120, align: None })
      .collect()
  }

  fn session(user_id: &Uid) -> Option<Session> {
    Some(Session {
      id: new_uid(),
      user_id: user_id.clone(),
      expires: i64::MAX,
      issued_at: 0,
      username: "test".to_owned(),
      successor_id: None,
      predecessor_id: None,
    })
  }

  async fn table(t: &mut TestDb) -> Uid {
    t.add(Item::new_table(
      &t.home_id.clone(),
      vec![],
      Vector { x: 0, y: 0 },
      12 * GRID_SIZE,
      8 * GRID_SIZE,
      Child,
      "Hotels",
      TableFlags::ShowColHeader,
      columns(),
      3,
      "value@2[DESC]",
    ))
    .await
  }

  async fn delete(db: &Arc<Mutex<Db>>, user: &Uid, table: &Uid, confirm: &Value) -> Value {
    let request = json!({"tableId": table, "column": 1, "name": "Price", "confirm": confirm});
    let result = handle(db, &request.to_string(), &session(user)).await.unwrap().unwrap();
    serde_json::from_str(&result).unwrap()
  }

  #[tokio::test]
  async fn trashes_only_matching_direct_placements_and_persists_the_updated_view() {
    let mut t = TestDb::new().await;
    let table = table(&mut t).await;
    let direct = t.page(&table, "Inn").await;
    let inline = t.note(&direct, "inline", Attachment).await;
    let other = t.note(&direct, "quiet", Attachment).await;
    t.set_field(&other, "Notes").await;
    let price = t.note(&direct, "$40", Attachment).await;
    t.set_field(&price, "PRICE").await;
    let detail = t.note(&price, "receipt", Attachment).await;
    let nested = t.note(&direct, "Nested", Child).await;
    let linked = t.note(&t.home_id.clone(), "Linked", Child).await;
    t.link(&table, &linked).await;
    for row in [&nested, &linked] {
      let value = t.note(row, "$10", Attachment).await;
      t.set_field(&value, "Price").await;
    }
    let second = t.note(&table, "Lodge", Child).await;
    let link =
      t.add(Item::new_link(&second, vec![], Vector { x: 0, y: 0 }, GRID_SIZE, GRID_SIZE, Attachment, &linked)).await;
    t.set_field(&link, "Price").await;
    let third = t.note(&table, "Cabin", Child).await;
    let work = t
      .add(Item::new_work(
        &third,
        vec![],
        Vector { x: 0, y: 0 },
        GRID_SIZE,
        Attachment,
        WorkFields { instruction: Some("Find price".to_owned()), ..Default::default() },
      ))
      .await;
    t.set_field(&work, "Price").await;
    work_items::test_answers::answer(&mut t.db, &work, "$50").await;
    let revision = t.db.container_sync.trash_revision(&t.user_id);
    let db = Arc::new(Mutex::new(t.db));
    let preview = delete(&db, &t.user_id, &table, &Value::Null).await;
    assert_eq!(preview["applied"], false);
    let mut expected = [&price, &link, &work];
    expected.sort();
    assert_eq!(preview["values"], json!(expected));
    assert_eq!(db.lock().await.item.get_attachments(&direct).unwrap().len(), 3);

    assert_eq!(delete(&db, &t.user_id, &table, &preview["token"]).await["applied"], true);
    let db = db.lock().await;
    assert_ne!(revision, db.container_sync.trash_revision(&t.user_id));
    assert!(db.container_sync.version_for_container(&t.user_id, &table) > 0);
    assert!(db.container_sync.version_for_container(&t.user_id, &t.trash_id) > 0);
    assert_eq!(work_items::test_answers::answer_text(&db, &work).as_deref(), Some("$50"));
    let mut reloaded = ItemDb::init(db.item.data_dir());
    reloaded.load_user_items(&t.user_id, false).await.unwrap();
    for items in [&db.item, &reloaded] {
      let view = items.get(&table).unwrap();
      let mut remaining = columns();
      remaining.remove(1);
      assert_eq!(view.table_columns.as_ref(), Some(&remaining));
      assert_eq!(view.number_of_visible_columns, Some(2));
      assert_eq!(view.order_children_by.as_deref(), Some("value@1[DESC]"));
      assert_eq!(items.get_children(&t.trash_id).unwrap().len(), 3);
      for id in expected {
        let moved = items.get(id).unwrap();
        assert_eq!(moved.parent_id.as_ref(), Some(&t.trash_id));
        assert_eq!(moved.relationship_to_parent, Child);
        assert_eq!(moved.field, None);
      }
      assert_eq!(items.get_attachments(&direct).unwrap().len(), 2);
      assert_eq!(items.get(&inline).unwrap().parent_id.as_ref(), Some(&direct));
      assert_eq!(items.get(&other).unwrap().parent_id.as_ref(), Some(&direct));
      assert_eq!(items.get(&detail).unwrap().parent_id.as_ref(), Some(&price));
      for row in [&nested, &linked] {
        assert_eq!(items.get_attachments(row).unwrap()[0].field.as_deref(), Some("Price"));
      }
    }
  }

  #[tokio::test]
  async fn moving_a_value_to_another_row_requires_fresh_confirmation() {
    let mut t = TestDb::new().await;
    let table = table(&mut t).await;
    let first = t.note(&table, "One", Child).await;
    let second = t.note(&table, "Two", Child).await;
    let price = t.note(&first, "$5", Attachment).await;
    t.set_field(&price, "Price").await;
    let db = Arc::new(Mutex::new(t.db));
    let preview = delete(&db, &t.user_id, &table, &Value::Null).await;
    let mut moved = db.lock().await.item.get(&price).unwrap().clone();
    moved.parent_id = Some(second);
    db.lock().await.item.update(&moved).await.unwrap();
    let fresh = delete(&db, &t.user_id, &table, &preview["token"]).await;
    assert_eq!(fresh["applied"], false);
    assert_ne!(fresh["token"], preview["token"]);
    assert_eq!(db.lock().await.item.get(&table).unwrap().number_of_visible_columns, Some(3));
    assert_eq!(db.lock().await.item.get(&price).unwrap().field.as_deref(), Some("Price"));
  }

  #[tokio::test]
  async fn table_page_allows_empty_column_but_rejects_wrong_owner_heading_hidden_and_stale_column() {
    let mut t = TestDb::new().await;
    let id = t.page(&t.home_id.clone(), "Hotels").await;
    let mut page = t.db.item.get(&id).unwrap().clone();
    page.arrange_algorithm = Some(ArrangeAlgorithm::Table);
    page.table_columns = Some(columns());
    page.number_of_visible_columns = Some(3);
    page.order_children_by = Some("value@1[ASC]".to_owned());
    t.db.item.update(&page).await.unwrap();
    let db = Arc::new(Mutex::new(t.db));
    for (user, column, name) in
      [(&new_uid(), 1, "Price"), (&t.user_id, 0, "Name"), (&t.user_id, 3, "Hidden"), (&t.user_id, 1, "Notes")]
    {
      let request = json!({"tableId": id, "column": column, "name": name});
      assert!(handle(&db, &request.to_string(), &session(user)).await.is_err());
    }
    let preview = delete(&db, &t.user_id, &id, &Value::Null).await;
    assert_eq!(preview["values"], json!([]));
    assert_eq!(delete(&db, &t.user_id, &id, &preview["token"]).await["applied"], true);
    let db = db.lock().await;
    let page = db.item.get(&id).unwrap();
    assert_eq!(page.order_children_by.as_deref(), Some("value[ASC]"));
    assert_eq!(page.number_of_visible_columns, Some(2));
    assert_eq!(page.table_columns.as_ref().unwrap()[1].name, "Notes");
  }
}

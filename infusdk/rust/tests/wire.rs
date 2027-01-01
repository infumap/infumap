// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

use infusdk::{db::kv_store::JsonLogSerializable, item::Item, web::WebApiJsonSerializable};
use serde_json::Value;

#[test]
fn shared_wire_contract() {
  for line in include_str!("../../fixtures/items.jsonl").lines() {
    let row: Value = serde_json::from_str(line).unwrap();
    let mut item = Item::from_json(row["entry"].as_object().unwrap()).unwrap();
    assert_eq!(item.to_json().unwrap(), *row["entry"].as_object().unwrap());
    assert_eq!(item.to_api_json().unwrap(), *row["api"].as_object().unwrap());
    assert_eq!(item.hash(), row["hash"]);
    let mut updated = item.clone();
    updated.last_modified_date += 1;
    let update = row["update"].as_object().unwrap();
    assert_eq!(&Item::create_json_update(&item, &updated).unwrap(), update);
    item.apply_json_update(update).unwrap();
    assert_eq!(item.to_json().unwrap(), updated.to_json().unwrap());
  }
}

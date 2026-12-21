// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;
use crate::tokiort::TokioIo;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, body::Incoming};
use infusdk::item::RelationshipToParent;
use infusdk::util::geometry::{GRID_SIZE, Vector};
use std::collections::{HashMap, HashSet};
use std::io;
use tokio::net::TcpListener;
use tokio::sync::Notify;

// Exercise the actual rust-s3 requests, including conditional headers, error statuses and listing XML.
#[derive(Default)]
pub(crate) struct Bucket {
  pub(crate) objects: HashMap<String, Bytes>,
  requests: Vec<String>,
  list_prefixes: Vec<String>,
  pub(crate) reject_put: Option<u16>,
  pub(crate) reject_delete: bool,
  pub(crate) disconnect_after_put: bool,
  pause_get: Option<(Arc<Notify>, Arc<Notify>)>,
  pub(crate) pause_put: Option<(Arc<Notify>, Arc<Notify>)>,
}

impl Bucket {
  async fn serve(state: Arc<Mutex<Self>>, req: Request<Incoming>) -> io::Result<Response<Full<Bytes>>> {
    let (parts, body) = req.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    let path = parts.uri.path().strip_prefix("/bucket").unwrap().trim_start_matches('/');
    let pause = match parts.method {
      Method::GET if !path.is_empty() => state.lock().unwrap().pause_get.take(),
      Method::PUT => state.lock().unwrap().pause_put.take(),
      _ => None,
    };
    if let Some((started, resume)) = pause {
      started.notify_one();
      resume.notified().await;
    }
    let mut bucket = state.lock().unwrap();
    bucket.requests.push(format!("{} {path}", parts.method));
    let (status, body) = match parts.method {
      Method::PUT => {
        if let Some(status) = bucket.reject_put {
          (status, Bytes::new())
        } else if parts.headers.get("if-none-match").is_some_and(|v| v == "*") && bucket.objects.contains_key(path) {
          (412, Bytes::new())
        } else {
          bucket.objects.insert(path.to_owned(), bytes);
          if bucket.disconnect_after_put {
            return Err(io::Error::other("lost response"));
          }
          (200, Bytes::new())
        }
      }
      Method::GET if path.is_empty() => {
        let url = reqwest::Url::parse(&format!("http://localhost{}", parts.uri)).unwrap();
        let params: HashMap<_, _> = url.query_pairs().collect();
        let prefix = params.get("prefix").map(|p| p.as_ref()).unwrap_or("");
        bucket.list_prefixes.push(prefix.to_owned());
        let mut entries = bucket.objects.iter().filter(|(name, _)| name.starts_with(prefix)).collect::<Vec<_>>();
        entries.sort_by_key(|(name, _)| *name);
        let mut xml = String::from("<ListBucketResult><Name>bucket</Name>");
        // Exercise the continuation request, including its prefix, without creating 1000 objects.
        if !prefix.is_empty() && entries.len() > 1 && !params.contains_key("continuation-token") {
          xml.push_str("<IsTruncated>true</IsTruncated><NextContinuationToken>next</NextContinuationToken>");
          entries.truncate(1);
        } else {
          xml.push_str("<IsTruncated>false</IsTruncated>");
          if params.contains_key("continuation-token") {
            entries.remove(0);
          }
        }
        for (name, bytes) in entries {
          xml.push_str(&format!(
            "<Contents><Key>{name}</Key><LastModified>2026-01-01T00:00:00Z</LastModified><Size>{}</Size></Contents>",
            bytes.len()
          ));
        }
        xml.push_str("</ListBucketResult>");
        (200, Bytes::from(xml))
      }
      Method::GET => match bucket.objects.get(path) {
        Some(bytes) => (200, bytes.clone()),
        None => (404, Bytes::new()),
      },
      Method::DELETE if bucket.reject_delete => (403, Bytes::new()),
      Method::DELETE => {
        bucket.objects.remove(path);
        (204, Bytes::new())
      }
      _ => (405, Bytes::new()),
    };
    Ok(Response::builder().status(status).body(Full::new(body)).unwrap())
  }

  async fn start() -> (Arc<storage_s3::S3Store>, Arc<Mutex<Self>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let store = storage_s3::S3Store::for_test(listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(Self::default()));
    let server = state.clone();
    tokio::spawn(async move {
      while let Ok((socket, _)) = listener.accept().await {
        let state = server.clone();
        let service = service_fn(move |req| Self::serve(state.clone(), req));
        tokio::spawn(http1::Builder::new().serve_connection(TokioIo::new(socket), service));
      }
    });
    (store, state)
  }

  pub(crate) async fn with_local_store(data_dir: &str) -> (Arc<ObjectStore>, Arc<Mutex<Self>>) {
    let (s3, state) = Self::start().await;
    let mut store = local_for_test(data_dir);
    Arc::get_mut(&mut store).unwrap().s3_1_data_store = Some(s3);
    (store, state)
  }
}

async fn local_store() -> (ObjectStore, Item, String, impl Drop) {
  let (db, owner, _, dir) = crate::web::routes::command::test_pdf_db().await;
  let user = db.user.get(&owner).unwrap();
  let mut query =
    Item::new_query(&user.queries_page_id, vec![128], Vector { x: 0, y: 0 }, GRID_SIZE, RelationshipToParent::Child);
  query.owner_id = owner;
  let store = ObjectStore::new(
    db.item.data_dir(),
    true,
    false,
    None,
    None,
    None,
    None,
    None,
    false,
    None,
    None,
    None,
    None,
    None,
    None,
  )
  .unwrap();
  (store, query, user.object_encryption_key.clone(), dir)
}

#[tokio::test]
async fn concurrent_chat_recovery_fetches_once_and_rechecks_the_reference_before_install() {
  use crate::ai::chat_transcripts::ChatFile;

  let (mut db, owner, _, _dir) = crate::web::routes::command::test_pdf_db().await;
  let user = db.user.get(&owner).unwrap();
  let mut query =
    Item::new_query(&user.queries_page_id, vec![128], Vector { x: 0, y: 0 }, GRID_SIZE, RelationshipToParent::Child);
  query.owner_id = owner.clone();
  let id = &query.id;
  let secret = user.object_encryption_key.clone();
  db.item.add(query.clone()).await.unwrap();
  let (mut store, bucket) = Bucket::with_local_store(db.item.data_dir()).await;
  Arc::get_mut(&mut store).unwrap().read_from = vec![ObjectStoreName::S3_1];
  let snapshot = |n| format!("{{\"type\":\"header\",\"version\":7,\"queryItemId\":\"{id}\",\"createdAt\":{n}}}\n");
  for version in 1..=2 {
    let v = put_next_version(&store, &query, snapshot(version).as_bytes(), &secret).await.unwrap();
    query.object_version_id = Some(v);
  }
  db.item.advance_query_object_version(&owner, id, None, 1).await.unwrap();
  let db = tokio::sync::Mutex::new(db);
  let stale = ChatFile::open(&db, &store, &owner, id).await.unwrap();
  let (started, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
  bucket.lock().unwrap().pause_get = Some((started.clone(), resume.clone()));
  let advance = async {
    started.notified().await;
    // A database operation must be able to complete while a GET is in flight.
    assert!(db.lock().await.item.advance_query_object_version(&owner, id, Some(1), 2).await.unwrap());
    resume.notify_one();
  };
  tokio::time::timeout(std::time::Duration::from_secs(5), async {
    let (result, ()) = tokio::join!(stale.read_bytes(), advance);
    assert!(result.is_err());
    assert!(!stale.path.exists());
  })
  .await
  .unwrap();

  let current = ChatFile::open(&db, &store, &owner, id).await.unwrap();
  let (first, second) = tokio::join!(current.read_bytes(), current.read_bytes());
  for result in [first, second, current.read_bytes().await] {
    assert_eq!(result.unwrap().unwrap(), snapshot(2).as_bytes());
  }
  let requests = &bucket.lock().unwrap().requests;
  assert_eq!(
    requests.iter().filter(|s| s.starts_with("GET ")).collect::<Vec<_>>(),
    [&format!("GET {owner}_{id}_1"), &format!("GET {owner}_{id}_2")]
  );
}

#[tokio::test]
async fn original_and_versions_round_trip_and_delete_independently_on_both_stores() {
  let (mut store, mut query, secret, _dir) = local_store().await;
  let (s3, _) = Bucket::start().await;
  store.s3_1_data_store = Some(s3);
  let store = Arc::new(store);
  let (owner, id) = (&query.owner_id, &query.id);
  let original = ObjectKey::new(owner, id, None).unwrap();
  put(store.clone(), owner, id, b"original", &secret).await.unwrap();
  assert_eq!(put_next_version(&store, &query, b"first", &secret).await.unwrap(), 1);
  query.object_version_id = Some(1);
  let first = object_refs(&query).next().unwrap();
  assert_eq!(put_next_version(&store, &query, b"second", &secret).await.unwrap(), 2);
  let second = ObjectKey::new(owner, id, Some(2)).unwrap();

  assert_eq!(get(store.clone(), owner.clone(), id.clone(), &secret).await.unwrap(), b"original");
  assert_eq!(get_by_key(&store, &first, &secret).await.unwrap(), b"first");
  for (_, replica) in store.stores() {
    let listed = replica.list().await.unwrap().into_iter().collect::<HashSet<_>>();
    assert_eq!(listed, HashSet::from([original.clone(), first.clone(), second.clone()]));
    let bytes = replica.get(&original).await.unwrap();
    assert_eq!(decrypt_file_data(&secret, &bytes, &format!("{owner}_{id}")).unwrap(), b"original");
    let bytes = replica.get(&second).await.unwrap();
    assert_eq!(decrypt_file_data(&secret, &bytes, &format!("{owner}_{id}_2")).unwrap(), b"second");
    assert!(decrypt_file_data(&secret, &bytes, &first.to_string()).is_err());
  }

  delete_by_key(&store, &first).await.unwrap();
  delete(store.clone(), owner, id).await.unwrap();
  for (_, replica) in store.stores() {
    assert_eq!(replica.list().await.unwrap(), [second.clone()]);
  }
  // Fall back to the exact same version on S3 if its local copy is lost.
  store.file_store.as_ref().unwrap().delete(&second).await.unwrap();
  assert_eq!(get_by_key(&store, &second, &secret).await.unwrap(), b"second");
  delete_by_key(&store, &second).await.unwrap();
  for (_, replica) in store.stores() {
    assert!(replica.list().await.unwrap().is_empty());
  }
}

#[tokio::test]
async fn permanent_deletion_lists_only_the_target_query_and_removes_versions_unique_to_either_store() {
  let (mut store, mut query, _, _dir) = local_store().await;
  let (s3, state) = Bucket::start().await;
  store.s3_1_data_store = Some(s3.clone());
  query.object_version_id = Some(3);
  let (owner, id) = (&query.owner_id, &query.id);
  let local = store.file_store.as_ref().unwrap();
  let version = |v| ObjectKey::new(owner, id, Some(v)).unwrap();
  let original = ObjectKey::new(owner, id, None).unwrap();
  let sibling = ObjectKey::new(owner, &infusdk::util::uid::new_uid(), Some(1)).unwrap();
  let other_owner = ObjectKey::new(&infusdk::util::uid::new_uid(), id, Some(1)).unwrap();
  for (_, replica) in store.stores() {
    for key in [&original, &sibling, &version(1), &version(3)] {
      replica.put(key, b"retained").await.unwrap();
    }
  }
  local.put(&version(2), b"local only").await.unwrap();
  s3.put(&version(4), b"remote only").await.unwrap();
  s3.put(&other_owner, b"unrelated").await.unwrap();

  assert_eq!(delete_item_objects(&store, &query).await.unwrap(), 4);
  let prefix = format!("{owner}_{id}_");
  assert_eq!(state.lock().unwrap().list_prefixes, [prefix.clone(), prefix]);
  let remaining = |keys: Vec<ObjectKey>| keys.into_iter().collect::<HashSet<_>>();
  assert_eq!(remaining(local.list().await.unwrap()), HashSet::from([original.clone(), sibling.clone()]));
  assert_eq!(remaining(s3.list().await.unwrap()), HashSet::from([original, sibling, other_owner]));
}

#[tokio::test]
async fn a_malformed_remote_version_stops_permanent_deletion_before_any_copy_is_removed() {
  let (mut store, mut query, secret, _dir) = local_store().await;
  let (s3, state) = Bucket::start().await;
  store.s3_1_data_store = Some(s3);
  query.object_version_id = Some(put_next_version(&store, &query, b"first", &secret).await.unwrap());
  put_next_version(&store, &query, b"second", &secret).await.unwrap();
  let bad = format!("{}_{}_03", query.owner_id, query.id);
  state.lock().unwrap().objects.insert(bad.clone(), Bytes::new());
  assert!(delete_item_objects(&store, &query).await.unwrap_err().to_string().contains(&bad));
  assert_eq!(store.file_store.as_ref().unwrap().list().await.unwrap().len(), 2);
  assert_eq!(state.lock().unwrap().objects.len(), 3);
  state.lock().unwrap().objects.remove(&bad);
  assert_eq!(delete_item_objects(&store, &query).await.unwrap(), 2);
}

#[tokio::test]
async fn failed_history_cleanup_keeps_the_current_snapshot_and_can_be_retried() {
  let (mut store, mut query, secret, _dir) = local_store().await;
  let (s3, state) = Bucket::start().await;
  store.s3_1_data_store = Some(s3);
  for bytes in [b"old", b"new"] {
    query.object_version_id = Some(put_next_version(&store, &query, bytes, &secret).await.unwrap());
  }
  state.lock().unwrap().reject_delete = true;
  assert!(delete_item_objects(&store, &query).await.is_err());
  let current = object_refs(&query).next().unwrap();
  assert_eq!(store.file_store.as_ref().unwrap().list().await.unwrap(), [current.clone()]);
  assert!(state.lock().unwrap().objects.contains_key(&current.to_string()));
  state.lock().unwrap().reject_delete = false;
  assert_eq!(delete_item_objects(&store, &query).await.unwrap(), 2);
  assert!(state.lock().unwrap().objects.is_empty());
  assert!(store.file_store.as_ref().unwrap().list().await.unwrap().is_empty());
}

#[tokio::test]
async fn s3_listing_rejects_a_noncanonical_version() {
  let (s3, state) = Bucket::start().await;
  let invalid = format!("{}_{}_01", "a".repeat(32), "b".repeat(32));
  state.lock().unwrap().objects.insert(invalid.clone(), Bytes::new());
  assert!(s3.list().await.unwrap_err().to_string().contains(&invalid));
}

#[tokio::test]
async fn a_collision_on_either_store_advances_every_replica_and_preserves_the_occupied_key() {
  let (mut store, mut query, secret, _dir) = local_store().await;
  let (s3, state) = Bucket::start().await;
  store.s3_1_data_store = Some(s3);
  query.object_version_id = Some(7);
  let version = |v| ObjectKey::new(&query.owner_id, &query.id, Some(v)).unwrap();
  let (eight, nine, ten) = (version(8), version(9), version(10));
  let local = store.file_store.as_ref().unwrap();
  local.put(&eight, b"local original").await.unwrap();
  state.lock().unwrap().objects.insert(nine.to_string(), Bytes::from_static(b"remote original"));

  assert_eq!(put_next_version(&store, &query, b"next", &secret).await.unwrap(), 10);
  assert_eq!(local.get(&eight).await.unwrap(), b"local original");
  assert!(local.get(&nine).await.is_err());
  let bytes = local.get(&ten).await.unwrap();
  assert_eq!(decrypt_file_data(&secret, &bytes, &ten.to_string()).unwrap(), b"next");
  let bucket = state.lock().unwrap();
  assert!(!bucket.objects.contains_key(&eight.to_string()));
  assert_eq!(bucket.objects[&nine.to_string()].as_ref(), b"remote original");
  assert_eq!(bucket.objects[&ten.to_string()].as_ref(), bytes);
  assert_eq!(
    bucket.requests,
    [format!("PUT {eight}"), format!("DELETE {eight}"), format!("PUT {nine}"), format!("PUT {ten}")]
  );
}

#[tokio::test]
async fn an_unconfirmed_write_is_neither_rolled_back_nor_retried_as_a_collision() {
  let (mut store, query, secret, _dir) = local_store().await;
  let (s3, state) = Bucket::start().await;
  store.s3_1_data_store = Some(s3);
  state.lock().unwrap().disconnect_after_put = true;
  let key = ObjectKey::new(&query.owner_id, &query.id, Some(1)).unwrap();
  assert!(put_next_version(&store, &query, b"saved remotely", &secret).await.is_err());
  assert!(store.file_store.as_ref().unwrap().get(&key).await.is_err());
  let bucket = state.lock().unwrap();
  assert_eq!(bucket.requests, [format!("PUT {key}")]);
  assert!(bucket.objects.contains_key(&key.to_string()));
}

#[tokio::test]
async fn a_store_error_takes_precedence_over_a_collision() {
  let (mut store, query, secret, _dir) = local_store().await;
  let (s3, state) = Bucket::start().await;
  store.s3_1_data_store = Some(s3);
  let key = ObjectKey::new(&query.owner_id, &query.id, Some(1)).unwrap();
  let local = store.file_store.as_ref().unwrap();
  local.put(&key, b"existing").await.unwrap();
  for status in [403, 409, 501] {
    state.lock().unwrap().reject_put = Some(status);
    let error = put_next_version(&store, &query, b"data", &secret).await.unwrap_err();
    assert!(error.to_string().contains(&status.to_string()));
    assert_eq!(local.get(&key).await.unwrap(), b"existing");
  }
  assert_eq!(state.lock().unwrap().requests, vec![format!("PUT {key}"); 3]);
}

#[tokio::test]
async fn bare_ids_cannot_address_versions_and_the_counter_never_wraps() {
  let (store, mut query, secret, _dir) = local_store().await;
  let store = Arc::new(store);
  query.object_version_id = Some(u32::MAX - 1);
  let max = put_next_version(&store, &query, b"last", &secret).await.unwrap();
  assert_eq!(max, u32::MAX);
  let bad = format!("{}_{max}", query.id);
  assert!(put(store.clone(), &query.owner_id, &bad, b"overwrite", &secret).await.is_err());
  assert!(get(store.clone(), query.owner_id.clone(), bad.clone(), &secret).await.is_err());
  assert!(delete(store.clone(), &query.owner_id, &bad).await.is_err());
  assert!(put_next_version(&store, &query, b"collision", &secret).await.is_err());
  query.object_version_id = Some(max);
  let key = object_refs(&query).next().unwrap();
  assert_eq!(get_by_key(&store, &key, &secret).await.unwrap(), b"last");
  assert!(put_next_version(&store, &query, b"overflow", &secret).await.is_err());
  query.object_version_id = None;
  query.item_type = ItemType::File;
  assert!(put_next_version(&store, &query, b"file", &secret).await.is_err());
}

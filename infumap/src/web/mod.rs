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

mod dist_handlers;
mod prometheus;
mod serve;
mod static_assets;

pub mod cookie;
pub mod routes;
pub mod session;

use ::prometheus::IntCounter;
use byteorder::{BigEndian, ReadBytesExt};
use clap::{Arg, ArgMatches, Command};
use config::Config;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use infusdk::util::infu::InfuResult;
use log::{debug, error, info, warn};
use once_cell::sync::Lazy;
use std::io::Cursor;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, OwnedMutexGuard, watch};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::{task, time};

use crate::ai::document_pipeline::init_document_fragment_pipeline_loop;
use crate::ai::fragment_indexing::init_fragment_indexing_loop;
use crate::ai::image_pipeline::init_image_background_pipeline_loop;
use crate::ai::text_extraction::init_text_extraction_processing_loop;
use crate::ai::title_indexing::init_item_title_indexing_loop;
use crate::config::*;
use crate::setup::{init_fs_maybe_and_get_config, startup_compact_min_savings_bytes};
use crate::storage::backup::{self as storage_backup, BackupStore};
use crate::storage::cache::favicon::FaviconCache;
use crate::storage::cache::{self as storage_cache, ImageCache};
use crate::storage::db::Db;
use crate::storage::db::users_extra::BackupStatus;
use crate::storage::maintenance::compaction::compact_account_logs;
use crate::storage::maintenance::{
  discover_account_ids, inspect_pending_users, inspect_startup_logs, migrate_account_logs, migrate_pending_users,
};
use crate::storage::object::{self as storage_object, ObjectStore};
use crate::tokiort::TokioIo;
use crate::util::crypto::{decrypt_file_data, encrypt_file_data};
use crate::util::fs::expand_tilde;
use crate::web::routes::ensure_prompts_page;

use self::prometheus::spawn_prometheus_listener;
use self::serve::http_serve;

pub static METRIC_BACKUPS_INITIATED_TOTAL: Lazy<IntCounter> = Lazy::new(|| {
  IntCounter::new("backups_total", "Total number of times a user database backup has been initiated.")
    .expect("Could not create METRIC_BACKUPS_TOTAL")
});

pub static METRIC_BACKUPS_FAILED_TOTAL: Lazy<IntCounter> = Lazy::new(|| {
  IntCounter::new("backups_failed_total", "Total number of times a user database backup has failed.")
    .expect("Could not create METRIC_BACKUPS_FAILED_TOTAL")
});

pub static METRIC_BACKUP_CLEANUP_DELETE_REQUESTS_TOTAL: Lazy<IntCounter> = Lazy::new(|| {
  IntCounter::new("backup_cleanup_delete_requests_total", "Total number of outdated backup file delete requests made.")
    .expect("Could not create METRIC_BACKUP_CLEANUP_DELETE_REQUESTS_TOTAL")
});

pub static METRIC_BACKUP_CLEANUP_DELETE_FAILURES_TOTAL: Lazy<IntCounter> = Lazy::new(|| {
  IntCounter::new(
    "backup_cleanup_delete_failures_total",
    "Total number of outdated backup file delete requests that failed.",
  )
  .expect("Could not create METRIC_BACKUP_CLEANUP_DELETE_FAILURES_TOTAL")
});

pub fn make_clap_subcommand() -> Command {
  Command::new("web").about("Starts the Infumap web server.").arg(
    Arg::new("settings_path")
      .short('s')
      .long("settings")
      .help(concat!(
        "Path to a toml settings configuration file, or a directory containing settings.toml. ",
        "If not specified and the env_only config is not defined ",
        "via env vars, ~/.infumap/settings.toml will be used. If it does not exist, it will created with default ",
        "values. On-disk data directories will also be created in ~/.infumap."
      ))
      .num_args(1)
      .required(false),
  )
}

pub async fn execute(arg_matches: &ArgMatches) -> InfuResult<()> {
  let config = init_fs_maybe_and_get_config(arg_matches.get_one::<String>("settings_path")).await?;
  start_server(config).await
}

pub async fn start_server(config: Config) -> InfuResult<()> {
  start_server_with_options(config, false).await
}

pub async fn start_server_with_options(config: Config, skip_backup_validation: bool) -> InfuResult<()> {
  start_server_controlled(config, skip_backup_validation, None).await
}

/// Kept alive until after the runtime is dropped: holding the database lock prevents
/// background workers from starting another database write during runtime shutdown.
pub struct ServerControl {
  shutdown: watch::Receiver<bool>,
  on_ready: Option<Box<dyn FnOnce(SocketAddr) -> InfuResult<()> + Send>>,
  quiesced_db: Option<OwnedMutexGuard<Db>>,
}

impl ServerControl {
  pub fn new(
    shutdown: watch::Receiver<bool>,
    on_ready: impl FnOnce(SocketAddr) -> InfuResult<()> + Send + 'static,
  ) -> Self {
    Self { shutdown, on_ready: Some(Box::new(on_ready)), quiesced_db: None }
  }
}

fn server_address(config: &Config) -> InfuResult<SocketAddr> {
  let address = format!(
    "{}:{}",
    config.get_string(CONFIG_ADDRESS).map_err(|e| e.to_string())?,
    config.get_int(CONFIG_PORT).map_err(|e| e.to_string())?
  );
  address.parse().map_err(|error| format!("Invalid socket address: {} ({})", address, error).into())
}

pub async fn start_server_controlled(
  config: Config,
  skip_backup_validation: bool,
  mut control: Option<&mut ServerControl>,
) -> InfuResult<()> {
  // Reserve the managed server's port before maintenance touches any data. An
  // existing listener must cause startup to fail before migration or compaction.
  let managed_listener =
    if control.is_some() { Some(TcpListener::bind(server_address(&config)?).await?) } else { None };
  Lazy::force(&crate::ai::inference::LLM_LOG_ENABLED);
  let data_dir = config.get_string(CONFIG_DATA_DIR).map_err(|e| e.to_string())?;
  let compact_min_savings = startup_compact_min_savings_bytes(&config)?;
  let backup_store = if config.get_bool(CONFIG_ENABLE_S3_BACKUP).map_err(|e| e.to_string())? {
    let s3_region = config.get_string(CONFIG_S3_BACKUP_REGION).ok();
    let s3_endpoint = config.get_string(CONFIG_S3_BACKUP_ENDPOINT).ok();
    let s3_bucket = config.get_string(CONFIG_S3_BACKUP_BUCKET).map_err(|e| e.to_string())?;
    let s3_key = config.get_string(CONFIG_S3_BACKUP_KEY).map_err(|e| e.to_string())?;
    let s3_secret = config.get_string(CONFIG_S3_BACKUP_SECRET).map_err(|e| e.to_string())?;
    Some(
      storage_backup::new(s3_region.as_ref(), s3_endpoint.as_ref(), &s3_bucket, &s3_key, &s3_secret)
        .map_err(|e| format!("Failed to initialize backup store: {}", e))?,
    )
  } else {
    None
  };

  let discovery_data_dir = data_dir.clone();
  let maintenance_started = Instant::now();
  info!(
    "Starting startup maintenance in '{}': automatic migration and compaction; minimum savings {} bytes; S3 snapshots {}.",
    data_dir,
    compact_min_savings,
    if backup_store.is_some() { "required for account changes" } else { "disabled" }
  );
  let account_ids = spawn_blocking(move || discover_account_ids(&discovery_data_dir))
    .await
    .map_err(|e| format!("Failed to discover account directories: {}", e))??;
  info!("Discovered {} accounts for startup recovery and maintenance.", account_ids.len());
  // Recovery must precede inspection/migration: old or damaged local logs must not block restoring a newer backup.
  // Skipping tracking reconciliation still leaves the backup store available for maintenance snapshots.
  if !skip_backup_validation {
    if let Some(backup_store) = &backup_store {
      info!("Validating local backup tracking against S3...");
      validate_backup_tracking(&data_dir, &account_ids, backup_store.clone(), &config).await?;
      info!("Backup tracking validation completed successfully.");
    }
  } else {
    info!(
      "Regular backup tracking validation skipped; required maintenance snapshots remain enabled when S3 backup is configured."
    );
  }

  // KVStore::init creates missing logs; inspect first so incomplete accounts are reported, not changed.
  let inspect_data_dir = data_dir.clone();
  let (account_logs, pending_users) = spawn_blocking(move || -> InfuResult<_> {
    let accounts = inspect_startup_logs(&inspect_data_dir, &account_ids)?;
    let pending_users = inspect_pending_users(&inspect_data_dir)?;
    Ok((accounts, pending_users))
  })
  .await
  .map_err(|e| format!("Failed to inspect startup logs: {}", e))??;
  let migration_accounts = account_logs
    .iter()
    .filter(|account| {
      account.user_descriptor.version != account.user_descriptor.kind.current_version()
        || account.item_descriptor.version != account.item_descriptor.kind.current_version()
    })
    .count();
  info!(
    "Startup log inspection complete: {} of {} accounts need migration; pending-user log {}.",
    migration_accounts,
    account_logs.len(),
    pending_users.map(|descriptor| format!("v{}", descriptor.version)).unwrap_or_else(|| "absent".to_owned())
  );
  for account in &account_logs {
    debug!(
      "Account '{}' logs: '{}' (v{}), '{}' (v{}).",
      account.user_id,
      account.user_log.display(),
      account.user_descriptor.version,
      account.item_log.display(),
      account.item_descriptor.version,
    );
  }
  migrate_pending_users(&data_dir, pending_users).await?;
  let maintenance_backup_key = backup_store
    .as_ref()
    .map(|_| config.get_string(CONFIG_BACKUP_ENCRYPTION_KEY))
    .transpose()
    .map_err(|e| e.to_string())?;
  for account in &account_logs {
    migrate_account_logs(account, backup_store.as_ref().zip(maintenance_backup_key.as_deref())).await?;
  }
  info!("Required startup migrations complete; checking {} accounts for compaction.", account_logs.len());
  for (index, account) in account_logs.iter().enumerate() {
    info!("Checking startup compaction for account '{}' ({}/{}).", account.user_id, index + 1, account_logs.len());
    if let Err(e) =
      compact_account_logs(account, compact_min_savings, backup_store.as_ref().zip(maintenance_backup_key.as_deref()))
        .await
    {
      warn!("Skipping optional startup compaction for account '{}'; active logs are unchanged: {}", account.user_id, e);
    }
  }
  info!(
    "Startup maintenance operations finished; elapsed {:?}. Loading final active logs.",
    maintenance_started.elapsed()
  );
  let db = Arc::new(tokio::sync::Mutex::new(match Db::new(&data_dir).await {
    Ok(db) => db,
    Err(e) => {
      return Err(format!("Failed to initialize database: {}", e).into());
    }
  }));

  let enable_local_object_storage = config.get_bool(CONFIG_ENABLE_LOCAL_OBJECT_STORAGE).map_err(|e| e.to_string())?;
  let enable_s3_1_object_storage = config.get_bool(CONFIG_ENABLE_S3_1_OBJECT_STORAGE).map_err(|e| e.to_string())?;
  let s3_1_region = config.get_string(CONFIG_S3_1_REGION).ok();
  let s3_1_endpoint = config.get_string(CONFIG_S3_1_ENDPOINT).ok();
  let s3_1_bucket = config.get_string(CONFIG_S3_1_BUCKET).ok();
  let s3_1_key = config.get_string(CONFIG_S3_1_KEY).ok();
  let s3_1_secret = config.get_string(CONFIG_S3_1_SECRET).ok();
  let enable_s3_2_object_storage = config.get_bool(CONFIG_ENABLE_S3_2_OBJECT_STORAGE).map_err(|e| e.to_string())?;
  let s3_2_region = config.get_string(CONFIG_S3_2_REGION).ok();
  let s3_2_endpoint = config.get_string(CONFIG_S3_2_ENDPOINT).ok();
  let s3_2_bucket = config.get_string(CONFIG_S3_2_BUCKET).ok();
  let s3_2_key = config.get_string(CONFIG_S3_2_KEY).ok();
  let s3_2_secret = config.get_string(CONFIG_S3_2_SECRET).ok();
  let object_storage_read_from = config.get_string(CONFIG_OBJECT_STORAGE_READ_FROM).ok();
  let object_store = match storage_object::new(
    &data_dir,
    enable_local_object_storage,
    enable_s3_1_object_storage,
    s3_1_region,
    s3_1_endpoint,
    s3_1_bucket,
    s3_1_key,
    s3_1_secret,
    enable_s3_2_object_storage,
    s3_2_region,
    s3_2_endpoint,
    s3_2_bucket,
    s3_2_key,
    s3_2_secret,
    object_storage_read_from,
  ) {
    Ok(object_store) => object_store,
    Err(e) => {
      return Err(format!("Failed to initialize object store: {}", e).into());
    }
  };

  let cache_dir = config.get_string(CONFIG_CACHE_DIR).map_err(|e| e.to_string())?;
  let cache_max_mb = usize::try_from(config.get_int(CONFIG_CACHE_MAX_MB).map_err(|e| e.to_string())?)?;
  let image_cache = match storage_cache::new(&cache_dir, cache_max_mb).await {
    Ok(image_cache) => image_cache,
    Err(e) => {
      return Err(format!("Failed to initialize cache: {}", e).into());
    }
  };
  let favicon_cache = match storage_cache::favicon::new(&cache_dir, cache_max_mb).await {
    Ok(favicon_cache) => favicon_cache,
    Err(e) => {
      return Err(format!("Failed to initialize favicon cache: {}", e).into());
    }
  };

  let addr = server_address(&config)?;

  let config = Arc::new(config);

  {
    info!("Loading all items for all users...");
    let mut db = db.lock().await;
    let all_user_ids: Vec<String> = db.user.all_user_ids().iter().map(|v| v.clone()).collect();
    for user_id in &all_user_ids {
      db.item.load_user_items(user_id, false).await?;
      let loaded_epoch = db.item.loaded_log_epoch_for_user(user_id);
      let loaded_versions = db.item.loaded_container_versions_for_user(user_id);
      info!(
        "Initializing container sync for account '{}': epoch {}, {} recorded container versions.",
        user_id,
        loaded_epoch,
        loaded_versions.len()
      );
      db.container_sync.initialize_user_versions(user_id, loaded_epoch, loaded_versions);
    }
    // Finish loading every account before startup edits append to any item log.
    for user_id in all_user_ids {
      if ensure_prompts_page(&mut db, &user_id).await? {
        info!("Created Skills page for user '{}'.", user_id);
      }
      // Default page creation appends directly through ItemDb without sync deltas; include those writes too.
      let loaded_epoch = db.item.loaded_log_epoch_for_user(&user_id);
      let loaded_versions = db.item.loaded_container_versions_for_user(&user_id);
      db.container_sync.initialize_user_versions(&user_id, loaded_epoch, loaded_versions);
    }
    info!("Done loading all items for all users.");
  }
  info!(
    "Final maintained databases loaded and container sync initialized; startup can proceed (maintenance/loading elapsed {:?}).",
    maintenance_started.elapsed()
  );

  crate::web::routes::command::remove_orphan_chat_transcripts(&db).await?;
  crate::web::routes::command::start_work_item_runner(config.clone(), db.clone(), object_store.clone()).await?;

  let location_enabled = crate::ai::geo::geoapify_api_key_from_config(config.as_ref())?.is_some();
  let startup_work = Arc::new(
    crate::ai::search_reconciliation::reconcile_search_at_startup(&data_dir, db.clone(), location_enabled).await?,
  );

  if config.get_bool(CONFIG_ENABLE_PROMETHEUS_METRICS).map_err(|e| e.to_string())? {
    let prometheus_addr_str = format!(
      "{}:{}",
      config.get_string(CONFIG_PROMETHEUS_ADDRESS).map_err(|e| e.to_string())?,
      config.get_int(CONFIG_PROMETHEUS_PORT).map_err(|e| e.to_string())?
    );
    let prometheus_addr: SocketAddr = match prometheus_addr_str.parse() {
      Ok(addr) => addr,
      Err(e) => {
        return Err(format!("Invalid prometheus socket address: {} ({})", prometheus_addr_str, e).into());
      }
    };
    spawn_prometheus_listener(prometheus_addr).await?;
  }

  if let Some(backup_store) = backup_store {
    init_db_backup(
      config.get_int(CONFIG_BACKUP_PERIOD_MINUTES).map_err(|e| e.to_string())? as u32,
      config.get_int(CONFIG_BACKUP_RETENTION_PERIOD_DAYS).map_err(|e| e.to_string())? as u32,
      config.get_bool(CONFIG_DISABLE_BACKUP_CLEANUP).map_err(|e| e.to_string())?,
      config.get_string(CONFIG_BACKUP_ENCRYPTION_KEY).map_err(|e| e.to_string())?,
      data_dir.clone(),
      db.clone(),
      backup_store,
    );
  }

  init_item_title_indexing_loop(data_dir.clone(), db.clone())?;
  init_fragment_indexing_loop(config.as_ref(), db.clone())?;
  init_document_fragment_pipeline_loop(config.as_ref(), db.clone(), object_store.clone(), startup_work.clone())?;
  init_text_extraction_processing_loop(config.as_ref(), db.clone(), object_store.clone(), startup_work.clone())?;
  crate::ai::text_extraction::reconstruction::init(config.as_ref(), db.clone(), object_store.clone()).await?;
  init_image_background_pipeline_loop(config.clone(), db.clone(), object_store.clone(), startup_work)?;
  crate::ai::search_processing_activity::spawn_progress_logger(db.clone());

  let result = listen(
    addr,
    db.clone(),
    object_store.clone(),
    image_cache.clone(),
    favicon_cache.clone(),
    config.clone(),
    managed_listener,
    control.as_deref_mut(),
  )
  .await;
  if let Some(control) = control {
    // Requests have drained. Let any database write already held by a worker
    // finish, then keep new writes blocked until the caller drops the runtime.
    control.quiesced_db = Some(db.lock_owned().await);
    info!("Web server stopped.");
  }
  result
}

fn init_db_backup(
  backup_period_minutes: u32,
  backup_retention_period_days: u32,
  disable_backup_cleanup: bool,
  encryption_key: String,
  data_dir: String,
  db: Arc<Mutex<Db>>,
  backup_store: Arc<BackupStore>,
) {
  // *** BACKUP ***
  let backup_store_ref = backup_store.clone();

  let _forever = task::spawn(async move {
    loop {
      time::sleep(Duration::from_secs((backup_period_minutes * 60) as u64)).await;

      let dirty_user_ids = {
        let mut db = db.lock().await;
        db.all_dirty_user_ids()
      };
      debug!("Backing up database logs for {} users.", dirty_user_ids.len());

      for user_id in dirty_user_ids {
        METRIC_BACKUPS_INITIATED_TOTAL.inc();

        async fn update_backup_status(db: Arc<Mutex<Db>>, user_id: &String, status: BackupStatus, detail: &str) {
          match db.lock().await.user_extra.update_backup_status(user_id, status).await {
            Ok(_) => {}
            Err(e) => {
              error!("Failed to update backup status for user '{}': {} ({})", user_id, e, detail);
            }
          }
        }

        debug!("Getting raw logs for user '{}'", &user_id);
        let raw_backup_bytes = match db.lock().await.create_user_backup_raw(&user_id).await {
          Ok(bytes) => bytes,
          Err(e) => {
            error!("Failed to create database log backup for user '{}': {}", user_id, e);
            update_backup_status(db.clone(), &user_id, BackupStatus::Failed, "1").await;
            METRIC_BACKUPS_FAILED_TOTAL.inc();
            continue;
          }
        };

        // This is very CPU intensive, so spawn a blocking task to avoid the potential for
        // HTTP requests to get backed up (which they do otherwise).
        debug!("Compressing backup data for user '{}' .", user_id);
        let compress_result =
          spawn_blocking(move || storage_backup::compress_backup(&raw_backup_bytes).map_err(|e| e.to_string())).await;
        let compress_result = match compress_result {
          Ok(r) => r,
          Err(e) => {
            error!("Failed to compress backup database logs for user '{}': {}", user_id, e);
            update_backup_status(db.clone(), &user_id, BackupStatus::Failed, "2").await;
            METRIC_BACKUPS_FAILED_TOTAL.inc();
            continue;
          }
        };
        let compressed = match compress_result {
          Ok(bytes) => bytes,
          Err(e) => {
            error!("Failed to compress backup database logs for user '{}': {}", user_id, e);
            update_backup_status(db.clone(), &user_id, BackupStatus::Failed, "3").await;
            METRIC_BACKUPS_FAILED_TOTAL.inc();
            continue;
          }
        };

        let timestamp = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
          Ok(duration) => duration.as_secs(),
          Err(e) => {
            error!("Failed to create backup timestamp for user '{}': {}", user_id, e);
            update_backup_status(db.clone(), &user_id, BackupStatus::Failed, "4").await;
            METRIC_BACKUPS_FAILED_TOTAL.inc();
            continue;
          }
        };
        let backup_filename = storage_backup::format_backup_filename(&user_id, timestamp);

        // Bind ciphertext to the exact backup object name to prevent replay/rename attacks.
        debug!("Encrypting backup data for user '{}' with backup filename '{}'.", user_id, backup_filename);
        let encrypted = match encrypt_file_data(&encryption_key, &compressed, backup_filename.as_str()) {
          Ok(bytes) => bytes,
          Err(e) => {
            error!("Failed to encrypt database logs for user '{}': {}", user_id, e);
            update_backup_status(db.clone(), &user_id, BackupStatus::Failed, "5").await;
            METRIC_BACKUPS_FAILED_TOTAL.inc();
            continue;
          }
        };

        info!("Finished creating database log backup for user '{}' with size {} bytes.", user_id, encrypted.len());

        let put_result = storage_backup::put(backup_store_ref.clone(), &backup_filename, encrypted).await;
        match put_result {
          Ok(_) => {
            info!("Backed up database logs for user '{}' to '{}'.", user_id, backup_filename);

            match crate::util::fs::write_last_backup_filename(&data_dir, &user_id, &backup_filename).await {
              Ok(_) => {
                info!("Updated last backup tracking file for user '{}'.", user_id);
              }
              Err(e) => {
                error!("Failed to update last backup tracking file for user '{}': {}", user_id, e);
              }
            }

            update_backup_status(db.clone(), &user_id, BackupStatus::Succeeded, "6").await;
          }
          Err(e) => {
            error!("Database log backup failed for user '{}': {}", user_id, e);
            update_backup_status(db.clone(), &user_id, BackupStatus::Failed, "7").await;
            METRIC_BACKUPS_FAILED_TOTAL.inc();
          }
        }
      }
    }
  });

  // *** CLEANUP ***
  let backup_store_ref = backup_store.clone();
  let _forever = task::spawn(async move {
    const CLEANUP_PERIOD: u32 = 10; // run cleanup logic every 10 backup cycles.
    let backup_retention_period_s = (backup_retention_period_days * 24 * 60 * 60) as u64;
    loop {
      time::sleep(Duration::from_secs((backup_period_minutes * 60 * CLEANUP_PERIOD) as u64)).await;

      if disable_backup_cleanup {
        info!("Backup cleanup is disabled, skipping cleanup cycle.");
        continue;
      }

      info!("Cleaning up unneeded db backups.");

      let backups = match storage_backup::list(backup_store_ref.clone()).await {
        Ok(r) => r,
        Err(e) => {
          error!("Could not list db backups: {}", e);
          continue;
        }
      };

      for (user_id, timestamps) in backups.iter() {
        // At least one timestamp per user is always returned. Always keep first backup.
        let mut last_kept = *timestamps.first().unwrap();
        for i in 1..timestamps.len() - 1 {
          // Do not consider (always keep) last backup.
          let timestamp = timestamps[i];
          if timestamp - last_kept < backup_retention_period_s {
            METRIC_BACKUP_CLEANUP_DELETE_REQUESTS_TOTAL.inc();
            match storage_backup::delete(backup_store_ref.clone(), user_id, timestamp).await {
              Ok(_) => {
                info!("Deleted db backup for user '{}' at timestamp {}.", user_id, timestamp);
              }
              Err(e) => {
                error!("Failed to delete db backup for user '{}' at timestamp {}: {}", user_id, timestamp, e);
                METRIC_BACKUP_CLEANUP_DELETE_FAILURES_TOTAL.inc();
              }
            };
          } else {
            last_kept = timestamp;
          }
        }
      }

      info!("Done cleaning up database log backups.");
    }
  });
}

fn extract_timestamp_from_backup_filename(filename: &str) -> Option<u64> {
  let parts: Vec<&str> = filename.split('_').collect();
  if parts.len() == 2 { parts[1].parse::<u64>().ok() } else { None }
}

async fn find_next_backup_number(data_dir: &str, user_id: &str, base_filename: &str) -> InfuResult<u32> {
  let mut user_dir = expand_tilde(data_dir).ok_or("Could not interpret path.")?;
  user_dir.push(format!("user_{}", user_id));

  let mut n = 1u32;
  loop {
    let backup_filename = format!("{}.bk.{}", base_filename, n);
    let mut backup_path = user_dir.clone();
    backup_path.push(&backup_filename);

    if !backup_path.exists() {
      return Ok(n);
    }
    n += 1;
  }
}

async fn process_and_restore_backup(
  backup_bytes: &[u8],
  data_dir: &str,
  user_id: &str,
  encryption_key: &str,
  backup_filename: &str,
) -> InfuResult<()> {
  let unencrypted = decrypt_file_data(encryption_key, backup_bytes, backup_filename)?;

  let (compression_type, compressed_data) = if unencrypted.len() > 4 && &unencrypted[0..4] == b"IMZ1" {
    (1u8, &unencrypted[4..])
  } else if unencrypted.len() > 4 && &unencrypted[0..4] == b"IMB0" {
    (0u8, &unencrypted[4..])
  } else {
    (0u8, &unencrypted[..])
  };

  let mut uncompressed = vec![];
  match compression_type {
    1 => {
      let mut zstd_decoder = zstd::stream::Decoder::new(compressed_data)?;
      std::io::copy(&mut zstd_decoder, &mut uncompressed)?;
    }
    _ => {
      let mut u_cursor = std::io::Cursor::new(compressed_data);
      brotli::BrotliDecompress(&mut u_cursor, &mut uncompressed)
        .map_err(|e| format!("Failed to decompress backup data for user {}: {}", user_id, e))?;
    }
  }

  let mut rdr = Cursor::new(&mut uncompressed[0..8]);
  let isize = rdr.read_u64::<BigEndian>()? as usize;
  let mut rdr = Cursor::new(&mut uncompressed[(8 + isize)..(16 + isize)]);
  let usize = rdr.read_u64::<BigEndian>()? as usize;

  let mut user_dir = expand_tilde(data_dir).ok_or("Could not interpret path.")?;
  user_dir.push(format!("user_{}", user_id));

  let items_path = user_dir.join("items.json");
  let user_path = user_dir.join("user.json");

  if items_path.exists() {
    let backup_num = find_next_backup_number(data_dir, user_id, "items.json").await?;
    let backup_items_path = user_dir.join(format!("items.json.bk.{}", backup_num));
    fs::rename(&items_path, &backup_items_path).await?;
    info!("Renamed existing items.json to items.json.bk.{} for user '{}'", backup_num, user_id);
  }

  if user_path.exists() {
    let backup_num = find_next_backup_number(data_dir, user_id, "user.json").await?;
    let backup_user_path = user_dir.join(format!("user.json.bk.{}", backup_num));
    fs::rename(&user_path, &backup_user_path).await?;
    info!("Renamed existing user.json to user.json.bk.{} for user '{}'", backup_num, user_id);
  }

  let mut file = fs::File::create(&items_path).await?;
  file.write_all(&uncompressed[8..(8 + isize)]).await?;
  file.flush().await?;
  info!("Restored items.json from S3 backup for user '{}'", user_id);

  let mut file = fs::File::create(&user_path).await?;
  file.write_all(&uncompressed[(16 + isize)..(16 + isize + usize)]).await?;
  file.flush().await?;
  info!("Restored user.json from S3 backup for user '{}'", user_id);

  Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn cli_and_startup_restore_select_the_backed_up_version_even_when_a_newer_object_exists() {
  use infusdk::item::{Item, RelationshipToParent};
  use infusdk::util::geometry::{GRID_SIZE, Vector};
  use std::path::Path;

  let (mut db, owner, _, _dir) = routes::command::test_pdf_db().await;
  let user = db.user.get(&owner).unwrap();
  let secret = user.object_encryption_key.clone();
  let mut query =
    Item::new_query(&user.queries_page_id, vec![128], Vector { x: 0, y: 0 }, GRID_SIZE, RelationshipToParent::Child);
  query.owner_id = owner.clone();
  let id = query.id.clone();
  db.item.add(query).await.unwrap();
  let data_dir = db.item.data_dir().to_owned();
  let store = storage_object::new(
    &data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None,
  )
  .unwrap();
  let backup_key = crate::util::crypto::generate_key();
  let name = format!("{owner}_123");
  let mut archive = vec![];
  for (previous, contents) in [(None, "first"), (Some(1), "second")] {
    let query = db.item.get(&id).unwrap();
    let version = storage_object::put_next_version(&store, query, contents.as_bytes(), &secret).await.unwrap();
    assert!(db.item.advance_query_object_version(&owner, &id, previous, version).await.unwrap());
    if version == 1 {
      let raw = db.create_user_backup_raw(&owner).await.unwrap();
      archive = encrypt_file_data(&backup_key, &storage_backup::compress_backup(&raw).unwrap(), &name).unwrap();
    }
  }
  let newer = storage_object::object_refs(db.item.get(&id).unwrap()).next().unwrap();

  for mode in ["cli", "startup"] {
    let root = Path::new(&data_dir).join(mode);
    let account = root.join(format!("user_{owner}"));
    fs::create_dir_all(&account).await.unwrap();
    let root = root.to_str().unwrap();
    if mode == "startup" {
      process_and_restore_backup(&archive, root, &owner, &backup_key, &name).await.unwrap();
    } else {
      crate::cli::restore::process_backup(
        &archive,
        account.join("items.json").to_str().unwrap(),
        account.join("user.json").to_str().unwrap(),
        &backup_key,
        &owner,
        &name,
      )
      .await
      .unwrap();
    }
    let mut restored = Db::new(root).await.unwrap();
    restored.item.load_user_items(&owner, false).await.unwrap();
    let key = storage_object::object_refs(restored.item.get(&id).unwrap()).next().unwrap();
    let secret = &restored.user.get(&owner).unwrap().object_encryption_key;
    assert_eq!(key.version_id(), Some(1));
    assert_eq!(storage_object::get_by_key(&store, &key, secret).await.unwrap(), b"first");
    assert_eq!(storage_object::get_by_key(&store, &newer, secret).await.unwrap(), b"second");
  }
}

async fn validate_backup_tracking(
  data_dir: &str,
  account_ids: &[String],
  backup_store: Arc<BackupStore>,
  config: &Config,
) -> InfuResult<()> {
  use crate::storage::backup::get_latest_backup_filename_for_user;
  use crate::util::fs::read_last_backup_filename;

  for user_id in account_ids {
    let local_last_backup = read_last_backup_filename(data_dir, user_id).await?;
    let s3_latest_backup = get_latest_backup_filename_for_user(backup_store.clone(), user_id).await?;

    match (local_last_backup, s3_latest_backup) {
      (Some(local), Some(s3)) => {
        if local != s3 {
          let local_timestamp = extract_timestamp_from_backup_filename(&local);
          let s3_timestamp = extract_timestamp_from_backup_filename(&s3);

          match (local_timestamp, s3_timestamp) {
            (Some(local_ts), Some(s3_ts)) => {
              if s3_ts > local_ts {
                info!(
                  "S3 backup for user '{}' is newer ({}) than local tracking ({}). Attempting recovery.",
                  user_id, s3, local
                );

                let backup_bytes = storage_backup::get(backup_store.clone(), user_id, s3_ts)
                  .await
                  .map_err(|e| format!("Failed to retrieve backup '{}' for user '{}': {}", s3, user_id, e))?;

                let encryption_key = config.get_string(CONFIG_BACKUP_ENCRYPTION_KEY).map_err(|e| e.to_string())?;
                process_and_restore_backup(&backup_bytes, data_dir, user_id, &encryption_key, &s3)
                  .await
                  .map_err(|e| format!("Failed to restore backup for user '{}': {}", user_id, e))?;

                crate::util::fs::write_last_backup_filename(data_dir, user_id, &s3)
                  .await
                  .map_err(|e| format!("Failed to update last backup tracking file for user '{}': {}", user_id, e))?;

                info!(
                  "Successfully restored user '{}' from S3 backup '{}'. The process is terminating as requested.",
                  user_id, s3
                );
                std::process::exit(0);
              } else {
                return Err(format!(
                  "Backup validation failed for user '{}': S3 backup '{}' (timestamp {}) is older than or equal to local backup '{}' (timestamp {})",
                  user_id, s3, s3_ts, local, local_ts
                ).into());
              }
            }
            _ => {
              return Err(format!(
                "Backup validation failed for user '{}': could not parse timestamps from local backup '{}' or S3 backup '{}'",
                user_id, local, s3
              ).into());
            }
          }
        }
      }
      (Some(local), None) => {
        return Err(
          format!(
            "Backup validation failed for user '{}': local last backup '{}' exists but no backups found in S3",
            user_id, local
          )
          .into(),
        );
      }
      (None, Some(s3)) => {
        return Err(
          format!(
            "Backup validation failed for user '{}': S3 has latest backup '{}' but no local tracking file found",
            user_id, s3
          )
          .into(),
        );
      }
      (None, None) => {}
    }
  }

  Ok(())
}

async fn listen(
  addr: SocketAddr,
  db: Arc<Mutex<Db>>,
  object_store: Arc<ObjectStore>,
  image_cache: Arc<std::sync::Mutex<ImageCache>>,
  favicon_cache: Arc<std::sync::Mutex<FaviconCache>>,
  config: Arc<config::Config>,
  listener: Option<TcpListener>,
  mut control: Option<&mut ServerControl>,
) -> InfuResult<()> {
  let listener = match listener {
    Some(listener) => listener,
    None => TcpListener::bind(addr).await?,
  };
  let mut shutdown = control.as_ref().map(|control| control.shutdown.clone());
  if !shutdown.as_ref().is_some_and(|shutdown| *shutdown.borrow()) {
    if let Some(control) = control.as_mut() {
      if let Some(on_ready) = control.on_ready.take() {
        on_ready(listener.local_addr()?)?;
      }
    }
  }
  let mut connections = JoinSet::new();
  let (connections_shutdown, connection_shutdown) = watch::channel(false);
  let result = loop {
    let accepted = tokio::select! {
      biased;
      _ = wait_for_shutdown(&mut shutdown) => break Ok(()),
      Some(result) = connections.join_next() => {
        if let Err(error) = result { warn!("HTTP connection task failed: {}", error); }
        continue;
      },
      result = listener.accept() => result,
    };
    let (stream, _) = match accepted {
      Ok(accepted) => accepted,
      Err(error) => break Err(error.into()),
    };
    let db = db.clone();
    let object_store = object_store.clone();
    let image_cache = image_cache.clone();
    let favicon_cache = favicon_cache.clone();
    let config = config.clone();
    let mut shutdown = Some(connection_shutdown.clone());

    let io = TokioIo::new(stream);
    connections.spawn(async move {
      let connection = http1::Builder::new().serve_connection(
        io,
        service_fn(move |req| {
          http_serve(db.clone(), object_store.clone(), image_cache.clone(), favicon_cache.clone(), config.clone(), req)
        }),
      );
      tokio::pin!(connection);
      let result = tokio::select! {
        result = &mut connection => result,
        _ = wait_for_shutdown(&mut shutdown) => {
          connection.as_mut().graceful_shutdown();
          connection.await
        }
      };
      if let Err(err) = result {
        info!("Error serving connection: {:?}", err);
      }
    });
  };
  drop(listener);
  let _ = connections_shutdown.send(true);
  info!("Waiting for active HTTP requests to finish.");
  while let Some(result) = connections.join_next().await {
    if let Err(error) = result {
      warn!("HTTP connection task failed during shutdown: {}", error);
    }
  }
  result
}

async fn wait_for_shutdown(shutdown: &mut Option<watch::Receiver<bool>>) {
  match shutdown {
    Some(shutdown) => {
      while !*shutdown.borrow_and_update() {
        if shutdown.changed().await.is_err() {
          break;
        }
      }
    }
    None => std::future::pending::<()>().await,
  }
}

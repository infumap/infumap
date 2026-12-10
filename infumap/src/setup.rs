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

use crate::storage::cache as storage_cache;
use crate::util::crypto::generate_key;
use crate::util::fs::{expand_tilde, expand_tilde_path_exists, path_exists};
use crate::{config::*, init_logger};
use config::builder::DefaultState;
use config::{Config, ConfigBuilder, FileFormat};
use infusdk::util::infu::InfuResult;
use log::{info, warn};
use std::os::unix::prelude::FileExt;

async fn resolve_settings_file_path(path: &String) -> InfuResult<String> {
  let mut path = expand_tilde(path).ok_or("Could not expand settings path.")?;
  if path_exists(&path).await && path.is_dir() {
    path.push("settings.toml");
  }
  if !path_exists(&path).await {
    return Err(format!("The specified settings file path '{:?}' does not exist.", path).into());
  }
  if path.is_dir() {
    return Err(
      format!("The specified settings path '{:?}' is a directory; expected a settings.toml file.", path).into(),
    );
  }
  path.into_os_string().into_string().map_err(|_| "Unsupported settings.toml file path.".into())
}

pub async fn get_config(settings_path_maybe: Option<&String>) -> InfuResult<Config> {
  let settings_path_maybe = match settings_path_maybe {
    Some(path) => Some(resolve_settings_file_path(path).await?),

    None => {
      let env_only_config = match Config::builder()
        .add_source(config::Environment::with_prefix(ENV_CONFIG_PREFIX))
        .set_default(CONFIG_ENV_ONLY, false)
        .map_err(|e| e.to_string())?
        .build()
      {
        Ok(c) => c,
        Err(e) => {
          return Err(format!("An error occurred building env var-only configuration: '{e}'").into());
        }
      };

      if env_only_config.get_bool(CONFIG_ENV_ONLY).map_err(|e| e.to_string())? {
        None
      } else {
        // The settings file in the default location is used if the path is not explicitly stated (unless "env_only" is set to true).
        // In some contexts, the default settings file and data dirs should be auto-created. In those cases,
        // use init_fs_maybe_and_get_config instead.

        let mut pb = match dirs::home_dir() {
          Some(dir) => dir,
          None => {
            return Err(format!("No settings path was specified, and the home dir could not be determined.").into());
          }
        };

        pb.push(".infumap");
        if !path_exists(&pb).await {
          return Err(format!("The default settings file directory '~/.infumap/' does not exist.").into());
        }

        pb.push("settings.toml");
        if !path_exists(&pb).await {
          return Err(format!("The default settings file '~/.infumap/settings.toml' does not exist.").into());
        }

        Some(pb.into_os_string().into_string().map_err(|_| "Unsupported settings.toml file path.")?)
      }
    }
  };

  build_config(settings_path_maybe)
}

pub async fn init_fs_maybe_and_get_config(settings_path_maybe: Option<&String>) -> InfuResult<Config> {
  // logger has not been initialized yet. cache log messages.
  let mut info_messages = vec![];

  let settings_path_maybe = match settings_path_maybe {
    Some(path) => Some(resolve_settings_file_path(path).await?),

    None => {
      let env_only_config = match Config::builder()
        .add_source(config::Environment::with_prefix(ENV_CONFIG_PREFIX))
        .set_default(CONFIG_ENV_ONLY, false)
        .map_err(|e| e.to_string())?
        .build()
      {
        Ok(c) => c,
        Err(e) => {
          return Err(format!("An error occurred building env var-only configuration: '{e}'").into());
        }
      };

      if env_only_config.get_bool(CONFIG_ENV_ONLY).map_err(|e| e.to_string())? {
        None
      } else {
        // The settings file in the default location is used if the path is not explicitly stated (unless "env_only" is set to true).
        // If it doesn't exist, it must be successfully created and any data dirs not specified via env vars
        // will be created in this case, if they don't exist.

        let mut pb = match dirs::home_dir() {
          Some(dir) => dir,
          None => {
            return Err(format!("No settings path was specified, and the home dir could not be determined.").into());
          }
        };

        pb.push(".infumap");
        if !path_exists(&pb).await {
          match std::fs::create_dir(pb.as_path()) {
            Ok(_) => {
              info_messages.push("Settings file was not specified, creating .infumap in home directory.".to_owned());
            }
            Err(e) => {
              return Err(format!("Could not create .infumap in home directory: {e}").into());
            }
          }
        }

        if let Err(_) = env_only_config.get_string(CONFIG_CACHE_DIR) {
          pb.push("cache");
          if !path_exists(&pb).await {
            if let Err(e) = std::fs::create_dir(pb.as_path()) {
              return Err(format!("Could not create cache directory: '{e}'").into());
            } else {
              info_messages.push("Created cache directory: '~/.infumap/cache'".to_owned());
            }
          }
          let num_created = storage_cache::ensure_cache_subdirs(&pb).await?;
          if num_created > 0 {
            info_messages.push(format!("Created {} cache shard directories", num_created));
          }
          pb.pop();
        }

        if let Err(_) = env_only_config.get_string(CONFIG_DATA_DIR) {
          pb.push("data");
          if !path_exists(&pb).await {
            if let Err(e) = std::fs::create_dir(pb.as_path()) {
              return Err(format!("Could not create data directory: '{e}'").into());
            } else {
              info_messages.push("Created data directory: '~/.infumap/data'".to_owned());
            }
          }
          pb.pop();
        }

        pb.push("settings.toml");
        if !path_exists(&pb).await {
          let f = match std::fs::File::create(pb.as_path()) {
            Ok(f) => f,
            Err(e) => {
              return Err(format!("Could not open default settings file for write {e}").into());
            }
          };
          let buf = include_bytes!("../default_settings.toml");
          let backup_encryption_key = generate_key();
          let default_settings = String::from_utf8(buf.to_vec()).unwrap();
          let default_settings = default_settings.replace("{{encryption_key}}", &backup_encryption_key);

          match f.write_all_at(default_settings.as_bytes(), 0) {
            Ok(_) => {
              info_messages.push("Created default settings file at ~/.infumap/settings.toml".to_owned());
            }
            Err(e) => {
              return Err(format!("Could not create default settings file at ~/.infumap/settings.toml: '{e}'").into());
            }
          };
        }

        Some(String::from(pb.as_os_str().to_str().unwrap()))
      }
    }
  };

  let config = build_config(settings_path_maybe)?;
  init_logger(Some(config.get_string(CONFIG_LOG_LEVEL).map_err(|e| e.to_string())?.to_owned()))?;
  for message in info_messages {
    info!("{}", message);
  }

  if !expand_tilde_path_exists(config.get_string(CONFIG_DATA_DIR).map_err(|e| e.to_string())?).await {
    return Err(
      format!("Data dir '{}' does not exist.", config.get_string(CONFIG_DATA_DIR).map_err(|e| e.to_string())?).into(),
    );
  }

  if !expand_tilde_path_exists(config.get_string(CONFIG_CACHE_DIR).map_err(|e| e.to_string())?).await {
    return Err(
      format!("Cache dir '{}' does not exist.", config.get_string(CONFIG_CACHE_DIR).map_err(|e| e.to_string())?).into(),
    );
  }
  let num_created = storage_cache::ensure_cache_subdirs(
    &expand_tilde(config.get_string(CONFIG_CACHE_DIR).map_err(|e| e.to_string())?).unwrap(),
  )
  .await?;
  if num_created > 0 {
    warn!("Created {} cache shard directories.", num_created);
  }

  if config.get_bool(CONFIG_ENABLE_S3_BACKUP).map_err(|e| e.to_string())? {
    match config.get_string(CONFIG_BACKUP_ENCRYPTION_KEY) {
      Err(_) => {
        return Err("Backup encryption key must be set when backup is enabled.".into());
      }
      Ok(pw) => {
        if pw.len() != 64 {
          return Err(
            "Invalid encryption key. You can use the infumap keygen cli command to create a valid one.".into(),
          );
        }
      }
    }
  }

  match config.get_string(CONFIG_S3_BACKUP_BUCKET) {
    Ok(backup_bucket) => {
      match config.get_string(CONFIG_S3_1_BUCKET) {
        Ok(s3_1_bucket) => {
          if backup_bucket == s3_1_bucket {
            return Err(
              format!(
                "Backup bucket name '{}' must be different from s3_1 bucket name '{}'.",
                backup_bucket, s3_1_bucket
              )
              .into(),
            );
          }
        }
        Err(_) => {}
      }
      match config.get_string(CONFIG_S3_2_BUCKET) {
        Ok(s3_2_bucket) => {
          if backup_bucket == s3_2_bucket {
            return Err(
              format!(
                "Backup bucket name '{}' must be different from s3_2 bucket name '{}'.",
                backup_bucket, s3_2_bucket
              )
              .into(),
            );
          }
        }
        Err(_) => {}
      }
    }
    Err(_) => {}
  }

  info!("Config:");
  info!(" {} = {}", CONFIG_LOG_LEVEL, config.get_string(CONFIG_LOG_LEVEL).map_err(|e| e.to_string())?);
  info!(" {} = {}", CONFIG_ENV_ONLY, config.get_bool(CONFIG_ENV_ONLY).map_err(|e| e.to_string())?);
  info!(" {} = '{}'", CONFIG_ADDRESS, config.get_string(CONFIG_ADDRESS).map_err(|e| e.to_string())?);
  info!(" {} = '{}'", CONFIG_PORT, config.get_string(CONFIG_PORT).map_err(|e| e.to_string())?);
  info!(
    " {} = {}",
    CONFIG_ALLOW_CROSS_INSTANCE_EMBED,
    config.get_bool(CONFIG_ALLOW_CROSS_INSTANCE_EMBED).map_err(|e| e.to_string())?
  );
  info!(" {} = {}", CONFIG_ENABLE_SIGNUP, config.get_bool(CONFIG_ENABLE_SIGNUP).map_err(|e| e.to_string())?);
  info!(
    " {} = {}",
    CONFIG_ENABLE_PROMETHEUS_METRICS,
    config.get_bool(CONFIG_ENABLE_PROMETHEUS_METRICS).map_err(|e| e.to_string())?
  );
  if config.get_bool(CONFIG_ENABLE_PROMETHEUS_METRICS).map_err(|e| e.to_string())? {
    info!(
      "  {} = '{}'",
      CONFIG_PROMETHEUS_ADDRESS,
      config.get_string(CONFIG_PROMETHEUS_ADDRESS).map_err(|e| e.to_string())?
    );
    info!("  {} = '{}'", CONFIG_PROMETHEUS_PORT, config.get_string(CONFIG_PROMETHEUS_PORT).map_err(|e| e.to_string())?);
  }
  info!(" {} = '{}'", CONFIG_DATA_DIR, config.get_string(CONFIG_DATA_DIR).map_err(|e| e.to_string())?);
  info!(" {} = {}", CONFIG_STARTUP_COMPACT_MIN_SAVINGS_BYTES, startup_compact_min_savings_bytes(&config)?);
  info!(" {} = '{}'", CONFIG_CACHE_DIR, config.get_string(CONFIG_CACHE_DIR).map_err(|e| e.to_string())?);
  match config.get_string(CONFIG_GPU_TOOLS_URL) {
    Ok(v) => {
      info!(" {} = '{}'", CONFIG_GPU_TOOLS_URL, v);
    }
    Err(_) => {
      info!(" {} = {}", CONFIG_GPU_TOOLS_URL, "<not set>");
    }
  }
  let chat_providers = crate::web::routes::command::chat_providers_from_config(&config)?;
  if chat_providers.is_empty() {
    info!(" {} = {}", CONFIG_CHAT_PROVIDERS, "<not set>");
  } else {
    for provider in &chat_providers {
      info!(
        " {} id='{}' url='{}' adapter={} api_key={}",
        CONFIG_CHAT_PROVIDERS,
        provider.id,
        provider.base_url,
        provider.adapter.name(),
        if provider.api_key.is_some() { "<redacted>" } else { "<not set>" }
      );
    }
  }
  match crate::web::routes::command::web_download_url_from_config(&config)? {
    Some(url) => info!(" {} = '{}'", CONFIG_WEB_DOWNLOAD_URL, url),
    None => info!(" {} = {}", CONFIG_WEB_DOWNLOAD_URL, "<not set>"),
  }
  let work_item_settings = crate::web::routes::command::work_item_settings(&config)?;
  info!(" {} = {}", CONFIG_WORK_ITEM_CONCURRENCY, work_item_settings.concurrency);
  info!(" {} = {}", CONFIG_WORK_ITEM_INPUT_TOKENS, work_item_settings.input_token_budget);
  let chat_tool_servers = crate::web::routes::command::chat_tool_servers_from_config(&config)?;
  if chat_tool_servers.is_empty() {
    info!(" {} = {}", CONFIG_CHAT_TOOL_SERVERS, "<not set>");
  } else {
    for server in &chat_tool_servers {
      info!(
        " {} id='{}' url='{}' enabled_by_default={} require_approval={} external_requests={} bearer={}",
        CONFIG_CHAT_TOOL_SERVERS,
        server.id,
        server.url,
        server.enabled_by_default,
        server.require_approval,
        server.external_requests,
        if server.bearer_token.is_some() { "<redacted>" } else { "<not set>" }
      );
    }
  }
  info!(" {} = '{}'", CONFIG_GEOAPIFY_URL, config.get_string(CONFIG_GEOAPIFY_URL).map_err(|e| e.to_string())?);
  info!(
    " {} = {}",
    CONFIG_GEOAPIFY_MAX_REQUESTS_PER_MINUTE,
    config.get_int(CONFIG_GEOAPIFY_MAX_REQUESTS_PER_MINUTE).map_err(|e| e.to_string())?
  );
  match config.get_string(CONFIG_GEOAPIFY_API_KEY) {
    Ok(v) if !v.trim().is_empty() => {
      info!(" {} = {}", CONFIG_GEOAPIFY_API_KEY, "<redacted>");
    }
    _ => {
      info!(" {} = {}", CONFIG_GEOAPIFY_API_KEY, "<not set>");
    }
  }
  info!(" {} = {}", CONFIG_CACHE_MAX_MB, config.get_int(CONFIG_CACHE_MAX_MB).map_err(|e| e.to_string())?);
  info!(
    " {} = {}",
    CONFIG_BROWSER_CACHE_MAX_AGE_SECONDS,
    config.get_int(CONFIG_BROWSER_CACHE_MAX_AGE_SECONDS).map_err(|e| e.to_string())?
  );
  info!(
    " {} = {}",
    CONFIG_MAX_SCALE_IMAGE_DOWN_PERCENT,
    config.get_int(CONFIG_MAX_SCALE_IMAGE_DOWN_PERCENT).map_err(|e| e.to_string())?
  );
  info!(
    " {} = {}",
    CONFIG_MAX_SCALE_IMAGE_UP_PERCENT,
    config.get_int(CONFIG_MAX_SCALE_IMAGE_UP_PERCENT).map_err(|e| e.to_string())?
  );
  info!(
    " {} = {}",
    CONFIG_ENABLE_LOCAL_OBJECT_STORAGE,
    config.get_bool(CONFIG_ENABLE_LOCAL_OBJECT_STORAGE).map_err(|e| e.to_string())?
  );
  info!(
    " {} = {}",
    CONFIG_ENABLE_S3_1_OBJECT_STORAGE,
    config.get_bool(CONFIG_ENABLE_S3_1_OBJECT_STORAGE).map_err(|e| e.to_string())?
  );
  if config.get_bool(CONFIG_ENABLE_S3_1_OBJECT_STORAGE).map_err(|e| e.to_string())? {
    match config.get_string(CONFIG_S3_1_REGION) {
      Ok(v) => {
        info!("  {} = {}", CONFIG_S3_1_REGION, v);
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_1_REGION, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_1_ENDPOINT) {
      Ok(v) => {
        info!("  {} = {}", CONFIG_S3_1_ENDPOINT, v);
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_1_ENDPOINT, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_1_BUCKET) {
      Ok(v) => {
        info!("  {} = {}", CONFIG_S3_1_BUCKET, v);
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_1_BUCKET, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_1_KEY) {
      Ok(_) => {
        info!("  {} = {}", CONFIG_S3_1_KEY, "<redacted>");
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_1_KEY, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_1_SECRET) {
      Ok(_) => {
        info!("  {} = {}", CONFIG_S3_1_SECRET, "<redacted>");
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_1_SECRET, "<not set>");
      }
    }
  }
  info!(
    " {} = {}",
    CONFIG_ENABLE_S3_2_OBJECT_STORAGE,
    config.get_bool(CONFIG_ENABLE_S3_2_OBJECT_STORAGE).map_err(|e| e.to_string())?
  );
  if config.get_bool(CONFIG_ENABLE_S3_2_OBJECT_STORAGE).map_err(|e| e.to_string())? {
    match config.get_string(CONFIG_S3_2_REGION) {
      Ok(v) => {
        info!("  {} = {}", CONFIG_S3_2_REGION, v);
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_2_REGION, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_2_ENDPOINT) {
      Ok(v) => {
        info!("  {} = {}", CONFIG_S3_2_ENDPOINT, v);
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_2_ENDPOINT, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_2_BUCKET) {
      Ok(v) => {
        info!("  {} = {}", CONFIG_S3_2_BUCKET, v);
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_2_BUCKET, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_2_KEY) {
      Ok(_) => {
        info!("  {} = {}", CONFIG_S3_2_KEY, "<redacted>");
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_2_KEY, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_2_SECRET) {
      Ok(_) => {
        info!("  {} = {}", CONFIG_S3_2_SECRET, "<redacted>");
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_2_SECRET, "<not set>");
      }
    }
  }
  match config.get_string(CONFIG_OBJECT_STORAGE_READ_FROM) {
    Ok(v) => {
      info!(" {} = '{}'", CONFIG_OBJECT_STORAGE_READ_FROM, v);
    }
    Err(_) => {
      info!(" {} = {}", CONFIG_OBJECT_STORAGE_READ_FROM, "<not set>");
    }
  }
  info!(" {} = {}", CONFIG_BYPASS_TOTP_CHECK, config.get_bool(CONFIG_BYPASS_TOTP_CHECK).map_err(|e| e.to_string())?);
  info!(" {} = {}", CONFIG_ENABLE_S3_BACKUP, config.get_bool(CONFIG_ENABLE_S3_BACKUP).map_err(|e| e.to_string())?);
  if config.get_bool(CONFIG_ENABLE_S3_BACKUP).map_err(|e| e.to_string())? {
    info!(
      "  {} = {}",
      CONFIG_BACKUP_PERIOD_MINUTES,
      config.get_int(CONFIG_BACKUP_PERIOD_MINUTES).map_err(|e| e.to_string())?
    );
    info!(
      "  {} = {}",
      CONFIG_BACKUP_RETENTION_PERIOD_DAYS,
      config.get_int(CONFIG_BACKUP_RETENTION_PERIOD_DAYS).map_err(|e| e.to_string())?
    );
    info!(
      "  {} = {}",
      CONFIG_DISABLE_BACKUP_CLEANUP,
      config.get_bool(CONFIG_DISABLE_BACKUP_CLEANUP).map_err(|e| e.to_string())?
    );
    info!("  {} = {}", CONFIG_BACKUP_ENCRYPTION_KEY, "<redacted>");
    match config.get_string(CONFIG_S3_BACKUP_REGION) {
      Ok(v) => {
        info!("  {} = {}", CONFIG_S3_BACKUP_REGION, v);
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_BACKUP_REGION, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_BACKUP_ENDPOINT) {
      Ok(v) => {
        info!("  {} = {}", CONFIG_S3_BACKUP_ENDPOINT, v);
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_BACKUP_ENDPOINT, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_BACKUP_BUCKET) {
      Ok(v) => {
        info!("  {} = {}", CONFIG_S3_BACKUP_BUCKET, v);
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_BACKUP_BUCKET, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_BACKUP_KEY) {
      Ok(_) => {
        info!("  {} = {}", CONFIG_S3_BACKUP_KEY, "<redacted>");
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_BACKUP_KEY, "<not set>");
      }
    }
    match config.get_string(CONFIG_S3_BACKUP_SECRET) {
      Ok(_) => {
        info!("  {} = {}", CONFIG_S3_BACKUP_SECRET, "<redacted>");
      }
      Err(_) => {
        info!("  {} = {}", CONFIG_S3_BACKUP_SECRET, "<not set>");
      }
    }
  }
  Ok(config)
}

fn build_config(settings_path_maybe: Option<String>) -> InfuResult<Config> {
  let config_builder = if let Some(path) = &settings_path_maybe {
    info!("Reading config from: {} + overriding with env vars where set.", path);
    Config::builder().add_source(config::File::new(path, FileFormat::Toml))
  } else {
    info!("Not using settings file - taking all settings from env vars.");
    Config::builder()
  }
  .add_source(config::Environment::with_prefix(ENV_CONFIG_PREFIX));
  finish_config(config_builder)
}

pub(crate) fn config_from_settings_text(text: &str, include_environment: bool) -> InfuResult<Config> {
  let mut builder = Config::builder().add_source(config::File::from_str(text, FileFormat::Toml));
  if include_environment {
    builder = builder.add_source(config::Environment::with_prefix(ENV_CONFIG_PREFIX));
  }
  finish_config(builder)
}

fn finish_config(config_builder: ConfigBuilder<DefaultState>) -> InfuResult<Config> {
  let config_builder = add_config_defaults(config_builder)?;

  let result = match config_builder.build() {
    Ok(c) => c,
    Err(e) => {
      return Err(format!("An error occurred loading configuration: '{e}'").into());
    }
  };

  if result.get_int(CONFIG_BROWSER_CACHE_MAX_AGE_SECONDS).map_err(|e| e.to_string())? < 0 {
    return Err(format!("{} must be greater than or equal to zero.", CONFIG_BROWSER_CACHE_MAX_AGE_SECONDS).into());
  }
  crate::web::routes::command::validate_chat_backend_config(&result)?;
  startup_compact_min_savings_bytes(&result)?;
  crate::web::routes::command::chat_tool_servers_from_config(&result)?;
  crate::web::routes::command::web_download_url_from_config(&result)?;
  crate::web::routes::command::work_item_settings(&result)?;
  return Ok(result);
}

pub fn startup_compact_min_savings_bytes(config: &Config) -> InfuResult<u64> {
  let value = config.get::<config::Value>(CONFIG_STARTUP_COMPACT_MIN_SAVINGS_BYTES).map_err(|e| e.to_string())?;
  // get_int also coerces booleans and rounds floats. Accept actual integers and environment strings only,
  // and use checked conversion so negative or oversized settings never wrap into an enormous threshold.
  let bytes = match value.kind {
    config::ValueKind::I64(value) => u64::try_from(value).ok(),
    config::ValueKind::I128(value) => u64::try_from(value).ok(),
    config::ValueKind::U64(value) => Some(value),
    config::ValueKind::U128(value) => u64::try_from(value).ok(),
    config::ValueKind::String(value) => value.trim().parse::<u64>().ok(),
    _ => None,
  };
  bytes.filter(|value| *value > 0).ok_or_else(|| {
    format!("{} must be a positive 64-bit unsigned integer.", CONFIG_STARTUP_COMPACT_MIN_SAVINGS_BYTES).into()
  })
}

pub fn add_config_defaults(builder: ConfigBuilder<DefaultState>) -> InfuResult<ConfigBuilder<DefaultState>> {
  Ok(
    builder
      .set_default(CONFIG_ENV_ONLY, CONFIG_ENV_ONLY_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_LOG_LEVEL, CONFIG_LOG_LEVEL_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_ADDRESS, CONFIG_ADDRESS_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_PORT, CONFIG_PORT_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_ALLOW_CROSS_INSTANCE_EMBED, CONFIG_ALLOW_CROSS_INSTANCE_EMBED_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_ENABLE_SIGNUP, CONFIG_ENABLE_SIGNUP_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_ENABLE_PROMETHEUS_METRICS, CONFIG_ENABLE_PROMETHEUS_METRICS_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_PROMETHEUS_ADDRESS, CONFIG_PROMETHEUS_ADDRESS_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_PROMETHEUS_PORT, CONFIG_PROMETHEUS_PORT_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_DATA_DIR, CONFIG_DATA_DIR_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_STARTUP_COMPACT_MIN_SAVINGS_BYTES, CONFIG_STARTUP_COMPACT_MIN_SAVINGS_BYTES_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_WORK_ITEM_CONCURRENCY, CONFIG_WORK_ITEM_CONCURRENCY_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_WORK_ITEM_INPUT_TOKENS, CONFIG_WORK_ITEM_INPUT_TOKENS_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_CACHE_DIR, CONFIG_CACHE_DIR_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_GEOAPIFY_URL, CONFIG_GEOAPIFY_URL_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_GEOAPIFY_MAX_REQUESTS_PER_MINUTE, CONFIG_GEOAPIFY_MAX_REQUESTS_PER_MINUTE_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_CACHE_MAX_MB, CONFIG_CACHE_MAX_MB_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_BROWSER_CACHE_MAX_AGE_SECONDS, CONFIG_BROWSER_CACHE_MAX_AGE_SECONDS_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_MAX_SCALE_IMAGE_DOWN_PERCENT, CONFIG_MAX_SCALE_IMAGE_DOWN_PERCENT_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_MAX_SCALE_IMAGE_UP_PERCENT, CONFIG_MAX_SCALE_IMAGE_UP_PERCENT_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_ENABLE_LOCAL_OBJECT_STORAGE, CONFIG_ENABLE_LOCAL_OBJECT_STORAGE_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_ENABLE_S3_1_OBJECT_STORAGE, CONFIG_ENABLE_S3_1_OBJECT_STORAGE_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_ENABLE_S3_2_OBJECT_STORAGE, CONFIG_ENABLE_S3_2_OBJECT_STORAGE_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_ENABLE_S3_BACKUP, CONFIG_ENABLE_S3_BACKUP_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_BACKUP_PERIOD_MINUTES, CONFIG_BACKUP_PERIOD_MINUTES_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_BACKUP_RETENTION_PERIOD_DAYS, CONFIG_BACKUP_RETENTION_PERIOD_DAYS_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_DISABLE_BACKUP_CLEANUP, CONFIG_DISABLE_BACKUP_CLEANUP_DEFAULT)
      .map_err(|e| e.to_string())?
      .set_default(CONFIG_BYPASS_TOTP_CHECK, CONFIG_BYPASS_TOTP_CHECK_DEFAULT)
      .map_err(|e| e.to_string())?,
  )
}

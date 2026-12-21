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

use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use infusdk::util::infu::InfuResult;
use log::info;
use serde_json::de::IoRead;
use serde_json::{Map, StreamDeserializer, Value};

use super::replacement::discard_temporary;
use super::{LogDescriptor, LogKind, create_log_temporary, parse_descriptor, read_log_descriptor};
use crate::storage::db::{item_db, pending_user_db, user_db};

/// Stage the complete chain without installing intermediate versions or changing the active source.
pub fn prepare_log_migration(source: &Path) -> InfuResult<PathBuf> {
  let descriptor = read_log_descriptor(source)?;
  if descriptor.version == descriptor.kind.current_version() {
    return Err("Log is already at the latest version.".into());
  }
  let mut staged = Vec::new();
  let result = (|| {
    let mut input = source.to_path_buf();
    let mut version = descriptor.version;
    while version < descriptor.kind.current_version() {
      let output = create_log_temporary(source)?;
      staged.push(output.clone());
      let started = Instant::now();
      info!(
        "Migrating '{}': step v{} -> v{} (target v{}); active source remains unchanged.",
        source.display(),
        version,
        version + 1,
        descriptor.kind.current_version()
      );
      let migrated = stage_step(source, &input, &output).map_err(|e| {
        format!(
          "Migration step v{} -> v{} failed for '{}' after {:?}: {}",
          version,
          version + 1,
          source.display(),
          started.elapsed(),
          e
        )
      })?;
      info!(
        "Prepared migration step for '{}': v{} -> v{}; elapsed {:?}.",
        source.display(),
        version,
        migrated.version,
        started.elapsed()
      );
      if input != source {
        discard_temporary(&input);
      }
      version = migrated.version;
      input = output;
    }
    Ok(input)
  })();
  for path in staged {
    if result.as_ref().ok() != Some(&path) {
      discard_temporary(&path);
    }
  }
  result
}

type Records<'de> = StreamDeserializer<'de, IoRead<BufReader<File>>, Value>;
type RecordMigration = fn(&Path, &Map<String, Value>, &mut Records<'_>) -> InfuResult<()>;

enum Migration {
  Records(RecordMigration),
  NamedTables,
}

pub(crate) fn table_report_path(source: &Path) -> PathBuf {
  source.with_extension("v45.review.json")
}

/// Write one migration step to a separate output, leaving installation and retention to the caller.
/// The output is overwritten, matching the existing migrate command's temporary-file behavior.
pub fn migrate_log_step(source: &Path, output: &Path) -> InfuResult<LogDescriptor> {
  stage_step(source, source, output)
}

fn stage_step(original: &Path, source: &Path, output: &Path) -> InfuResult<LogDescriptor> {
  if source == output || (output.exists() && source.canonicalize()? == output.canonicalize()?) {
    return Err("Migration output must differ from its source.".into());
  }
  #[cfg(unix)]
  if output.exists() {
    use std::os::unix::fs::MetadataExt;
    let input = source.metadata()?;
    let target = output.metadata()?;
    if input.dev() == target.dev() && input.ino() == target.ino() {
      return Err("Migration output cannot be another link to the source.".into());
    }
  }
  let file = File::open(source)?;
  let mut records = serde_json::Deserializer::from_reader(BufReader::new(file)).into_iter::<Value>();
  let first = records.next().ok_or("Log has no records.")??;
  let descriptor = parse_descriptor(&first)?;
  if descriptor.version == descriptor.kind.current_version() {
    return Err("Log is already at the latest version.".into());
  }
  let mut updated = first.as_object().unwrap().clone();
  updated.insert("version".to_owned(), (descriptor.version + 1).into());
  match migration_for(descriptor)? {
    Migration::Records(convert) => convert(output, &updated, &mut records)?,
    Migration::NamedTables => {
      let temp = create_log_temporary(original)?;
      let result = (|| -> InfuResult<()> {
        let mut writer = BufWriter::new(File::create(&temp)?);
        item_db::legacy_tables::convert(
          original,
          &object_record(first)?,
          records.map(|record| object_record(record?)),
          output,
          &mut writer,
        )?;
        writeln!(writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        super::replacement::retain_report(original, &temp, &table_report_path(original))
      })();
      discard_temporary(&temp);
      result?;
    }
  }
  let migrated = read_log_descriptor(output)?;
  if migrated.kind != descriptor.kind || migrated.version != descriptor.version + 1 {
    return Err(format!("Migration of '{}' did not advance by one version.", source.display()).into());
  }
  Ok(migrated)
}

pub(super) fn validate_source_version(descriptor: LogDescriptor) -> InfuResult<()> {
  // Check the entire chain before staging any account. The single-step CLI may still
  // convert older logs up to the last supported intermediate version.
  for version in descriptor.version..descriptor.kind.current_version() {
    migration_for(LogDescriptor { version, ..descriptor })?;
  }
  Ok(())
}

// Inspection and conversion share this dispatch so support checks cannot drift from actual migrations.
fn migration_for(descriptor: LogDescriptor) -> InfuResult<Migration> {
  let migration: RecordMigration = match descriptor.kind {
    LogKind::Item => match descriptor.version {
      1 => |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v1_to_v2),
      2 => |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v2_to_v3),
      3 => |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v3_to_v4),
      4 => |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v4_to_v5),
      5 => |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v5_to_v6),
      6 => |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v6_to_v7),
      7 => |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v7_to_v8),
      8 => |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v8_to_v9),
      9 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v9_to_v10)
      }
      10 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v10_to_v11)
      }
      11 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v11_to_v12)
      }
      12 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v12_to_v13)
      }
      13 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v13_to_v14)
      }
      14 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v14_to_v15)
      }
      15 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v15_to_v16)
      }
      16 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v16_to_v17)
      }
      17 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v17_to_v18)
      }
      18 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v18_to_v19)
      }
      19 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v19_to_v20)
      }
      20 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v20_to_v21)
      }
      21 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v21_to_v22)
      }
      22 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v22_to_v23)
      }
      23 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v23_to_v24)
      }
      24 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v24_to_v25)
      }
      25 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v25_to_v26)
      }
      26 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v26_to_v27)
      }
      27 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v27_to_v28)
      }
      28 => |output, descriptor, records| {
        let mut state = std::collections::HashMap::new();
        let mut stats = item_db::MimeTypeMigrationStats::default();
        migrate_records(output, descriptor, records, |record| {
          item_db::migrate_record_v28_to_v29(record, &mut state, &mut stats)
        })?;
        for line in stats.render_summary() {
          info!("MIME type migration v28 -> v29 (candidate '{}'): {}", output.display(), line);
        }
        Ok(())
      },
      29 => |output, descriptor, records| {
        let migrated = item_db::migrate_records_v29_to_v30(&read_records(records)?)?;
        write_log(output, descriptor, &migrated)
      },
      30 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v30_to_v31)
      }
      31 => |output, descriptor, records| {
        let (descriptor, migrated) = item_db::migrate_records_v31_to_v32(descriptor, &read_records(records)?)?;
        write_log(output, &descriptor, &migrated)
      },
      32 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v32_to_v33)
      }
      33 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v33_to_v34)
      }
      34 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v34_to_v35)
      }
      35 => |output, descriptor, records| {
        let (descriptor, migrated) = item_db::migrate_records_v35_to_v36(descriptor, &read_records(records)?)?;
        write_log(output, &descriptor, &migrated)
      },
      36 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v36_to_v37)
      }
      37 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v37_to_v38)
      }
      38 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v38_to_v39)
      }
      39 => |output, descriptor, records| {
        let mut state = std::collections::HashMap::new();
        migrate_records(output, descriptor, records, |record| item_db::migrate_record_v39_to_v40(record, &mut state))
      },
      40 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v40_to_v41)
      }
      41 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v41_to_v42)
      }
      42 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, item_db::migrate_record_v42_to_v43)
      }
      43 => |output, descriptor, records| {
        let (descriptor, migrated) = item_db::migrate_records_v43_to_v44(descriptor, &read_records(records)?)?;
        write_log(output, &descriptor, &migrated)
      },
      44 => return Ok(Migration::NamedTables),
      45 => |output, descriptor, records| {
        let mut descriptor = descriptor.clone();
        let epoch = descriptor
          .get("epoch")
          .and_then(Value::as_i64)
          .filter(|v| *v >= 0)
          .and_then(|v| v.checked_add(1))
          .ok_or("Cannot advance the item log epoch.")?;
        descriptor.insert("epoch".into(), epoch.into());
        let mut writer = BufWriter::new(File::create(output)?);
        write_record(&mut writer, &descriptor)?;
        let mut work = item_db::legacy_work::WorkMigration::default();
        for record in records {
          let record = object_record(record?)?;
          work.observe(&record)?;
          write_record(&mut writer, &record)?;
        }
        for update in work.updates()? {
          write_record(&mut writer, &update)?;
        }
        writer.flush()?;
        Ok(())
      },
      // v47 reserves objectVersionId for the server. Keep the epoch and all existing items unchanged.
      // A v46 log could never legitimately claim a published object.
      46 => |output, descriptor, records| {
        migrate_records(output, descriptor, records, |record| {
          if record.contains_key(infusdk::item::OBJECT_VERSION_ID_FIELD) {
            return Err("Unexpected objectVersionId in a v46 item log.".into());
          }
          Ok(record.clone())
        })
      },
      _ => return Err(format!("Unsupported item log migration from version {}.", descriptor.version).into()),
    },
    LogKind::User => match descriptor.version {
      1 => |output, descriptor, records| {
        migrate_records(output, descriptor, records, pending_user_db::migrate_record_v1_to_v2)
      },
      5 => |output, descriptor, records| migrate_records(output, descriptor, records, user_db::migrate_record_v5_to_v6),
      6 => |output, descriptor, records| migrate_records(output, descriptor, records, user_db::migrate_record_v6_to_v7),
      7 => |output, descriptor, records| migrate_records(output, descriptor, records, user_db::migrate_record_v7_to_v8),
      8 => |output, descriptor, records| migrate_records(output, descriptor, records, user_db::migrate_record_v8_to_v9),
      9 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, user_db::migrate_record_v9_to_v10)
      }
      10 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, user_db::migrate_record_v10_to_v11)
      }
      11 => {
        |output, descriptor, records| migrate_records(output, descriptor, records, user_db::migrate_record_v11_to_v12)
      }
      _ => return Err(format!("Unsupported user log migration from version {}.", descriptor.version).into()),
    },
  };
  Ok(Migration::Records(migration))
}

fn object_record(record: Value) -> InfuResult<Map<String, Value>> {
  match record {
    Value::Object(record) => Ok(record),
    _ => Err("Log record must be a JSON object.".into()),
  }
}

fn read_records(records: &mut Records<'_>) -> InfuResult<Vec<Map<String, Value>>> {
  records.map(|record| object_record(record?)).collect()
}

fn write_record(writer: &mut BufWriter<File>, record: &Map<String, Value>) -> InfuResult<()> {
  serde_json::to_writer(&mut *writer, record)?;
  writer.write_all(b"\n")?;
  Ok(())
}

fn migrate_records(
  output: &Path,
  descriptor: &Map<String, Value>,
  records: &mut Records<'_>,
  mut migrate: impl FnMut(&Map<String, Value>) -> InfuResult<Map<String, Value>>,
) -> InfuResult<()> {
  let mut writer = BufWriter::new(File::create(output)?);
  write_record(&mut writer, descriptor)?;
  for record in records {
    write_record(&mut writer, &migrate(&object_record(record?)?)?)?;
  }
  writer.flush()?;
  Ok(())
}

fn write_log(output: &Path, descriptor: &Map<String, Value>, records: &[Map<String, Value>]) -> InfuResult<()> {
  let mut writer = BufWriter::new(File::create(output)?);
  write_record(&mut writer, descriptor)?;
  for record in records {
    write_record(&mut writer, record)?;
  }
  writer.flush()?;
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::storage::maintenance::{inspect_startup_logs, migrate_account_logs};
  use infusdk::item::{Item, RelationshipToParent};
  use infusdk::util::geometry::{GRID_SIZE, Vector};
  use std::fs;

  #[tokio::test]
  async fn v46_startup_migration_keeps_items_epoch_and_original_log() {
    let (mut db, owner, _, _dir) = crate::web::routes::command::test_pdf_db().await;
    let user = db.user.get(&owner).unwrap();
    let mut query =
      Item::new_query(&user.queries_page_id, vec![128], Vector { x: 0, y: 0 }, GRID_SIZE, RelationshipToParent::Child);
    query.owner_id = owner.clone();
    db.item.add(query.clone()).await.unwrap();
    query.title = Some("Existing chat".to_owned());
    db.item.update(&query).await.unwrap();
    let data_dir = db.item.data_dir().to_owned();
    drop(db);

    let path = Path::new(&data_dir).join(format!("user_{owner}/items.json"));
    let current = fs::read_to_string(&path).unwrap();
    let (_, records) = current.split_once('\n').unwrap();
    let old =
      format!("{{\"__recordType\":\"descriptor\",\"valueType\":\"item\",\"version\":46,\"epoch\":9}}\n{records}");
    fs::write(&path, &old).unwrap();
    let account = inspect_startup_logs(&data_dir, std::slice::from_ref(&owner)).unwrap().remove(0);
    migrate_account_logs(&account, None).await.unwrap();
    assert_eq!(fs::read_to_string(path.with_file_name("items.v46.before-migration")).unwrap(), old);
    assert_eq!(read_log_descriptor(&path).unwrap().version, 47);
    assert_eq!(fs::read_to_string(&path).unwrap().split_once('\n').unwrap().1, records);
    let mut replay = item_db::ItemDb::init(&data_dir);
    replay.load_user_items(&owner, false).await.unwrap();
    assert_eq!(replay.loaded_log_epoch_for_user(&owner), 9);
    let item = replay.get(&query.id).unwrap();
    assert_eq!(item.title, query.title);
    assert_eq!(item.object_version_id, None);
    assert!(item_db::validate_item_log_version(path.to_str().unwrap(), 46).await.is_err());
  }
}

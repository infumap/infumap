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

use crate::storage::db::item_db::validate_item_log_version;
use crate::storage::maintenance::{
  LogKind, create_log_temporary, file_digest, install_log_candidate, migrate_log_step, preview_table_migration,
  read_log_descriptor, table_report_path,
};
use crate::util::fs::expand_tilde;
use clap::{Arg, ArgMatches, Command};
use infusdk::util::infu::InfuResult;
use log::warn;

pub fn make_clap_subcommand() -> Command {
  Command::new("migrate")
    .about("Migrate one log by one version and retain the full original as .vN. Preview v44 item logs first. Use copies while automatic v45 upgrades are disabled.")
    .arg(Arg::new("preview")
      .long("preview")
      .help("Print v44 table cells, planned field assignments and conflicts as JSON without changing the log.")
      .action(clap::ArgAction::SetTrue))
    .arg(Arg::new("log_path")
      .short('p')
      .long("log-path")
      .help(concat!("Path to the user or item log file to migrate."))
      .num_args(1)
      .required(true))
}

pub async fn execute(sub_matches: &ArgMatches) -> InfuResult<()> {
  let log_path = sub_matches.get_one::<String>("log_path").unwrap();
  if sub_matches.get_flag("preview") {
    let path = expand_tilde(log_path).ok_or("Could not interpret log path.")?;
    return preview_table_migration(&path, std::io::BufWriter::new(std::io::stdout().lock()));
  }
  migrate_log(log_path).await
}

async fn migrate_log(log_path: &str) -> InfuResult<()> {
  let expanded_log_path = expand_tilde(log_path).ok_or("Could not interpret log path.")?;
  let descriptor = read_log_descriptor(&expanded_log_path)?;
  if descriptor.kind == LogKind::Item && descriptor.version == descriptor.kind.current_version() {
    println!("Item log is already at v{}. Nothing changed.", descriptor.version);
    return Ok(());
  }
  let tables = descriptor.kind == LogKind::Item && descriptor.version == 44;
  let previous = expanded_log_path.with_extension(format!("v{}", descriptor.version));
  if previous == expanded_log_path {
    return Err("Use a working copy with a different name from its .vN backup.".into());
  }
  let work = descriptor.kind == LogKind::Item && descriptor.version == 45;
  let source_digest = (tables || work).then(|| file_digest(&expanded_log_path)).transpose()?;
  if (previous.is_symlink() || previous.try_exists()?)
    && (source_digest.is_none()
      || !previous.symlink_metadata()?.is_file()
      || Some(file_digest(&previous)?) != source_digest)
  {
    return Err(
      format!("Backup '{}' already exists. Preserve it separately before retrying.", previous.display()).into(),
    );
  }
  let candidate = create_log_temporary(&expanded_log_path)?;
  let result: InfuResult<()> = async {
    let migrated = migrate_log_step(&expanded_log_path, &candidate)?;
    if tables || work {
      validate_item_log_version(candidate.to_str().ok_or("Invalid item log path.")?, migrated.version).await?;
    }
    install_log_candidate(&expanded_log_path, &candidate, &previous, |path| {
      if let Some(expected) = source_digest
        && file_digest(&expanded_log_path)? != expected
      {
        return Err("The source log changed during migration. Retry on an offline copy.".into());
      }
      let descriptor = read_log_descriptor(path)?;
      if descriptor.kind != migrated.kind || descriptor.version != migrated.version {
        return Err("Migration candidate has an unexpected descriptor.".into());
      }
      Ok(())
    })?;
    if work {
      println!("Installed v46. Full original saved at '{}'.", previous.display());
    } else if tables {
      println!(
        "Installed v45. Review '{}'. Full original saved at '{}'.",
        table_report_path(&expanded_log_path).display(),
        previous.display()
      );
    }
    Ok(())
  }
  .await;
  if let Err(e) = std::fs::remove_file(&candidate) {
    if e.kind() != std::io::ErrorKind::NotFound {
      warn!("Could not remove migration temporary '{}': {}", candidate.display(), e);
    }
  }
  result
}

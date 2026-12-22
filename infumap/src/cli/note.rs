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

use clap::{Arg, ArgMatches, Command};
use infusdk::item::ItemType;
use infusdk::util::geometry::GRID_SIZE;
use infusdk::util::infu::InfuResult;
use infusdk::util::uid::is_uid;
use serde_json::Map;
use serde_json::Value;

use crate::cli::{NamedInfuSession, build_http_client, build_session_headers};
use crate::web::routes::command::CommandRequest;
use crate::web::routes::command::CommandResponse;

pub fn make_clap_subcommand() -> Command {
  Command::new("note")
    .about("Add a note to an Infumap container.")
    .arg(Arg::new("container_id")
      .short('c')
      .long("container-id")
      .help("The id of the container to add the note to. If omitted, the note will be added to the root container of the session user.")
      .num_args(1)
      .required(false))
    .arg(Arg::new("session")
      .short('s')
      .long("session")
      .help("The name of the Infumap session to use. 'default' will be used if not specified.")
      .num_args(1)
      .default_value("default")
      .required(false))
    .arg(Arg::new("note")
      .short('n')
      .long("note")
      .help("The note.")
      .num_args(1)
      .required(true))
}

pub async fn execute(sub_matches: &ArgMatches) -> InfuResult<()> {
  let note = sub_matches.get_one::<String>("note").unwrap();
  let session_name = sub_matches.get_one::<String>("session").unwrap();

  let mut named_session = NamedInfuSession::get(session_name)
    .await
    .map_err(|e| format!("A problem occurred getting session '{}': {}.", session_name, e))?
    .ok_or("Session does not exist - use the login CLI command to create one.")?;

  // validate container.
  let container_id_maybe = match sub_matches.get_one::<String>("container_id") {
    Some(uid_maybe) => {
      if !is_uid(&uid_maybe) {
        return Err(format!("Invalid container id: '{}'.", uid_maybe).into());
      }
      Some(uid_maybe)
    }
    None => None,
  };

  let request_headers = build_session_headers(&named_session.session)?;
  let client = build_http_client(Some(request_headers)).await?;

  let mut item: Map<String, Value> = Map::new();
  item.insert("itemType".to_owned(), Value::String(ItemType::Note.as_str().to_owned()));
  match container_id_maybe {
    Some(container_id) => {
      item.insert("parentId".to_owned(), Value::String(container_id.clone()));
    }
    None => {}
  }
  // Note text holds only \n line breaks, as the web client keeps it.
  let note = note.replace("\r\n", "\n").replace(['\r', '\u{2028}', '\u{2029}'], "\n");
  item.insert("title".to_owned(), Value::String(note));
  item.insert("spatialWidthGr".to_owned(), Value::Number((GRID_SIZE * 8).into()));
  item.insert("urls".to_owned(), Value::Array(vec![]));

  let add_item_request = serde_json::to_string(&item)?;
  let send_request = CommandRequest {
    version: crate::web::routes::command::COMMAND_VERSION,
    command: "add-item".to_owned(),
    json_data: add_item_request,
    base64_data: None,
  };

  let response =
    client.post(named_session.command_url()?.clone()).json(&send_request).send().await.map_err(|e| format!("{}", e))?;
  named_session.update_from_response(&response).await?;
  let add_item_response: CommandResponse = response.json().await.map_err(|e| format!("{}", e))?;

  if !add_item_response.success {
    println!("Infumap rejected the add-item command. Has your session expired?");
  } else {
    println!("Success!");
  }

  Ok(())
}

// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Planning and executing a workspace write are separate. A host may ask
//! for approval between them and supplies its own history and queue policy.
use super::{OpenAiToolSpec, ResolvedScope, add, help, tool_error_json, update, work};
use crate::storage::db::Db;
use crate::storage::object::ObjectStore;
use infusdk::util::uid::Uid;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

pub(in super::super) use super::add::{Downloader, IMPORT_TOOL_NAME};

pub(in super::super) fn download_requests(name: &str, arguments: &Value) -> Option<Value> {
  if name == add::IMPORT_TOOL_NAME { add::download_requests(arguments) } else { None }
}

pub(in super::super) fn specs(downloads: bool) -> Vec<OpenAiToolSpec> {
  let mut tools = vec![add::tool_spec(), update::tool_spec(), work::apply_tool_spec(), work::tool_spec()];
  if downloads {
    tools.push(add::import_tool_spec());
  }
  tools.push(help::tool_spec(downloads));
  tools
}

pub(in super::super) fn needs_default_model(name: &str, arguments: &Value) -> bool {
  matches!(name, work::TOOL_NAME | work::APPLY_TOOL_NAME) && (arguments["action"] == "run" || arguments["run"] == true)
}

/// The caller owns the record of created work. A grant alone cannot establish
/// that a work item was created by this execution environment.
pub(in super::super) trait WorkHistory: Sync {
  fn record_work(&self, call_id: &str, ids: Vec<Uid>);
  fn created_work(&self) -> HashSet<Uid>;
}

/// Caller-supplied grants, model and optional creation history for one write.
pub(in super::super) struct WriteContext<'a> {
  /// The account default at approval time, for work items that don't select a model.
  pub default_model: Option<crate::query_configuration::ChatModelSelection>,
  pub store: Option<&'a Arc<ObjectStore>>,
  pub granted: &'a HashSet<Uid>,
  pub model: Option<&'a infusdk::item::work::WorkModel>,
  pub history: Option<(&'a dyn WorkHistory, &'a str)>,
}

impl<'a> From<&'a HashSet<Uid>> for WriteContext<'a> {
  fn from(granted: &'a HashSet<Uid>) -> Self {
    Self { granted, store: None, history: None, model: None, default_model: None }
  }
}

impl WriteContext<'_> {
  pub(super) fn record_work(&self, ids: Vec<Uid>) {
    if let Some((data, id)) = self.history {
      data.record_work(id, ids);
    }
  }

  pub(super) fn created_work(&self) -> HashSet<Uid> {
    self.history.map(|(data, _)| data.created_work()).unwrap_or_default()
  }
}

pub(in super::super) struct Writes<'a> {
  pub user_id: &'a Uid,
  pub scope: Option<&'a ResolvedScope>,
  pub context: WriteContext<'a>,
  pub downloader: Option<&'a Downloader>,
}

pub(in super::super) struct Preview {
  pub display: Value,
  pub rename_token: Option<String>,
}

impl Writes<'_> {
  pub fn preview(self, db: &Db, name: &str, arguments: &Value) -> Option<Preview> {
    let mut rename_token = None;
    let display = match name {
      add::TOOL_NAME => add::preview(db, self.user_id, self.scope, self.context.granted, add::parse_call(arguments)),
      add::IMPORT_TOOL_NAME => {
        add::preview(db, self.user_id, self.scope, self.context.granted, add::parse_import(arguments))
      }
      update::TOOL_NAME => {
        let mut result = update::preview(db, self.user_id, self.scope, self.context.granted, arguments);
        // Keep the scope token on the server. A failed preview must never
        // authorize a valid rename if the workspace changes before execution.
        if !arguments["changes"][0]["renameField"].is_null() {
          let token = result.as_object_mut().and_then(|map| map.remove("renameToken")).unwrap_or_default();
          rename_token = Some(token.as_str().unwrap_or_default().to_owned());
        }
        result
      }
      work::APPLY_TOOL_NAME | work::TOOL_NAME => {
        work::preview(db, self.user_id, self.scope, self.context, name, arguments)
      }
      _ => return None,
    };
    Some(Preview { display, rename_token })
  }

  /// The returned IDs are pages created or converted by this call. The host
  /// decides how to grant and record them. Only work tools may call enqueue.
  pub async fn execute(
    self,
    db: &Arc<tokio::sync::Mutex<Db>>,
    name: &str,
    arguments: &Value,
    approved_rename: Option<&str>,
    enqueue: impl AsyncFnOnce(Vec<Uid>) -> Result<usize, String>,
  ) -> (String, Vec<Uid>) {
    match name {
      add::TOOL_NAME => {
        add::run(db, self.context.store, None, self.user_id, self.scope, self.context, add::parse_call(arguments)).await
      }
      add::IMPORT_TOOL_NAME => {
        add::run(
          db,
          self.context.store,
          self.downloader,
          self.user_id,
          self.scope,
          self.context,
          add::parse_import(arguments),
        )
        .await
      }
      update::TOOL_NAME => {
        update::run_with_approval(db, self.user_id, self.scope, self.context.granted, arguments, approved_rename).await
      }
      work::APPLY_TOOL_NAME | work::TOOL_NAME => {
        let result = work::run(db, self.user_id, self.scope, self.context, name, arguments, enqueue).await;
        (result, vec![])
      }
      _ => (tool_error_json(&format!("Unknown tool '{name}'.")), vec![]),
    }
  }
}

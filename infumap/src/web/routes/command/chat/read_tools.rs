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

//! Scoped workspace tools. Search stays inside the selected scope. A direct read
//! can also see items explicitly granted by the caller. Neither requires a live session.

use super::*;

/// Results per page of the search tool. The model pages for more rather than choosing a size: a weak model does not
/// know how many it needs, and asks for the most it can.
const CHAT_SEARCH_TOOL_PAGE_SIZE: i64 = 10;

// Tool arguments accept what models commonly send besides the schema: a near-miss name, or a number as a string.

#[derive(Deserialize)]
pub(super) struct ChatSearchToolArguments {
  #[serde(alias = "query")]
  pub(super) text: Option<String>,
  within: Option<String>,
  #[serde(rename = "pageNum", alias = "page_num", default, deserialize_with = "lenient_i64")]
  pub(super) page_num: Option<i64>,
}

#[derive(Deserialize)]
pub(super) struct ChatFragmentToolArguments {
  link: Option<String>,
  #[serde(
    rename = "fragmentOrdinal",
    alias = "fragment_ordinal",
    alias = "ordinal",
    default,
    deserialize_with = "lenient_i64"
  )]
  pub(super) fragment_ordinal: Option<i64>,
  #[serde(rename = "blockLinks", alias = "block_links", default, deserialize_with = "lenient_bool")]
  pub(super) block_links: Option<bool>,
  /// The item's fields as an `infumap_update` change, instead of its text.
  #[serde(default, deserialize_with = "lenient_bool")]
  fields: Option<bool>,
  #[serde(default, deserialize_with = "lenient_bool")]
  inspect: Option<bool>,
}

/// true or false, given as a JSON boolean or as the string "true" or "false".
fn lenient_bool<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<bool>, D::Error> {
  match Option::<Value>::deserialize(deserializer)? {
    None | Some(Value::Null) => Ok(None),
    Some(Value::Bool(value)) => Ok(Some(value)),
    Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
      "true" => Ok(Some(true)),
      "false" => Ok(Some(false)),
      _ => Err(serde::de::Error::custom("expected true or false")),
    },
    Some(_) => Err(serde::de::Error::custom("expected true or false")),
  }
}

/// A whole number given as a JSON number, including `2.0`, or as a string such as `"2"`.
fn lenient_i64<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
  let whole = |number: f64| (number.fract() == 0.0).then_some(number as i64);
  match Option::<Value>::deserialize(deserializer)? {
    None | Some(Value::Null) => Some(None),
    Some(Value::Number(number)) => number.as_i64().or_else(|| number.as_f64().and_then(whole)).map(Some),
    Some(Value::String(text)) => text.trim().parse::<f64>().ok().and_then(whole).map(Some),
    Some(_) => None,
  }
  .ok_or_else(|| serde::de::Error::custom("expected a whole number"))
}

pub(super) fn search_tool_spec() -> OpenAiToolSpec {
  OpenAiToolSpec {
    tool_type: "function".to_owned(),
    function: OpenAiToolFunctionSpec {
      name: "infumap_search".to_owned(),
      description: "Search the user's Infumap workspace: item titles, document text and image descriptions. It is a \
        stemmed keyword search, not a semantic one: it matches any of the words, ranking items that match more of them \
        first. infumap:// links in results can be read with infumap_get_fragment."
        .to_owned(),
      parameters: serde_json::json!({
        "type": "object",
        "properties": {
          "text": {
            "type": "string",
            "description": "A few distinctive words; no quotes, Boolean operators or field syntax."
          },
          "within": {
            "type": ["string", "null"],
            "description": "A page or table link, to search only inside it, including items linked into it."
          },
          "pageNum": {
            "type": "integer",
            "minimum": 1,
            "description": "Page of 10 results, from 1."
          }
        },
        "required": ["text"],
        "additionalProperties": false
      }),
    },
  }
}

pub(super) fn get_fragment_tool_spec() -> OpenAiToolSpec {
  OpenAiToolSpec {
    tool_type: "function".to_owned(),
    function: OpenAiToolFunctionSpec {
      name: "infumap_get_fragment".to_owned(),
      description:
        "Read an Infumap item by its link. A document or image gives its extracted text, a note its text, and a page, \
        table, composite or group its items as lines with links; a page or table inside one is a single line, read by its \
        own link. An item shown through a link item is followed by the link item's own link, [↗ link](infumap://…). \
        Read a row for its attachments and a work item for its answer. Long items come in fragments, one per call."
          .to_owned(),
      parameters: serde_json::json!({
        "type": "object",
        "properties": {
          "link": {
            "type": "string",
            "description": "An infumap:// link from a message or a tool result."
          },
          "fragmentOrdinal": {
            "type": "integer",
            "minimum": 0,
            "description": "Fragment to start at, from 0 (the default); search results give the one holding a match."
          },
          "inspect": {
            "type": "boolean",
            "description": "On a recipe or work item, show its definition, model and shared recipe. A work item \
              also shows run status and up to ten sources per input. On a page, table or composite, list field counts \
              across direct children and attached recipes. Omits answers and row contents."
          },
          "blockLinks": {
            "type": "boolean",
            "description": "Also give each block of a document page or composite, each row of a table in one, and each \
              table cell or attachment shown as text (a note, a rating), its own link: [↗](infumap://…) at the end of the \
              block or cell, or [↗ table] / [↗ composite] at the start of a table or composite. For citing or pointing \
              at one block or cell. Fragments are the same either way. Off by default."
          }
        },
        "required": ["link"],
        "additionalProperties": false
      }),
    },
  }
}

pub(in crate::web::routes::command) fn specs() -> Vec<OpenAiToolSpec> {
  vec![search_tool_spec(), get_fragment_tool_spec()]
}

/// The read ids let work items track sources discovered during a run.
/// Search stays inside the scope. A direct read can also use an explicit grant.
pub(in crate::web::routes::command) async fn execute(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  granted: Option<&HashSet<Uid>>,
  call: &OpenAiToolCall,
) -> InfuResult<(String, Vec<Uid>)> {
  let mut reads = Vec::new();
  let text = match call.function.name.as_str() {
    "infumap_search" => search(db, user_id, scope, call, &mut reads).await?,
    "infumap_get_fragment" => get_fragment(db, user_id, scope, granted, call, &mut reads).await?,
    _ => return Err("Unknown Infumap read tool.".into()),
  };
  Ok((text, reads))
}

async fn search(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  tool_call: &OpenAiToolCall,
  reads: &mut Vec<Uid>,
) -> InfuResult<String> {
  let arguments = match tool_call_arguments_value(tool_call) {
    Ok(arguments) => arguments,
    Err(e) => return Ok(tool_error_json(&e.to_string())),
  };
  let arguments: ChatSearchToolArguments = match serde_json::from_value(arguments) {
    Ok(arguments) => arguments,
    Err(e) => return Ok(tool_error_json(&format!("Could not parse infumap_search tool arguments: {}", e))),
  };

  let search_text = arguments.text.unwrap_or_default().trim().to_owned();
  if search_text.is_empty() {
    return Ok(tool_error_json("infumap_search tool argument 'text' is required."));
  }

  let page_num = arguments.page_num.map(|page_num| page_num.max(1));
  let page_id =
    match arguments.within.as_deref().map(str::trim).filter(|within| !within.is_empty() && *within != "null") {
      None => None,
      Some(within) => match item_id_argument(within) {
        Some(page_id) => Some(page_id),
        None => return Ok(tool_error_json("infumap_search tool argument 'within' must be a page or table link.")),
      },
    };
  // Searching within a page outside the scope would find nothing, which reads as "not there"; say why instead.
  if let Some(page_id) = &page_id {
    let db = db.lock().await;
    let access = container_fragments::Access { user_id, scope, granted: None };
    let in_scope = db.item.get(page_id).ok().and_then(|item| access.content(&db, item)).is_some()
      || container_fragments::group_members(&db, &access, page_id).is_some();
    if !in_scope {
      return Ok(unreadable_item_error(&db, user_id, scope, page_id));
    }
  }
  let search_request = search::SearchRequest {
    page_id,
    text: search_text.clone(),
    num_results: CHAT_SEARCH_TOOL_PAGE_SIZE,
    page_num,
    // The run's resolved scope is passed separately.
    scope: ScopeRef::Everything,
    exclude_chats: false,
  };

  match search::run_lexical_search(db, search_request, user_id, scope).await {
    Ok(response) => {
      let item_ids = response.results.iter().filter_map(|result| result.path.last()).map(|item| item.id.clone());
      let item_ids = item_ids.collect::<Vec<_>>();
      let access = container_fragments::Access { user_id, scope, granted: None };
      let listings = container_fragments::hit_listings(db, &access, &item_ids, &search_text).await;
      *reads = item_ids;
      Ok(search_results::search_results_text(&response, &listings, page_num.unwrap_or(1) as usize))
    }
    Err(e) => Ok(tool_error_json(&format!("infumap_search failed: {}", e))),
  }
}

async fn get_fragment(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
  granted: Option<&HashSet<Uid>>,
  tool_call: &OpenAiToolCall,
  reads: &mut Vec<Uid>,
) -> InfuResult<String> {
  let arguments = match tool_call_arguments_value(tool_call) {
    Ok(arguments) => arguments,
    Err(e) => return Ok(tool_error_json(&e.to_string())),
  };
  let arguments: ChatFragmentToolArguments = match serde_json::from_value(arguments) {
    Ok(arguments) => arguments,
    Err(e) => return Ok(tool_error_json(&format!("Could not parse infumap_get_fragment tool arguments: {}", e))),
  };

  let item_id = match arguments.link.as_deref().and_then(item_id_argument) {
    Some(item_id) => item_id,
    None => return Ok(tool_error_json("infumap_get_fragment tool argument 'link' must be an item's infumap:// link.")),
  };
  let first = match arguments.fragment_ordinal {
    None => 0,
    Some(ordinal) if ordinal >= 0 => ordinal as usize,
    Some(_) => {
      return Ok(tool_error_json("infumap_get_fragment tool argument 'fragmentOrdinal' must be non-negative."));
    }
  };

  let block_links = arguments.block_links.unwrap_or(false);
  let inspect = arguments.inspect.unwrap_or(false);
  if inspect && arguments.fields.unwrap_or(false) {
    return Ok(tool_error_json("Use inspect or fields separately."));
  }

  enum Source {
    Container,
    Group,
    Text(Vec<String>),
    Stored,
  }
  let access = container_fragments::Access { user_id, scope, granted };
  // The item with this id, not a link's target: a link item's fields are its own.
  if arguments.fields.unwrap_or(false) {
    let db = db.lock().await;
    let Some(item) = db.item.get(&item_id).ok().filter(|item| access.can_read(&db, item)) else {
      return Ok(unreadable_item_error(&db, user_id, scope, &item_id));
    };
    reads.push(item.id.clone());
    return Ok(match update::item_fields(&db, item) {
      Some(fields) => format!("<fields>\n{fields}\n</fields>"),
      None => tool_error_json("This item has no properties that infumap_update can set."),
    });
  }
  let (content_id, item_heading, data_dir, source, field, work_heading) = {
    let db = db.lock().await;
    // A group is not an item; its id reads as its members.
    if db.item.get(&item_id).is_err()
      && let Some((_, members)) = container_fragments::group_members(&db, &access, &item_id)
    {
      if inspect {
        return Ok(tool_error_json("A group has no fields of its own. Inspect its page or table instead."));
      }
      reads.extend(members.iter().map(|item| item.id.clone()));
      (item_id.clone(), None, db.item.data_dir().to_owned(), Source::Group, None, None)
    } else {
      // A link reads as its target.
      let placement = db.item.get(&item_id).ok().filter(|item| access.can_read(&db, item));
      let Some(content) = placement.and_then(|item| access.content(&db, item)) else {
        return Ok(unreadable_item_error(&db, user_id, scope, &item_id));
      };
      // Container answers have their own headers. Keep the work item's link and state on every fragment.
      // Note and rating answers already have both in item_heading.
      let (content, work_heading) = match container_fragments::work_reads_as_answer(&db, content) {
        Some(answer) if !inspect => (answer, Some(container_fragments::work_heading(&db, &access, content))),
        // A link can also point straight at an answer or a block inside it.
        _ => {
          let heading = super::super::work_items::answer_holder(&db, content)
            .filter(|work| access.can_read(&db, work))
            .map(|work| container_fragments::work_heading(&db, &access, work));
          (content, heading)
        }
      };
      // A page listed on a granted page may be outside the chat's access, even for field counts.
      let container = is_container_item_type(content.item_type);
      if container && !access.can_read_contents(&db, content) {
        return Ok(unreadable_item_error(&db, user_id, scope, &item_id));
      }
      let source = if inspect {
        match content.item_type {
          ItemType::Work => Source::Text(inspect::work(&db, &access, content)),
          _ if container => match inspect::inventory(&db, &access, content) {
            Ok(fragments) => Source::Text(fragments),
            Err(_) => return Ok(tool_error_json("Could not inspect these fields. Try a smaller container.")),
          },
          _ => return Ok(tool_error_json("Inspect a work item, recipe, page, table or composite.")),
        }
      } else if container {
        Source::Container
      } else if content.item_type == ItemType::Note {
        Source::Text(container_fragments::note_fragments(content))
      } else if content.item_type == ItemType::Work {
        Source::Text(container_fragments::work_fragments_with_access(&db, &access, content))
      } else if is_data_item_type(content.item_type) || content.item_type == ItemType::Search {
        Source::Stored
      } else {
        return Ok(tool_error_json("This item has no readable text."));
      };
      reads.push(item_id.clone());
      let item_heading = if inspect {
        let label = if container { "field inventory" } else { "work settings" };
        Some((format!("{} ({label})", item_link(content)), String::new()))
      } else if matches!(source, Source::Container) {
        None
      } else {
        Some(container_fragments::item_heading(&db, &access, content))
      };
      (
        content.id.clone(),
        item_heading,
        db.item.data_dir().to_owned(),
        source,
        placement.and_then(|item| item.field.clone()),
        work_heading,
      )
    }
  };

  // Container fragments are complete by construction and carry their headers. Note and stored fragments are given
  // the same kind of header here, and stored fragments are clamped as before.
  let (heading, location, records, headed, clamped) = match source {
    source @ (Source::Container | Source::Group) => {
      let fragments = match source {
        Source::Group => container_fragments::group_fragments(db, &access, &content_id, block_links).await,
        _ => container_fragments::container_fragments(db, &access, &content_id, block_links).await,
      };
      match fragments {
        Ok(fragments) => {
          let texts = fragments.fragments.into_iter().map(|fragment| fragment.text).collect::<Vec<_>>();
          (String::new(), String::new(), computed_fragment_records(texts), true, false)
        }
        Err(e) => return Ok(tool_error_json(&e.to_string())),
      }
    }
    Source::Text(texts) => {
      let (heading, location) = item_heading.unwrap_or_default();
      (heading, location, computed_fragment_records(texts), false, false)
    }
    Source::Stored => match crate::ai::fragment::read_item_fragments(&data_dir, user_id, &content_id).await {
      Ok(fragments) => {
        let (heading, location) = item_heading.unwrap_or_default();
        (heading, location, fragments.records, false, true)
      }
      Err(_) if crate::ai::fragment_indexing::pdf_search_pending(user_id, &content_id) => {
        return Ok(tool_error_json("Updating search. The new PDF fragments are not available yet."));
      }
      Err(e) => {
        let metadata = crate::ai::fragment::read_item_fragment_metadata(&data_dir, user_id, &content_id).await;
        return Ok(tool_error_json(&match metadata {
          Ok(None) => "This item has no readable text yet.".to_owned(),
          _ => format!("Could not read item fragments: {}", e),
        }));
      }
    },
  };

  let fragment_count = records.iter().map(|record| record.ordinal + 1).max().unwrap_or(0);
  if fragment_count == 0 {
    return Ok(tool_error_json("This item has no readable text."));
  }
  if first >= fragment_count {
    return Ok(tool_error_json(&format!(
      "fragmentOrdinal {first} is out of range; this item has {fragment_count} fragment{}, ordinals 0 to {}.",
      if fragment_count == 1 { "" } else { "s" },
      fragment_count - 1
    )));
  }
  let Some(record) = records.into_iter().find(|record| record.ordinal == first) else {
    return Ok(tool_error_json(&format!("Fragment {first} of this item could not be read.")));
  };
  let mut text = if headed {
    record.text
  } else {
    let mut text =
      format!("{heading}{location}{}", container_fragments::fragment_position(record.ordinal, fragment_count - 1));
    match (record.page_start, record.page_end) {
      (Some(start), Some(end)) if start != end => text.push_str(&format!(" · pages {start}–{end}")),
      (Some(page), _) | (None, Some(page)) => text.push_str(&format!(" · page {page}")),
      (None, None) => {}
    }
    text.push('\n');
    let (body, truncated) =
      if clamped { clamp_text_chars(&record.text, CHAT_FRAGMENT_TOOL_DEFAULT_MAX_CHARS) } else { (record.text, false) };
    text.push_str(&body);
    if truncated {
      text.push_str(&format!("{FRAGMENT_CUT_MARKER}{CHAT_FRAGMENT_TOOL_DEFAULT_MAX_CHARS} characters)"));
    }
    text
  };

  if let Some(heading) = work_heading {
    text.insert_str(0, &format!("{heading} — "));
  }
  if let Some(field) = field {
    text.insert_str(0, &container_fragments::field_label(&field));
  }

  // An item read on its own shows its attachments as its listing does, after the header, so a note holding a page is
  // seen to hold it.
  if !inspect && let Some(line) = container_fragments::attached_line(db, &access, &content_id, block_links).await {
    let header_end = text.find('\n').unwrap_or(text.len());
    text.insert_str(header_end, &format!("\n{line}"));
  }
  // Tags mark where the fragment, header included, starts and ends, since its text is anything the user wrote. The
  // more line follows them, so it reads as the tool's, not the item's.
  let text = text.replace(FRAGMENT_CLOSE_TAG, "<\\/fragment>");
  let mut result = format!("{FRAGMENT_OPEN_TAG}\n{text}\n{FRAGMENT_CLOSE_TAG}");
  if first + 1 < fragment_count {
    let lead = if inspect { INSPECT_MORE_LINE } else { FRAGMENT_MORE_LINE };
    result.push_str(&more_line(lead, first + 1));
  }
  Ok(result)
}

fn computed_fragment_records(texts: Vec<String>) -> Vec<crate::ai::fragment::ItemFragmentRecord> {
  texts
    .into_iter()
    .enumerate()
    .map(|(ordinal, text)| crate::ai::fragment::ItemFragmentRecord { ordinal, text, page_start: None, page_end: None })
    .collect()
}

/// What a tool says of an item it can't read: that it is outside the chat's scope, when the user could read it
/// without the scope, so the model stops trying it and knows why; else that it was not found. Not found also stands
/// for an item the user can't read at all, so an error never tells that one exists.
fn unreadable_item_error(db: &Db, user_id: &str, scope: Option<&ResolvedScope>, item_id: &Uid) -> String {
  let unscoped = container_fragments::Access { user_id, scope: None, granted: None };
  let readable = db.item.get(item_id).ok().and_then(|item| unscoped.content(db, item)).is_some()
    || container_fragments::group_members(db, &unscoped, item_id).is_some();
  match scope.filter(|_| readable).and_then(scope_name) {
    Some(scope) => tool_error_json(&format!(
      "This item is outside this chat's scope, {scope}, so the tools cannot read it. The user can attach it to a \
      message, or send one from its page."
    )),
    None => tool_error_json("Item was not found."),
  }
}

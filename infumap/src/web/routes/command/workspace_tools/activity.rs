// Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later

//! Tool summaries and previews shared by interactive and background runs.
use super::*;

const TOOL_SUMMARY_QUERY_MAX_CHARS: usize = 80;
const TOOL_SUMMARY_TITLE_COUNT: usize = 3;
fn json_object_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
  value.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

pub(in super::super) fn tool_finished_activity(name: &str, arguments: &Value, result_json: &str) -> (String, Value) {
  if matches!(name, add::TOOL_NAME | add::IMPORT_TOOL_NAME) {
    return add::activity(result_json);
  }
  if name == update::TOOL_NAME {
    return update::activity(result_json);
  }
  if matches!(name, work::TOOL_NAME | work::APPLY_TOOL_NAME) {
    return work::activity(result_json);
  }
  let parsed = serde_json::from_str::<Value>(result_json).ok();
  if let Some(error) = parsed.as_ref().and_then(|value| json_object_str(value, "error")).map(str::to_owned) {
    return (error.clone(), serde_json::json!({ "error": error }));
  }

  match name {
    read::SEARCH => search_tool_activity(arguments, result_json),
    read::GET_FRAGMENT => get_fragment_tool_activity(result_json),
    help::TOOL_NAME => {
      let topic = json_object_str(arguments, "topic").unwrap_or("writing");
      (format!("Read Infumap help on {topic}"), serde_json::json!({ "topic": topic }))
    }
    "web_search" => web_search_tool_activity(arguments, parsed.as_ref()),
    "web_fetch" => fetch_page_tool_activity(parsed.as_ref()),
    _ => ("Completed".to_owned(), parsed.unwrap_or_else(|| serde_json::json!({ "text": result_json }))),
  }
}

fn search_tool_activity(arguments: &Value, result: &str) -> (String, Value) {
  let query = json_object_str(arguments, "text").or_else(|| json_object_str(arguments, "query")).unwrap_or("");
  let (lines, has_more) = search::result_lines(result);
  let result_count = lines.len();
  let titles = lines.iter().map(|line| search::result_line_title(line)).take(TOOL_SUMMARY_TITLE_COUNT);
  let titles = titles.collect::<Vec<_>>();

  let mut summary = String::new();
  if !query.is_empty() {
    let (clipped_query, _) = clamp_text_chars(query, TOOL_SUMMARY_QUERY_MAX_CHARS);
    summary.push('"');
    summary.push_str(&clipped_query);
    summary.push_str("\" · ");
  }
  summary.push_str(&format!("{result_count} result{}", if result_count == 1 { "" } else { "s" }));
  if !titles.is_empty() {
    summary.push_str(" · ");
    summary.push_str(&titles.join(", "));
  }
  if has_more {
    summary.push_str(" · more");
  }

  (summary, serde_json::json!({ "results": lines, "hasMore": has_more }))
}

fn web_search_tool_activity(arguments: &Value, parsed: Option<&Value>) -> (String, Value) {
  let query = json_object_str(arguments, "query").or_else(|| json_object_str(arguments, "text")).unwrap_or("");
  let results = parsed.and_then(|value| value.get("results")).and_then(Value::as_array);
  let result_count = results.map(Vec::len).unwrap_or(0);
  let titles: Vec<&str> = results
    .iter()
    .flat_map(|arr| arr.iter())
    .filter_map(|result| json_object_str(result, "title"))
    .take(TOOL_SUMMARY_TITLE_COUNT)
    .collect();

  let mut summary = String::new();
  if !query.is_empty() {
    let (clipped_query, _) = clamp_text_chars(query, TOOL_SUMMARY_QUERY_MAX_CHARS);
    summary.push('"');
    summary.push_str(&clipped_query);
    summary.push_str("\" · ");
  }
  summary.push_str(&format!("{result_count} result{}", if result_count == 1 { "" } else { "s" }));
  if !titles.is_empty() {
    summary.push_str(" · ");
    summary.push_str(&titles.join(", "));
  }

  let preview_results = results
    .iter()
    .flat_map(|arr| arr.iter())
    .map(|result| {
      let mut preview = serde_json::json!({
        "title": result.get("title").cloned().unwrap_or(Value::Null),
        "url": result.get("url").cloned().unwrap_or(Value::Null),
      });
      if let Some(snippet) = json_object_str(result, "snippet") {
        preview["snippet"] = Value::String(snippet.to_owned());
      }
      preview
    })
    .collect::<Vec<_>>();

  (summary, serde_json::json!({ "results": preview_results }))
}

fn fetch_page_tool_activity(parsed: Option<&Value>) -> (String, Value) {
  let Some(parsed) = parsed else {
    return ("Completed".to_owned(), serde_json::json!({}));
  };

  let url = json_object_str(parsed, "finalUrl").or_else(|| json_object_str(parsed, "url")).unwrap_or("");
  let truncated = parsed.get("truncated").and_then(Value::as_bool).unwrap_or(false);
  let host_changed = parsed.get("hostChanged").and_then(Value::as_bool).unwrap_or(false);
  let text = parsed.get("text").and_then(Value::as_str).unwrap_or("");

  let mut summary = String::new();
  if !url.is_empty() {
    let (clipped_url, _) = clamp_text_chars(url, TOOL_SUMMARY_QUERY_MAX_CHARS);
    summary.push_str(&clipped_url);
    summary.push_str(" · ");
  }
  if host_changed {
    summary.push_str("host changed · ");
  }
  if truncated {
    summary.push_str("truncated");
  } else {
    summary.push_str("fetched");
  }

  (
    summary,
    serde_json::json!({
      "url": parsed.get("url").cloned().unwrap_or(Value::Null),
      "finalUrl": parsed.get("finalUrl").cloned().unwrap_or(Value::Null),
      "truncated": truncated,
      "hostChanged": host_changed,
      "text": text,
    }),
  )
}

/// The header of an infumap_get_fragment result's fragment.
fn fragment_result_header(result: &str) -> &str {
  let mut lines = result.lines().skip_while(|line| *line == FRAGMENT_OPEN_TAG);
  lines.next().unwrap_or("")
}

/// The fragment an infumap_get_fragment result read and the item's last ordinal, from its header.
/// An item read in one fragment has no position in its header.
pub(in super::super) fn fragment_result_position(result: &str) -> (usize, usize) {
  let position = fragment_result_header(result).rsplit_once(" · fragment ").and_then(|(_, position)| {
    let (ordinal, last) = position.split_once(" of 0–")?;
    Some((ordinal.parse().ok()?, last.split(' ').next()?.parse().ok()?))
  });
  position.unwrap_or((0, 0))
}

/// The target of the first Markdown link in `text`, as an item id. Labels escape their brackets, so the first "]("
/// ends the first label.
fn first_link_item_id(text: &str) -> Option<Uid> {
  let (_, rest) = text.split_once("](")?;
  item_id_argument(rest.split(')').next()?)
}

/// The activity line of a read, and its preview: the text, with the item and fragment read for the chat's context
/// list, which shows what the model has seen.
fn get_fragment_tool_activity(result: &str) -> (String, Value) {
  // A read with "fields" is a change, not a fragment: there is no title or position to show.
  if let Some(fields) = result.strip_prefix("<fields>\n").and_then(|rest| rest.strip_suffix("\n</fields>")) {
    let count =
      serde_json::from_str::<Value>(fields).ok().and_then(|change| change["set"].as_object().map(|set| set.len()));
    let summary = match count {
      Some(1) => "1 property read".to_owned(),
      Some(n) => format!("{n} properties read"),
      None => "Properties read".to_owned(),
    };
    return (summary, serde_json::json!({ "text": result }));
  }
  let (ordinal, last) = fragment_result_position(result);
  let header = fragment_result_header(result);
  let mut preview = serde_json::json!({ "text": result, "fragment": ordinal, "lastFragment": last });
  if let Some(item_id) = first_link_item_id(header) {
    preview["itemId"] = Value::String(item_id);
  }
  if let Some(title) = first_link_label(header) {
    preview["title"] = Value::String(title);
  }
  let mut summary = String::new();
  if let Some(title) = first_link_label(header) {
    let (clipped_title, _) = clamp_text_chars(&title, TOOL_SUMMARY_QUERY_MAX_CHARS);
    summary.push_str(&format!("\"{clipped_title}\" · "));
  }
  if last > 0 {
    summary.push_str(&format!("fragment {ordinal} of 0–{last} · "));
  }
  summary.push_str(&format!("{} chars", result.chars().count()));
  if result.contains(FRAGMENT_CUT_MARKER) {
    summary.push_str(", truncated");
  }
  (summary, preview)
}

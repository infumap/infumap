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

//! search tool results as one line each.
//!
//! A line is the hit's location, outermost first, then the hit. Titles above the page or table listing the hit are
//! plain text. From that container down every item is a link, so infumap_get_fragment can read any of them, and the
//! container says which of its fragments lists the hit when that is past the first. A group the hit is in follows
//! its page, and a page linked from elsewhere is followed by where. The hit is a linked label
//! saying what it is, or a table row with its cells. A document hit ends with its best matching sentence and that
//! sentence's fragment ordinal.

use super::container_fragments::HitListing;
use super::*;
use crate::web::routes::command::search::{SearchFragmentMatch, SearchPathElement, SearchResponse, SearchResult};

use super::super::search as lexical;
use super::read::{lenient_i64, unreadable_item_error};
use crate::ai::fragment::ITEM_TITLE_SOURCE_KIND;
use std::collections::{HashMap, HashSet};

/// Results per page of the search tool. The model pages for more rather than choosing a size: a weak model does not
/// know how many it needs, and asks for the most it can.
const SEARCH_TOOL_PAGE_SIZE: i64 = 10;

#[derive(Deserialize)]
struct SearchToolArguments {
  #[serde(alias = "query")]
  text: Option<String>,
  within: Option<String>,
  #[serde(rename = "pageNum", alias = "page_num", default, deserialize_with = "lenient_i64")]
  page_num: Option<i64>,
}

pub(in crate::web::routes::command) fn search_tool_spec() -> OpenAiToolSpec {
  OpenAiToolSpec {
    tool_type: "function".to_owned(),
    function: OpenAiToolFunctionSpec {
      name: read::SEARCH.to_owned(),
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

pub(super) async fn execute(
  db: &Arc<tokio::sync::Mutex<Db>>,
  user_id: &str,
  scope: Option<&ResolvedScope>,
  arguments: &Value,
  reads: &mut Vec<Uid>,
) -> InfuResult<String> {
  let arguments = match SearchToolArguments::deserialize(arguments) {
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
    let access = Access { user_id, scope, granted: None };
    let in_scope = db.item.get(page_id).ok().and_then(|item| access.content(&db, item)).is_some()
      || container_fragments::group_members(&db, &access, page_id).is_some();
    if !in_scope {
      return Ok(unreadable_item_error(&db, user_id, scope, page_id));
    }
  }
  let search_request = lexical::SearchRequest {
    page_id,
    text: search_text.clone(),
    num_results: SEARCH_TOOL_PAGE_SIZE,
    page_num,
    // The run's resolved scope is passed separately.
    scope: ScopeRef::Everything,
  };

  match lexical::run_lexical_search(db, search_request, &user_id.to_owned(), scope).await {
    Ok(response) => {
      let item_ids = response.results.iter().filter_map(|result| result.path.last()).map(|item| item.id.clone());
      let item_ids = item_ids.collect::<Vec<_>>();
      let access = Access { user_id, scope, granted: None };
      let listings = container_fragments::hit_listings(db, &access, &item_ids, &search_text).await;
      *reads = item_ids;
      Ok(search_results_text(&response, &listings, page_num.unwrap_or(1) as usize))
    }
    Err(e) => Ok(tool_error_json(&format!("infumap_search failed: {}", e))),
  }
}

const LOCATION_TITLE_MAX_CHARS: usize = 60;
const LOCATION_SEPARATOR: &str = " › ";
const SNIPPET_SEPARATOR: &str = " — fragment ";
const NO_RESULTS: &str = "No results.";

/// The tool result: a line per result, then the next page to ask for when there are more. Results with the same
/// line, such as a table row and one of its cells, are given once.
pub(super) fn search_results_text(
  response: &SearchResponse,
  listings: &HashMap<Uid, HitListing>,
  page_num: usize,
) -> String {
  let mut seen = HashSet::new();
  let results = response
    .results
    .iter()
    .filter_map(|result| result_line(result, listings))
    .filter(|line| seen.insert(line.clone()))
    .collect::<Vec<_>>();
  let mut text = if results.is_empty() { NO_RESULTS.to_owned() } else { results.join("\n") };
  if response.has_more {
    text.push_str(&more_line(SEARCH_MORE_LINE, page_num + 1));
  }
  text
}

/// The result lines of a search's tool result, and whether it has more pages.
pub(super) fn result_lines(text: &str) -> (Vec<&str>, bool) {
  let (results, next_page) = split_more_line(text, SEARCH_MORE_LINE);
  let lines = results.lines().filter(|line| !line.trim().is_empty() && *line != NO_RESULTS);
  (lines.collect(), next_page.is_some())
}

fn result_line(result: &SearchResult, listings: &HashMap<Uid, HitListing>) -> Option<String> {
  let hit = result.path.last()?;
  let listing = listings.get(&hit.id);
  // The listing's text stands for its subject and anything below it on the path.
  let subject = listing
    .and_then(|listing| result.path.iter().rposition(|element| element.id == listing.subject_id))
    .unwrap_or(result.path.len() - 1);
  let ancestors = &result.path[..subject];
  let container = listing.and_then(|listing| {
    let container_id = listing.container_id.as_ref()?;
    let index = ancestors.iter().position(|element| &element.id == container_id)?;
    Some((index, listing.container_fragment))
  });
  let mut parts = ancestors
    .iter()
    .enumerate()
    .map(|(index, element)| {
      // An attachment step says so, or a note holding a page reads as a folder.
      let mark = listing.and_then(|listing| listing.ancestor_marks.get(&element.id)).cloned().unwrap_or_default();
      let part = match container {
        Some((container, fragment)) if index >= container => {
          let link = format!("{}{}", element_link(element), mark.suffix);
          if index == container && fragment > 0 { format!("{link} (fragment {fragment})") } else { link }
        }
        _ => format!("{}{}", location_label(element), mark.suffix),
      };
      // A page linked from elsewhere says so where it is named, since that may be what places the hit in context.
      let backlinks = listing.and_then(|listing| listing.ancestor_backlinks.get(&element.id));
      format!("{}{part}{}", mark.prefix, backlinks.map_or("", String::as_str))
    })
    .collect::<Vec<_>>();
  // A group is not an item on the path; it sits between its page and the member holding the hit.
  if let (Some((container, _)), Some(group_id)) = (container, listing.and_then(|listing| listing.group_id.as_ref())) {
    parts.insert(container + 1, format!("[group](infumap://{group_id})"));
  }
  parts.push(listing.map_or_else(|| element_link(hit), |listing| listing.text.clone()));
  let mut line = parts.join(LOCATION_SEPARATOR);
  if let Some(fragment_match) = document_match(result).filter(|fragment_match| !fragment_match.snippet.is_empty()) {
    line.push_str(&format!("{SNIPPET_SEPARATOR}{}: …{}…", fragment_match.fragment_ordinal, fragment_match.snippet));
  }
  Some(line)
}

/// The best match in the hit's document text. A title match repeats the title, and its ordinal is the title
/// index's, which infumap_get_fragment cannot read.
fn document_match(result: &SearchResult) -> Option<&SearchFragmentMatch> {
  std::iter::once(&result.fragment_match)
    .flatten()
    .chain(&result.additional_fragment_matches)
    .find(|fragment_match| fragment_match.source_kind != ITEM_TITLE_SOURCE_KIND)
}

fn element_link(element: &SearchPathElement) -> String {
  format!("[{}](infumap://{})", location_label(element).replace('[', "\\[").replace(']', "\\]"), element.id)
}

/// A title on one line, cut to fit, or what the item is when untitled. Composites have no titles.
fn location_label(element: &SearchPathElement) -> String {
  let title = element.title.as_deref().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
  if element.item_type == ItemType::Composite.as_str() {
    "composite".to_owned()
  } else if title.is_empty() {
    format!("untitled {}", element.item_type)
  } else {
    let (clamped, truncated) = clamp_text_chars(&title, LOCATION_TITLE_MAX_CHARS);
    if truncated { format!("{}…", clamped.trim_end()) } else { clamped }
  }
}

/// The hit's label in a result line, for activity summaries: the first link label after the location, skipping a
/// prefix such as a calendar date, or the text after the location when the hit is not a link.
pub(super) fn result_line_title(line: &str) -> String {
  let line = line.split(SNIPPET_SEPARATOR).next().unwrap_or(line);
  let own = line.rsplit(LOCATION_SEPARATOR).next().unwrap_or(line);
  first_link_label(own).unwrap_or_else(|| own.to_owned())
}

#[cfg(test)]
mod tests {
  use super::*;
  #[test]
  fn search_accepts_query_and_string_page_numbers() {
    let search = serde_json::from_value::<SearchToolArguments>(
      serde_json::json!({ "query": "acme", "numResults": 5, "pageNum": "2" }),
    )
    .unwrap();
    assert_eq!((search.text.as_deref(), search.page_num), (Some("acme"), Some(2)), "numResults is ignored");
  }

  fn element(item_type: &str, title: &str, id: &str) -> SearchPathElement {
    SearchPathElement { item_type: item_type.to_owned(), title: Some(title.to_owned()), id: id.to_owned() }
  }

  fn fragment_match(fragment_ordinal: usize, source_kind: &str) -> SearchFragmentMatch {
    SearchFragmentMatch {
      fragment_ordinal,
      source_kind: source_kind.to_owned(),
      lexical_score: Some(2.0),
      score: 0.5,
      text: "... the match ... another ...".to_owned(),
      text_truncated: false,
      page_start: Some(4),
      page_end: None,
      snippet: "the match".to_owned(),
    }
  }

  fn result(path: Vec<SearchPathElement>, matches: Vec<SearchFragmentMatch>) -> SearchResult {
    let mut matches = matches.into_iter();
    SearchResult {
      path,
      score: 1.0,
      stats: None,
      fragment_match: matches.next(),
      additional_fragment_matches: matches.collect(),
    }
  }

  fn listing(container_id: Option<&str>, container_fragment: usize, subject_id: &str, text: &str) -> HitListing {
    HitListing {
      container_id: container_id.map(str::to_owned),
      container_fragment,
      group_id: None,
      subject_id: subject_id.to_owned(),
      text: text.to_owned(),
      ancestor_backlinks: HashMap::new(),
      ancestor_marks: HashMap::new(),
    }
  }

  #[test]
  fn results_link_from_the_listing_container_down() {
    let trip = vec![element("page", "root", "r"), element("page", "my trips", "m"), element("page", "malaysia", "p")];
    let in_composite = [trip.clone(), vec![element("composite", "", "c"), element("note", "Cocktails ", "n")]].concat();
    let report = [trip.clone(), vec![element("file", "report.pdf", "f")]].concat();
    let table = vec![element("page", "Home", "h"), element("table", "Tasks [2026]", "t")];
    let row = [table.clone(), vec![element("note", "Acme", "a")]].concat();
    let cell = [row.clone(), vec![element("note", "Active", "s")]].concat();
    let gone = [trip.clone(), vec![element("note", "", "g")]].concat();
    let title_match = || fragment_match(1_000_000_000, ITEM_TITLE_SOURCE_KIND);
    let response = SearchResponse {
      results: vec![
        result(in_composite, vec![title_match()]),
        result(report, vec![title_match(), fragment_match(7, "pdf_markdown")]),
        result(row, Vec::new()),
        result(cell, Vec::new()),
        result(gone, Vec::new()),
      ],
      has_more: true,
    };
    let row_text = "[Acme](infumap://a) | Active";
    let listings = HashMap::from([
      ("n".to_owned(), listing(Some("p"), 0, "n", "[Cocktails](infumap://n)")),
      (
        "f".to_owned(),
        HitListing {
          group_id: Some("g1".to_owned()),
          ancestor_backlinks: HashMap::from([
            ("m".to_owned(), " (also linked from [index](infumap://i))".to_owned()),
            ("p".to_owned(), " (also linked from [plans](infumap://l))".to_owned()),
          ]),
          ..listing(Some("p"), 0, "f", "[report.pdf](infumap://f) (file, application/pdf, 9 fragments)")
        },
      ),
      ("a".to_owned(), listing(Some("t"), 3, "a", row_text)),
      ("s".to_owned(), listing(Some("t"), 3, "a", row_text)),
    ]);

    let text = search_results_text(&response, &listings, 2);
    assert_eq!(
      text,
      "root › my trips › [malaysia](infumap://p) › [composite](infumap://c) › [Cocktails](infumap://n)\n\
       root › my trips (also linked from [index](infumap://i)) › [malaysia](infumap://p) (also linked from \
       [plans](infumap://l)) › [group](infumap://g1) › [report.pdf](infumap://f) (file, application/pdf, \
       9 fragments) — fragment 7: …the match…\n\
       Home › [Tasks \\[2026\\]](infumap://t) (fragment 3) › [Acme](infumap://a) | Active\n\
       root › my trips › malaysia › [untitled note](infumap://g)\n\
       \n\
       For more results, call infumap_search again with the same arguments and pageNum 3.",
      "a cell hit is shown as its row, which is given once"
    );
    let (lines, has_more) = result_lines(&text);
    assert_eq!((lines.len(), has_more), (4, true));
    assert_eq!(
      result_lines(&search_results_text(&SearchResponse { results: Vec::new(), has_more: false }, &listings, 1)),
      (Vec::new(), false)
    );

    let titles = lines.iter().map(|line| result_line_title(line));
    assert_eq!(titles.collect::<Vec<_>>(), ["Cocktails", "report.pdf", "Acme", "untitled note"]);
    assert_eq!(result_line_title("Home › [a \\] b](infumap://x)"), "a ] b");
    let calendar =
      "Home › [Calendar](infumap://c) › 2026-01-03 Sat: [dentist](infumap://d) · attached: [x](infumap://x)";
    assert_eq!(result_line_title(calendar), "dentist", "a calendar date before the link is skipped");
  }

  #[test]
  fn an_attachment_result_carries_its_own_snippet() {
    use super::super::container_fragments::PathMark;
    let path = vec![
      element("page", "Home", "h"),
      element("page", "Reports", "r"),
      element("file", "booking.pdf", "b"),
      element("file", "folio.pdf", "f"),
    ];
    let response =
      SearchResponse { results: vec![result(path, vec![fragment_match(0, "pdf_markdown")])], has_more: false };
    let mut folio =
      listing(Some("r"), 0, "f", "attached: [folio.pdf](infumap://f) (file, application/pdf, 1 fragment)");
    folio.ancestor_marks = HashMap::from([
      ("b".to_owned(), PathMark { prefix: "", suffix: " (file)".to_owned() }),
      ("f".to_owned(), PathMark { prefix: "attached: ", suffix: String::new() }),
    ]);
    let listings = HashMap::from([("f".to_owned(), folio)]);
    assert_eq!(
      search_results_text(&response, &listings, 1),
      "Home › [Reports](infumap://r) › [booking.pdf](infumap://b) (file) › attached: [folio.pdf](infumap://f) (file, \
       application/pdf, 1 fragment) — fragment 0: …the match…"
    );
  }
}

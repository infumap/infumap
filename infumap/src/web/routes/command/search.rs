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

use super::scope::{Descendants, ResolvedScope, readable, resolve_content, resolve_scope_ref, subtree_item_ids};
use super::*;
use crate::query_configuration::ScopeRef;

const SEARCH_RRF_K: f64 = 60.0;
const SEARCH_TITLE_LEXICAL_WEIGHT: f64 = 1.35;
const SEARCH_FRAGMENT_LEXICAL_WEIGHT: f64 = 1.15;
// The first fusion window covers a full web page (60 items) and its lookahead.
const SEARCH_FIRST_WINDOW: usize = 64;
const SEARCH_CANDIDATE_OVERFETCH: usize = 50;
const SEARCH_LEXICAL_FRAGMENT_MULTIPLIER: usize = 4;
const SEARCH_LEXICAL_MATCHES_PER_RESULT: usize = 2;
const SEARCH_FRAGMENT_MATCH_MAX_CHARS: usize = 1250;
const SEARCH_MATCH_SNIPPET_MAX_SENTENCES: usize = 3;
const SEARCH_MATCH_SNIPPET_MAX_SENTENCE_CHARS: usize = 220;
const SEARCH_MATCH_SNIPPET_CONTEXT_BEFORE_CHARS: usize = 70;
const SEARCH_MATCH_SNIPPET_BOUNDARY_SLOP_CHARS: usize = 20;
const SEARCH_BM25_SCORE_SATURATION: f32 = 4.0;
const SEARCH_SNIPPET_ELLIPSIS: &str = "...";
const PDF_CATALOG_OMITTED_LABELS: [&str; 3] = ["document", "context", "section"];
const SEARCH_SNIPPET_STOP_WORDS: [&str; 32] = [
  "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "has", "he", "her", "his", "in", "is", "it", "its",
  "of", "on", "or", "she", "that", "the", "their", "this", "to", "was", "were", "with", "you", "your",
];

/// Search command request. Of a query's configuration, search uses only the scope.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchRequest {
  pub page_id: Option<Uid>,
  pub text: String,
  pub num_results: i64,
  pub page_num: Option<i64>,
  /// Command scope; chat tools resolve their scope once per run and pass it to run_lexical_search.
  pub scope: ScopeRef,
}

/// Which items a search may return.
enum SearchBounds {
  /// Readable items under this item. Used for unrestricted searches of the home page tree.
  UnderRoot(Uid),
  /// Exactly these items. Used when a page or scope restricts the search.
  Items(Vec<Uid>),
}

impl SearchBounds {
  fn root_id(&self) -> Option<&Uid> {
    match self {
      SearchBounds::UnderRoot(root_id) => Some(root_id),
      SearchBounds::Items(_) => None,
    }
  }

  fn allowed_item_ids(&self) -> Option<&[Uid]> {
    match self {
      SearchBounds::UnderRoot(_) => None,
      SearchBounds::Items(item_ids) => Some(item_ids),
    }
  }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SearchPathElement {
  #[serde(rename = "itemType")]
  pub item_type: String,
  pub title: Option<String>,
  pub id: Uid,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SearchResult {
  #[serde(rename = "path")]
  pub path: Vec<SearchPathElement>,
  pub score: f32,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub stats: Option<SearchResultStats>,
  #[serde(rename = "fragmentMatch", skip_serializing_if = "Option::is_none")]
  pub fragment_match: Option<SearchFragmentMatch>,
  #[serde(rename = "additionalFragmentMatches", skip_serializing_if = "Vec::is_empty")]
  pub additional_fragment_matches: Vec<SearchFragmentMatch>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SearchResultStats {
  #[serde(rename = "totalChildren")]
  pub total_children: usize,
  #[serde(rename = "imageFileChildren")]
  pub image_file_children: usize,
  #[serde(rename = "totalBytes")]
  pub total_bytes: i64,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SearchFragmentMatch {
  #[serde(rename = "fragmentOrdinal")]
  pub fragment_ordinal: usize,
  #[serde(rename = "sourceKind")]
  pub source_kind: String,
  #[serde(rename = "lexicalScore", skip_serializing_if = "Option::is_none")]
  pub lexical_score: Option<f32>,
  pub score: f32,
  pub text: String,
  #[serde(rename = "textTruncated")]
  pub text_truncated: bool,
  #[serde(rename = "pageStart", skip_serializing_if = "Option::is_none")]
  pub page_start: Option<usize>,
  #[serde(rename = "pageEnd", skip_serializing_if = "Option::is_none")]
  pub page_end: Option<usize>,
  /// The best matching sentence, cut around the first query word, for the chat tool's one-line results.
  #[serde(skip)]
  pub snippet: String,
}

#[derive(Serialize)]
pub struct SearchResponse {
  pub results: Vec<SearchResult>,
  #[serde(rename = "hasMore")]
  pub has_more: bool,
}

pub(super) async fn handle_search(
  db: &Arc<tokio::sync::Mutex<Db>>,
  json_data: &str,
  session_maybe: &Option<Session>,
) -> InfuResult<Option<String>> {
  let session = match session_maybe {
    None => return Err("Sessionless search not supported".into()),
    Some(s) => s,
  };

  let request: SearchRequest =
    serde_json::from_str(json_data).map_err(|e| format!("could not parse json_data {json_data}: {e}"))?;
  if let ScopeRef::Collection { id } | ScopeRef::EverythingExcept { id } = &request.scope
    && !is_uid(id)
  {
    return Err("Invalid collection ID.".into());
  }
  let response = run_search(db, request, session).await?;
  let serialized_results = serde_json::to_string(&response)?;

  debug!("Executed 'search' command for user '{}'.", session.user_id);

  Ok(Some(serialized_results))
}

pub(super) async fn run_search(
  db: &Arc<tokio::sync::Mutex<Db>>,
  request: SearchRequest,
  session: &Session,
) -> InfuResult<SearchResponse> {
  let search_text = request.text.to_lowercase();

  let start_result = if let Some(page_num) = request.page_num { (page_num - 1) * request.num_results } else { 0 };
  let end_result = start_result + request.num_results + 1;

  let results = match (&request.page_id, &request.scope) {
    (Some(page_id), ScopeRef::Everything) => {
      let mut db = db.lock().await;
      let started = Instant::now();
      let result =
        search_exact_paginated(&mut db, &search_text, page_id.clone(), &session.user_id, start_result, end_result);
      record_search_backend_metrics("exact", started, &result);
      result?
    }
    (page_id, scope) => {
      // An unavailable collection resolves to a scope covering nothing, so search returns no hits rather than
      // failing: the scope control already says it is unavailable.
      let scope = match scope {
        ScopeRef::Everything => None,
        scope => Some(resolve_scope_ref(&*db.lock().await, &session.user_id, scope)?),
      };
      let (data_dir, bounds) =
        resolve_search_bounds(db, page_id.as_ref(), scope.as_ref(), false, &session.user_id).await?;
      indexed_search_results(db, &data_dir, &session.user_id, &bounds, &request.text, start_result, end_result).await?
    }
  };

  Ok(search_response_from_results(results, request.num_results))
}

pub(super) async fn run_lexical_search(
  db: &Arc<tokio::sync::Mutex<Db>>,
  request: SearchRequest,
  user_id: &Uid,
  scope: Option<&ResolvedScope>,
) -> InfuResult<SearchResponse> {
  let start_result = if let Some(page_num) = request.page_num { (page_num - 1) * request.num_results } else { 0 };
  let end_result = start_result + request.num_results + 1;
  // The chat reads a page with its linked items, so searching within it covers them too.
  let (data_dir, bounds) = resolve_search_bounds(db, request.page_id.as_ref(), scope, true, user_id).await?;

  let results =
    indexed_search_results(db, &data_dir, user_id, &bounds, &request.text, start_result, end_result).await?;

  Ok(search_response_from_results(results, request.num_results))
}

async fn resolve_search_bounds(
  db: &Arc<tokio::sync::Mutex<Db>>,
  page_id: Option<&Uid>,
  scope: Option<&ResolvedScope>,
  with_linked_items: bool,
  user_id: &Uid,
) -> InfuResult<(String, SearchBounds)> {
  let db = db.lock().await;
  let started = Instant::now();
  let bounds = search_bounds(&db, page_id, scope, with_linked_items, user_id)?;
  if let SearchBounds::Items(item_ids) = &bounds {
    debug!("Resolved search bounds for user '{}' to {} item(s) in {:?}.", user_id, item_ids.len(), started.elapsed());
  }
  Ok((db.item.data_dir().to_owned(), bounds))
}

/// With `with_linked_items`, a page restriction also covers the items linked into the page; see
/// page_subtree_item_ids.
fn search_bounds(
  db: &Db,
  page_id: Option<&Uid>,
  scope: Option<&ResolvedScope>,
  with_linked_items: bool,
  user_id: &Uid,
) -> InfuResult<SearchBounds> {
  Ok(match (page_id, scope) {
    (None, None) => {
      let user = db.user.get(user_id).ok_or(format!("Unknown user '{}'.", user_id))?;
      SearchBounds::UnderRoot(user.home_page_id.clone())
    }
    (Some(page_id), None) => SearchBounds::Items(page_subtree_item_ids(db, page_id, with_linked_items, user_id)?),
    (None, Some(scope)) => SearchBounds::Items(scope.allowed_item_ids(db, user_id)?),
    (Some(page_id), Some(scope)) => {
      let mut item_ids = page_subtree_item_ids(db, page_id, with_linked_items, user_id)?;
      item_ids.retain(|item_id| db.item.get(item_id).is_ok_and(|item| scope.contains(db, item)));
      SearchBounds::Items(item_ids)
    }
  })
}

/// The page and everything under it. With `with_linked_items`, also the targets of the links anywhere under it, with
/// their attachments: items the page shows through links. A linked page's own contents are not added, since a link
/// can point anywhere, such as to the home page.
fn page_subtree_item_ids(
  db: &Db,
  search_root_id: &Uid,
  with_linked_items: bool,
  user_id: &Uid,
) -> InfuResult<Vec<Uid>> {
  let search_root = db.item.get(search_root_id).map_err(|_| "Search scope was not found.")?;
  if !readable(search_root, user_id) {
    return Err("Search scope was not found.".into());
  }

  let mut item_ids =
    subtree_item_ids(db, vec![search_root_id.clone()], &HashSet::new(), user_id, Descendants::ChildrenAndAttachments)?;
  if with_linked_items {
    let mut linked = Vec::new();
    for item_id in &item_ids {
      let item = db.item.get(item_id)?;
      if item.item_type != ItemType::Link {
        continue;
      }
      let Some(target) = resolve_content(db, item, user_id) else {
        continue;
      };
      linked.push(target.id.clone());
      linked.extend(
        db.item
          .get_attachments(&target.id)?
          .into_iter()
          .filter(|item| readable(item, user_id))
          .map(|item| item.id.clone()),
      );
    }
    item_ids.extend(linked);
    item_ids.sort();
    item_ids.dedup();
  }
  Ok(item_ids)
}

/// A query matches any of its words. Results are fetched in tiers, items matching all the words first, then those
/// matching one fewer, and so on, each tier in the usual ranking. A query that matches only the rarest word in a
/// short note therefore cannot push out items matching more of the words, and pages never overlap across tiers.
/// Scores are scaled by the share of words matched, so a lower tier never scores above a higher one.
///
/// Words in an item's context, its parent's title, count toward the words it matches but cannot match it alone (see
/// `MatchedWords`). Within a tier, items whose parent is not searched are then also found by their context alone,
/// scored between the tier and the next.
async fn indexed_search_results(
  db: &Arc<tokio::sync::Mutex<Db>>,
  data_dir: &str,
  user_id: &Uid,
  bounds: &SearchBounds,
  search_text: &str,
  start_result: i64,
  end_result: i64,
) -> InfuResult<Vec<SearchResult>> {
  let start = usize::try_from(start_result.max(0)).unwrap_or(usize::MAX);
  let wanted = usize::try_from(end_result.max(0)).unwrap_or(usize::MAX);
  if start >= wanted {
    return Ok(Vec::new());
  }
  let word_count = natural_text_word_count(search_text).max(1);
  let context_only_bounds = context_only_search_bounds(db, bounds).await;

  let mut results = Vec::new();
  let mut found = HashSet::new();
  'tiers: for min_matching_words in (1..=word_count).rev() {
    let share = min_matching_words as f32 / word_count as f32;
    let mut sub_tiers = vec![(bounds, MatchedWords::Own, share)];
    if let Some(context_only_bounds) = &context_only_bounds {
      sub_tiers.push((context_only_bounds, MatchedWords::ContextOnly, share - 0.5 / word_count as f32));
    }
    for (bounds, matched, share) in sub_tiers {
      // A deeper match in the second index can lift an item to the top of the fused ranking.
      // Replay the same windows for every page, keeping each prefix fixed before widening.
      // The page boundary only decides when to stop, never which candidates compete.
      let previous_tiers = found.len();
      let mut window = SEARCH_FIRST_WINDOW;
      let mut score_ceiling = share;
      loop {
        // Lower tiers can match every item from the earlier tiers again.
        let window_end = previous_tiers.saturating_add(window);
        let limit = window_end.saturating_add(SEARCH_CANDIDATE_OVERFETCH);
        let (titles, fragments) =
          tier_search_results(db, data_dir, user_id, bounds, min_matching_words, matched, search_text, limit).await;
        let truncated = titles.truncated || fragments.truncated;
        for mut result in mix_search_results(titles.results, fragments.results) {
          if !search_result_item_id(&result).is_some_and(|item_id| found.insert(item_id)) {
            continue;
          }
          // A newly promoted result still follows the prefix already returned.
          score_ceiling = (result.score * share).min(score_ceiling);
          if found.len() > start {
            result.score = score_ceiling;
            results.push(result);
          }
          if found.len() >= wanted {
            break 'tiers;
          }
          if truncated && found.len() >= window_end {
            break;
          }
        }
        if !truncated {
          break;
        }
        window = window.checked_mul(2).ok_or("Search result limit is too large.")?;
      }
    }
  }
  Ok(results)
}

/// The searched items that are found by their context alone: those whose parent is not searched. Any other item
/// whose context matches has a parent that matches the same words in its own title, and the parent is found instead
/// of all it holds. Under a root every parent is searched, so there are none.
async fn context_only_search_bounds(db: &Arc<tokio::sync::Mutex<Db>>, bounds: &SearchBounds) -> Option<SearchBounds> {
  let SearchBounds::Items(item_ids) = bounds else {
    return None;
  };
  let db = db.lock().await;
  let searched = item_ids.iter().collect::<HashSet<_>>();
  let item_ids = item_ids
    .iter()
    .filter(|item_id| {
      db.item
        .get(item_id)
        .is_ok_and(|item| item.parent_id.as_ref().is_none_or(|parent_id| !searched.contains(parent_id)))
    })
    .cloned()
    .collect::<Vec<_>>();
  (!item_ids.is_empty()).then_some(SearchBounds::Items(item_ids))
}

#[derive(Default)]
struct SearchCandidates {
  results: Vec<SearchResult>,
  // Check the raw hit limit too. Filtering or grouping many fragments of one item can
  // leave a short page even when the index still has more matching items.
  truncated: bool,
}

/// One query mode's title and fragment results. A failing index is logged and contributes nothing.
async fn tier_search_results(
  db: &Arc<tokio::sync::Mutex<Db>>,
  data_dir: &str,
  user_id: &Uid,
  bounds: &SearchBounds,
  min_matching_words: usize,
  matched: MatchedWords,
  search_text: &str,
  limit: usize,
) -> (SearchCandidates, SearchCandidates) {
  let title_results =
    match title_lexical_search_results(db, data_dir, user_id, bounds, min_matching_words, matched, search_text, limit)
      .await
    {
      Ok(results) => results,
      Err(e) => {
        warn!("Title lexical search failed for user '{}'; falling back without title lexical results: {}", user_id, e);
        SearchCandidates::default()
      }
    };
  let search_fragment_results = match search_fragment_lexical_search_results(
    db,
    data_dir,
    user_id,
    bounds,
    min_matching_words,
    matched,
    search_text,
    limit,
  )
  .await
  {
    Ok(results) => results,
    Err(e) => {
      warn!(
        "Search fragment lexical search failed for user '{}'; falling back without search fragment results: {}",
        user_id, e
      );
      SearchCandidates::default()
    }
  };
  (title_results, search_fragment_results)
}

fn search_response_from_results(mut results: Vec<SearchResult>, num_results: i64) -> SearchResponse {
  let has_more = results.len() > num_results as usize;
  if has_more {
    results.truncate(num_results as usize);
  }
  SearchResponse { results, has_more }
}

fn search_exact_paginated(
  db: &mut MutexGuard<'_, Db>,
  search_text: &str,
  page_id: Uid,
  user_id: &Uid,
  start_result: i64,
  end_result: i64,
) -> InfuResult<Vec<SearchResult>> {
  let mut results: Vec<SearchResult> = vec![];
  let mut current_path: Vec<SearchPathElement> = vec![];
  let mut current_result = 0;
  search_recursive(
    db,
    search_text,
    page_id,
    user_id,
    start_result,
    end_result,
    &mut current_path,
    &mut results,
    &mut current_result,
  )?;
  Ok(results)
}

fn record_search_backend_metrics<T>(backend: &'static str, started: Instant, result: &InfuResult<T>) {
  METRIC_SEARCH_BACKEND_DURATION_SECONDS.with_label_values(&[backend]).observe(started.elapsed().as_secs_f64());
  if result.is_err() {
    METRIC_SEARCH_BACKEND_FAILURES_TOTAL.with_label_values(&[backend]).inc();
  }
}

async fn title_lexical_search_results(
  db: &Arc<tokio::sync::Mutex<Db>>,
  data_dir: &str,
  user_id: &Uid,
  bounds: &SearchBounds,
  min_matching_words: usize,
  matched: MatchedWords,
  search_text: &str,
  limit: usize,
) -> InfuResult<SearchCandidates> {
  let started = Instant::now();
  let result =
    title_lexical_search_results_inner(db, data_dir, user_id, bounds, min_matching_words, matched, search_text, limit)
      .await;
  record_search_backend_metrics("title", started, &result);
  result
}

async fn title_lexical_search_results_inner(
  db: &Arc<tokio::sync::Mutex<Db>>,
  data_dir: &str,
  user_id: &Uid,
  bounds: &SearchBounds,
  min_matching_words: usize,
  matched: MatchedWords,
  search_text: &str,
  limit: usize,
) -> InfuResult<SearchCandidates> {
  if limit == 0 || search_text.trim().is_empty() {
    return Ok(SearchCandidates::default());
  }

  if !user_item_title_lexical_index_exists(data_dir, user_id).await? {
    return Ok(SearchCandidates::default());
  }

  let title_index = open_user_item_title_lexical_index(data_dir, user_id)?;
  let Some(index_status) = title_index.rebuild_status().await? else {
    return Ok(SearchCandidates::default());
  };
  if !index_status.complete {
    return Ok(SearchCandidates::default());
  }

  let title_hits =
    title_index.search(search_text, limit, bounds.allowed_item_ids(), min_matching_words, matched).await?;
  let truncated = title_hits.len() == limit;
  if !title_hits.is_empty() {
    debug!(
      "Title lexical search top hits for user '{}': {}",
      user_id,
      title_hits
        .iter()
        .take(8)
        .map(|hit| format!("{}:{}@{:.6}", hit.item_id, hit.ordinal, hit.score))
        .collect::<Vec<_>>()
        .join(", ")
    );
  }

  let mut results = Vec::new();
  let db = db.lock().await;
  for hit in title_hits {
    if results.len() >= limit {
      break;
    }
    if let Some(mut result) = search_result_path_for_item(&db, &hit.item_id, user_id, bounds.root_id())? {
      let mut match_result = search_fragment_match_for_lexical_hit(&hit, search_text);
      let exact_title_score = result
        .path
        .last()
        .and_then(|element| element.title.as_deref())
        .map(|title| exact_title_search_score(title, search_text))
        .unwrap_or(0.0);
      match_result.score = match_result.score.max(exact_title_score);
      result.score = match_result.score;
      result.fragment_match = Some(match_result);
      results.push(result);
    }
  }
  Ok(SearchCandidates { results, truncated })
}

async fn search_fragment_lexical_search_results(
  db: &Arc<tokio::sync::Mutex<Db>>,
  data_dir: &str,
  user_id: &Uid,
  bounds: &SearchBounds,
  min_matching_words: usize,
  matched: MatchedWords,
  search_text: &str,
  limit: usize,
) -> InfuResult<SearchCandidates> {
  let started = Instant::now();
  let result = search_fragment_lexical_search_results_inner(
    db,
    data_dir,
    user_id,
    bounds,
    min_matching_words,
    matched,
    search_text,
    limit,
  )
  .await;
  record_search_backend_metrics("lexical", started, &result);
  result
}

async fn search_fragment_lexical_search_results_inner(
  db: &Arc<tokio::sync::Mutex<Db>>,
  data_dir: &str,
  user_id: &Uid,
  bounds: &SearchBounds,
  min_matching_words: usize,
  matched: MatchedWords,
  search_text: &str,
  limit: usize,
) -> InfuResult<SearchCandidates> {
  if limit == 0 || search_text.trim().is_empty() {
    return Ok(SearchCandidates::default());
  }

  if !user_document_fragment_lexical_index_exists(data_dir, user_id).await? {
    return Ok(SearchCandidates::default());
  }

  let lexical_index = open_user_document_fragment_lexical_index(data_dir, user_id)?;
  let Some(index_status) = lexical_index.rebuild_status().await? else {
    return Ok(SearchCandidates::default());
  };
  if !index_status.complete {
    return Ok(SearchCandidates::default());
  }

  let fragment_limit = limit.saturating_mul(SEARCH_LEXICAL_FRAGMENT_MULTIPLIER).max(limit);
  // If a PDF was published while the query was running, even the entire
  // replacement batch might already have finished. Repeat with a fresh
  // reader and exclusions. Publication holds Db when changing the revision.
  let (db, mut fragment_hits) = loop {
    let (revision, excluded) = crate::ai::fragment_indexing::pending_pdf_ids(user_id);
    let hits = lexical_index
      .clone()
      .excluding(excluded)
      .search(search_text, fragment_limit, bounds.allowed_item_ids(), min_matching_words, matched)
      .await?;
    let guard = db.lock().await;
    if revision == crate::ai::fragment_indexing::pdf_publication_revision(user_id) {
      break (guard, hits);
    }
  };
  let mut truncated = fragment_hits.len() == fragment_limit;
  fragment_hits.retain(|hit| hit.source_kind != ITEM_TITLE_SOURCE_KIND);
  if !fragment_hits.is_empty() {
    debug!(
      "Search fragment lexical search top hits for user '{}': {}",
      user_id,
      fragment_hits
        .iter()
        .take(8)
        .map(|hit| format!("{}:{}@{:.6}", hit.item_id, hit.ordinal, hit.score))
        .collect::<Vec<_>>()
        .join(", ")
    );
  }
  let fragment_hit_groups = select_top_lexical_fragment_hits_per_item(fragment_hits, SEARCH_LEXICAL_MATCHES_PER_RESULT);

  let mut results = Vec::new();
  for hits in fragment_hit_groups {
    if results.len() >= limit {
      truncated = true;
      break;
    }
    let Some(best_hit) = hits.first() else {
      continue;
    };
    if let Some(mut result) = search_result_path_for_item(&db, &best_hit.item_id, user_id, bounds.root_id())? {
      let mut matches = hits.iter().map(|hit| search_fragment_match_for_lexical_hit(hit, search_text));
      result.score = bm25_score_to_search_score(best_hit.score);
      result.fragment_match = matches.next();
      result.additional_fragment_matches = matches.collect();
      results.push(result);
    }
  }
  Ok(SearchCandidates { results, truncated })
}

fn select_top_lexical_fragment_hits_per_item(
  fragment_hits: Vec<FragmentLexicalHit>,
  max_hits_per_item: usize,
) -> Vec<Vec<FragmentLexicalHit>> {
  if max_hits_per_item == 0 {
    return Vec::new();
  }

  let mut hits_by_item = HashMap::<String, Vec<FragmentLexicalHit>>::new();
  for hit in fragment_hits {
    hits_by_item.entry(hit.item_id.clone()).or_default().push(hit);
  }

  let mut hit_groups = hits_by_item
    .into_values()
    .map(|mut hits| {
      hits.sort_by(|a, b| {
        b.score.total_cmp(&a.score).then_with(|| a.item_id.cmp(&b.item_id)).then_with(|| a.ordinal.cmp(&b.ordinal))
      });
      hits.truncate(max_hits_per_item);
      hits
    })
    .collect::<Vec<_>>();
  hit_groups.sort_by(|a, b| {
    let a = a.first();
    let b = b.first();
    match (a, b) {
      (Some(a), Some(b)) => {
        b.score.total_cmp(&a.score).then_with(|| a.item_id.cmp(&b.item_id)).then_with(|| a.ordinal.cmp(&b.ordinal))
      }
      (None, Some(_)) => std::cmp::Ordering::Greater,
      (Some(_), None) => std::cmp::Ordering::Less,
      (None, None) => std::cmp::Ordering::Equal,
    }
  });
  hit_groups.into_iter().filter(|hits| !hits.is_empty()).collect()
}

fn search_result_path_for_item(
  db: &MutexGuard<'_, Db>,
  item_id: &Uid,
  user_id: &Uid,
  root_id_maybe: Option<&Uid>,
) -> InfuResult<Option<SearchResult>> {
  // Removal is batched, so suppress stale hits immediately, including searches scoped to trash.
  if db.item.get(item_id).is_ok_and(|item| crate::ai::search_eligibility::is_in_trash(db, item)) {
    return Ok(None);
  }
  let Some(path) = item_path(db, item_id, user_id)? else {
    return Ok(None);
  };
  if let Some(root_id) = root_id_maybe {
    // The Chats page is a separate root. Default home search includes its conversations without
    // exposing its configuration pages or changing an explicit page restriction.
    let default_chat = db.user.get(user_id).is_some_and(|user| &user.home_page_id == root_id)
      && db.item.get(item_id).is_ok_and(|item| super::scope::is_query_chat(db, item));
    if !search_result_is_under_root_path(&path, root_id) && !default_chat {
      return Ok(None);
    }
  }
  let shown_id = path.last().map_or(item_id, |element| &element.id);
  let stats = search_result_stats_for_item(db, db.item.get(shown_id)?)?;
  Ok(Some(SearchResult { path, score: 0.0, stats, fragment_match: None, additional_fragment_matches: Vec::new() }))
}

/// The path from a root page down to the item, inclusive. None if the item or one of the items
/// above it is missing or unreadable. An item in a work item's answer is shown as the work
/// item, as the answer is drawn through it: the path ends there, so hits on the answer and on what is in it are one
/// result, and a link picked from them points at the work item rather than inside an answer, where links can't.
pub(super) fn item_path(db: &Db, item_id: &Uid, user_id: &Uid) -> InfuResult<Option<Vec<SearchPathElement>>> {
  let mut path = Vec::new();
  let mut current_id = item_id.clone();
  let mut seen = HashSet::new();

  loop {
    if !seen.insert(current_id.clone()) {
      return Err(format!("Cycle detected while building path for item '{}'.", item_id).into());
    }
    let item = match db.item.get(&current_id) {
      Ok(item) => item,
      Err(_) => return Ok(None),
    };
    if !readable(item, user_id) {
      return Ok(None);
    }
    path.push(SearchPathElement {
      item_type: item.item_type.as_str().to_owned(),
      title: item.title.clone(),
      id: item.id.clone(),
    });

    let Some(parent_id) = item.parent_id.clone() else {
      break;
    };
    current_id = parent_id;
  }

  path.reverse();
  if let Some(work) = path.iter().position(|element| element.item_type == ItemType::Work.as_str()) {
    path.truncate(work + 1);
  }
  Ok(Some(path))
}

fn search_result_stats_for_item(db: &Db, item: &Item) -> InfuResult<Option<SearchResultStats>> {
  if !is_container_item_type(item.item_type) {
    return Ok(None);
  }

  let children = db.item.get_children(&item.id)?;
  let mut stats = SearchResultStats { total_children: children.len(), image_file_children: 0, total_bytes: 0 };

  for child in children {
    if is_image_item(child) || is_data_item_type(child.item_type) {
      stats.image_file_children += 1;
      stats.total_bytes = stats.total_bytes.saturating_add(child.file_size_bytes.unwrap_or(0).max(0));
    }
  }

  Ok(Some(stats))
}

fn search_result_is_under_root_path(path: &[SearchPathElement], search_root_id: &Uid) -> bool {
  path.iter().any(|element| &element.id == search_root_id)
}

#[derive(Clone)]
struct SearchMergeCandidate {
  result: SearchResult,
  rank_score: f64,
  best_rank: usize,
}

fn mix_search_results(
  title_results: Vec<SearchResult>,
  search_fragment_results: Vec<SearchResult>,
) -> Vec<SearchResult> {
  let mut candidates: HashMap<Uid, SearchMergeCandidate> = HashMap::new();

  add_ranked_search_results(&mut candidates, title_results, SEARCH_TITLE_LEXICAL_WEIGHT);
  add_ranked_search_results(&mut candidates, search_fragment_results, SEARCH_FRAGMENT_LEXICAL_WEIGHT);

  let mut candidates = candidates.into_values().collect::<Vec<_>>();
  candidates.sort_by(|a, b| {
    b.rank_score
      .partial_cmp(&a.rank_score)
      .unwrap_or(std::cmp::Ordering::Equal)
      .then_with(|| a.best_rank.cmp(&b.best_rank))
      .then_with(|| search_result_item_id(&a.result).cmp(&search_result_item_id(&b.result)))
  });
  let max_rank_score = candidates.first().map(|candidate| candidate.rank_score).unwrap_or(0.0);
  candidates
    .into_iter()
    .map(|mut candidate| {
      candidate.result.score = merged_rank_score_to_search_score(candidate.rank_score, max_rank_score);
      candidate.result
    })
    .collect()
}

fn add_ranked_search_results(
  candidates: &mut HashMap<Uid, SearchMergeCandidate>,
  results: Vec<SearchResult>,
  weight: f64,
) {
  use std::collections::hash_map::Entry;

  for (rank, result) in results.into_iter().enumerate() {
    let Some(item_id) = search_result_item_id(&result) else {
      continue;
    };
    let rank_score = weight / (SEARCH_RRF_K + rank as f64 + 1.0);
    let entry = match candidates.entry(item_id) {
      Entry::Vacant(slot) => {
        slot.insert(SearchMergeCandidate { result, rank_score, best_rank: rank });
        continue;
      }
      Entry::Occupied(slot) => slot.into_mut(),
    };
    entry.rank_score += rank_score;
    if rank < entry.best_rank {
      entry.best_rank = rank;
      entry.result = result;
    } else if entry.result.fragment_match.as_ref().is_some_and(|m| m.source_kind == ITEM_TITLE_SOURCE_KIND)
      && entry.result.additional_fragment_matches.is_empty()
      && let Some(hit) = result.fragment_match
      && hit.source_kind != ITEM_TITLE_SOURCE_KIND
    {
      // Titles are merged first. Keep the best document group even when the title wins or ties.
      entry.result.additional_fragment_matches.push(hit);
      entry.result.additional_fragment_matches.extend(result.additional_fragment_matches);
    }
  }
}

fn search_result_item_id(result: &SearchResult) -> Option<Uid> {
  result.path.last().map(|element| element.id.clone())
}

fn clamp_search_score(score: f32) -> f32 {
  if score.is_finite() { score.clamp(0.0, 1.0) } else { 0.0 }
}

fn merged_rank_score_to_search_score(rank_score: f64, max_rank_score: f64) -> f32 {
  if !rank_score.is_finite() || !max_rank_score.is_finite() || rank_score <= 0.0 || max_rank_score <= 0.0 {
    return 0.0;
  }
  clamp_search_score((rank_score / max_rank_score) as f32)
}

fn bm25_score_to_search_score(score: f32) -> f32 {
  if score <= 0.0 {
    return 0.0;
  }
  clamp_search_score(score / (score + SEARCH_BM25_SCORE_SATURATION))
}

pub(super) fn exact_title_search_score(title: &str, search_text: &str) -> f32 {
  let query = search_text.trim().to_lowercase();
  if query.is_empty() {
    return 0.0;
  }

  let title = title.trim().to_lowercase();
  if title == query {
    return 1.0;
  }
  if title.split_whitespace().any(|term| term == query) {
    return 0.95;
  }
  if title.starts_with(&query) {
    return 0.9;
  }

  let title_chars = title.chars().count().max(1) as f32;
  let query_chars = query.chars().count() as f32;
  clamp_search_score(0.65 + 0.25 * (query_chars / title_chars).min(1.0)).min(0.89)
}

fn search_fragment_match_for_lexical_hit(hit: &FragmentLexicalHit, search_text: &str) -> SearchFragmentMatch {
  let (text, text_truncated, snippet) =
    search_match_excerpt(&hit.source_kind, &hit.text, search_text, SEARCH_FRAGMENT_MATCH_MAX_CHARS);
  SearchFragmentMatch {
    fragment_ordinal: hit.ordinal,
    source_kind: hit.source_kind.clone(),
    lexical_score: Some(hit.score),
    score: bm25_score_to_search_score(hit.score),
    text,
    text_truncated,
    page_start: hit.page_start,
    page_end: hit.page_end,
    snippet,
  }
}

/// Up to a few matching sentences, at most `max_chars` and whether they were cut, and the first of them alone.
fn search_match_excerpt(source_kind: &str, text: &str, search_text: &str, max_chars: usize) -> (String, bool, String) {
  let display_text = fragment_display_text(source_kind, text);
  if display_text.is_empty() {
    return (String::new(), false, String::new());
  }

  let query_terms = normalized_search_terms(search_text);
  let sentence_candidates = split_sentence_segments(&display_text);
  let mut selected_sentences = sentence_candidates
    .iter()
    .filter(|sentence| sentence_matches_query_terms(sentence, &query_terms))
    .take(SEARCH_MATCH_SNIPPET_MAX_SENTENCES)
    .cloned()
    .collect::<Vec<_>>();

  if selected_sentences.is_empty() {
    selected_sentences = sentence_candidates.into_iter().take(SEARCH_MATCH_SNIPPET_MAX_SENTENCES).collect();
  }

  let selected_windows = selected_sentences
    .iter()
    .map(|sentence| search_snippet_sentence_window(sentence, &query_terms))
    .filter(|sentence| !sentence.is_empty())
    .collect::<Vec<_>>();

  let excerpt = ellipsis_sentence_excerpt(&selected_windows);
  let (excerpt, truncated) = clamp_text_chars(&excerpt, max_chars);
  (excerpt, truncated, selected_windows.into_iter().next().unwrap_or_default())
}

fn fragment_display_text(source_kind: &str, text: &str) -> String {
  let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
  let display_lines = if is_markdown_document_source_kind(source_kind) {
    lines.filter(|line| !is_pdf_catalog_omitted_line(line)).collect::<Vec<_>>()
  } else {
    lines.collect::<Vec<_>>()
  };
  display_lines.join("\n")
}

fn is_pdf_catalog_omitted_line(line: &str) -> bool {
  let Some((label, _)) = line.split_once(':') else {
    return false;
  };
  PDF_CATALOG_OMITTED_LABELS.iter().any(|omitted| label.trim().eq_ignore_ascii_case(omitted))
}

fn split_sentence_segments(text: &str) -> Vec<String> {
  let mut segments = Vec::new();
  let mut start = 0;
  let mut chars = text.char_indices().peekable();
  while let Some((idx, ch)) = chars.next() {
    if ch == '\n' {
      push_sentence_segment(&mut segments, &text[start..idx]);
      start = idx + ch.len_utf8();
      continue;
    }
    let is_sentence_end = matches!(ch, '.' | '!' | '?')
      && chars
        .peek()
        .map(|(_, next_ch)| next_ch.is_whitespace() || matches!(next_ch, '"' | '\'' | ')' | ']'))
        .unwrap_or(true);
    if is_sentence_end {
      let end = idx + ch.len_utf8();
      push_sentence_segment(&mut segments, &text[start..end]);
      start = end;
    }
  }
  if start < text.len() {
    push_sentence_segment(&mut segments, &text[start..]);
  }
  if segments.is_empty() {
    push_sentence_segment(&mut segments, text);
  }
  segments
}

fn push_sentence_segment(segments: &mut Vec<String>, segment: &str) {
  let cleaned = trim_snippet_sentence_punctuation(&collapse_whitespace(segment));
  if !cleaned.is_empty() {
    segments.push(cleaned);
  }
}

fn trim_snippet_sentence_punctuation(segment: &str) -> String {
  segment.trim_end_matches(['.', '!', '?']).trim_end().to_owned()
}

fn ellipsis_sentence_excerpt(sentences: &[String]) -> String {
  if sentences.is_empty() {
    return String::new();
  }
  format!(
    "{} {} {}",
    SEARCH_SNIPPET_ELLIPSIS,
    sentences.join(&format!(" {} ", SEARCH_SNIPPET_ELLIPSIS)),
    SEARCH_SNIPPET_ELLIPSIS
  )
}

fn search_snippet_sentence_window(sentence: &str, query_terms: &[String]) -> String {
  let sentence = sentence.trim();
  let total_chars = sentence.chars().count();
  if total_chars <= SEARCH_MATCH_SNIPPET_MAX_SENTENCE_CHARS {
    return sentence.to_owned();
  }

  let match_range = first_query_term_match_char_range(sentence, query_terms);
  let match_start = match_range.map(|(start, _)| start).unwrap_or(0);
  let match_end = match_range.map(|(_, end)| end).unwrap_or(match_start);
  let mut start = match_start.saturating_sub(SEARCH_MATCH_SNIPPET_CONTEXT_BEFORE_CHARS);
  let mut end = (start + SEARCH_MATCH_SNIPPET_MAX_SENTENCE_CHARS).min(total_chars);
  if end == total_chars {
    start = end.saturating_sub(SEARCH_MATCH_SNIPPET_MAX_SENTENCE_CHARS);
  }
  start = adjust_window_start_to_word_boundary(sentence, start, match_start);
  end = adjust_window_end_to_word_boundary(sentence, end, match_end, total_chars);

  let start_byte = byte_index_at_char(sentence, start);
  let end_byte = byte_index_at_char(sentence, end);
  trim_snippet_sentence_punctuation(&collapse_whitespace(&sentence[start_byte..end_byte]))
}

fn first_query_term_match_char_range(text: &str, query_terms: &[String]) -> Option<(usize, usize)> {
  if query_terms.is_empty() {
    return None;
  }

  let mut current = String::new();
  let mut current_start_char = 0;
  for (char_idx, ch) in text.chars().enumerate() {
    if ch.is_alphanumeric() {
      if current.is_empty() {
        current_start_char = char_idx;
      }
      current.extend(ch.to_lowercase());
    } else if !current.is_empty() {
      let stem = index_word(&current);
      if query_terms.iter().any(|term| term == &stem) {
        return Some((current_start_char, char_idx));
      }
      current.clear();
    }
  }

  if !current.is_empty() {
    let total_chars = text.chars().count();
    let stem = index_word(&current);
    if query_terms.iter().any(|term| term == &stem) {
      return Some((current_start_char, total_chars));
    }
  }
  None
}

fn adjust_window_start_to_word_boundary(text: &str, start_char: usize, match_start_char: usize) -> usize {
  if start_char == 0 {
    return start_char;
  }

  text
    .chars()
    .enumerate()
    .skip(start_char)
    .take(match_start_char.saturating_sub(start_char))
    .find_map(|(idx, ch)| {
      if idx.saturating_sub(start_char) <= SEARCH_MATCH_SNIPPET_BOUNDARY_SLOP_CHARS && ch.is_whitespace() {
        Some(idx + 1)
      } else {
        None
      }
    })
    .unwrap_or(start_char)
}

fn adjust_window_end_to_word_boundary(text: &str, end_char: usize, match_end_char: usize, total_chars: usize) -> usize {
  if end_char >= total_chars {
    return end_char;
  }

  text
    .chars()
    .enumerate()
    .skip(match_end_char)
    .take(end_char.saturating_sub(match_end_char))
    .filter_map(|(idx, ch)| {
      if end_char.saturating_sub(idx) <= SEARCH_MATCH_SNIPPET_BOUNDARY_SLOP_CHARS && ch.is_whitespace() {
        Some(idx)
      } else {
        None
      }
    })
    .last()
    .unwrap_or(end_char)
}

fn byte_index_at_char(text: &str, char_idx: usize) -> usize {
  if char_idx == 0 {
    return 0;
  }
  text.char_indices().nth(char_idx).map(|(idx, _)| idx).unwrap_or(text.len())
}

/// The query's words in their indexed, stemmed form, without stop words unless there is nothing else. Stop words are
/// recognised before stemming, which would turn "its" into "it".
pub(crate) fn normalized_search_terms(search_text: &str) -> Vec<String> {
  let words = tokenize_search_text(search_text);
  let meaningful = words
    .iter()
    .filter(|word| word.len() > 1 && !SEARCH_SNIPPET_STOP_WORDS.contains(&word.as_str()))
    .collect::<Vec<_>>();
  let chosen = if meaningful.is_empty() { words.iter().collect() } else { meaningful };
  let mut terms = chosen.into_iter().map(|word| index_word(word)).filter(|term| !term.is_empty()).collect::<Vec<_>>();
  terms.sort();
  terms.dedup();
  terms
}

pub(crate) fn sentence_matches_query_terms(sentence: &str, query_terms: &[String]) -> bool {
  if query_terms.is_empty() {
    return false;
  }
  let sentence_terms = tokenize_search_text(sentence).into_iter().map(|term| index_word(&term)).collect::<HashSet<_>>();
  query_terms.iter().any(|term| sentence_terms.contains(term))
}

fn tokenize_search_text(text: &str) -> Vec<String> {
  let mut terms = Vec::new();
  let mut current = String::new();
  for ch in text.chars() {
    if ch.is_alphanumeric() {
      current.extend(ch.to_lowercase());
    } else if !current.is_empty() {
      terms.push(std::mem::take(&mut current));
    }
  }
  if !current.is_empty() {
    terms.push(current);
  }
  terms
}

fn collapse_whitespace(text: &str) -> String {
  text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clamp_text_chars(text: &str, max_chars: usize) -> (String, bool) {
  let mut chars = text.chars();
  let clamped = chars.by_ref().take(max_chars).collect::<String>();
  (clamped, chars.next().is_some())
}

fn search_recursive(
  db: &mut MutexGuard<'_, Db>,
  search_text: &str,
  item_id: Uid,
  user_id: &Uid,
  start_result: i64,
  end_result: i64,
  current_path: &mut Vec<SearchPathElement>,
  results: &mut Vec<SearchResult>,
  current_result: &mut i64,
) -> InfuResult<()> {
  if results.len() >= (end_result - start_result) as usize {
    return Ok(());
  }

  {
    let item = db.item.get(&item_id)?;
    if &item.owner_id != user_id || crate::ai::search_eligibility::is_in_trash(db, item) {
      return Ok(());
    } // paranoid.
    if crate::ai::search_eligibility::is_searchable(item) {
      match &item.title {
        None => {}
        Some(title) => {
          if title.to_lowercase().contains(search_text) {
            if *current_result >= start_result && *current_result < end_result {
              let mut path: Vec<SearchPathElement> = current_path.iter().map(|a| (*a).clone()).collect();
              path.push(SearchPathElement {
                item_type: item.item_type.as_str().to_owned(),
                title: item.title.to_owned(),
                id: item.id.to_owned(),
              });
              let stats = search_result_stats_for_item(db, item)?;
              results.push(SearchResult {
                path,
                score: exact_title_search_score(title, search_text),
                stats,
                fragment_match: None,
                additional_fragment_matches: Vec::new(),
              });
            }
            *current_result += 1;
            if results.len() >= (end_result - start_result) as usize {
              return Ok(());
            }
          }
        }
      };
    }

    current_path.push(SearchPathElement {
      item_type: item.item_type.as_str().to_owned(),
      title: item.title.clone(),
      id: item.id.clone(),
    });
  }

  let child_ids = db.item.get_children_ids(&item_id)?;
  for child_id in child_ids {
    search_recursive(
      db,
      search_text,
      child_id,
      user_id,
      start_result,
      end_result,
      current_path,
      results,
      current_result,
    )?;
    if results.len() >= (end_result - start_result) as usize {
      return Ok(());
    }
  }

  let attachment_ids = db.item.get_attachment_ids(&item_id)?;
  for attachment_id in attachment_ids {
    search_recursive(
      db,
      search_text,
      attachment_id,
      user_id,
      start_result,
      end_result,
      current_path,
      results,
      current_result,
    )?;
    if results.len() >= (end_result - start_result) as usize {
      return Ok(());
    }
  }

  current_path.pop();

  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ai::fragment::sources::item_title_fragment_for_item;
  use crate::ai::lexical_index::LexicalFragment;
  use crate::ai::title_indexing::lexical_fragment_from_item_title_fragment;
  use crate::web::routes::command::scope::test_db::TestDb;

  #[test]
  fn search_requests_name_only_a_scope() {
    let parse = |json: Value| serde_json::from_value::<SearchRequest>(json);
    let base = || serde_json::json!({ "pageId": null, "text": "q", "numResults": 10, "pageNum": 1 });
    let with = |key: &str, value: Value| {
      let mut json = base();
      json[key] = value;
      json
    };
    let everything = serde_json::json!({ "kind": "everything" });
    assert_eq!(parse(with("scope", everything.clone())).unwrap().scope, ScopeRef::Everything);
    let id = infusdk::util::uid::new_uid();
    assert_eq!(
      parse(with("scope", serde_json::json!({ "kind": "everythingExcept", "id": id }))).unwrap().scope,
      ScopeRef::EverythingExcept { id }
    );
    // The scope is explicit, and the rest of a query's configuration is not part of a search.
    assert!(parse(base()).is_err());
    assert!(parse(with("scopeId", Value::Null)).is_err(), "a bare scope page id is no longer accepted");
    let mut configuration = with("scope", everything.clone());
    configuration["configuration"] =
      serde_json::json!({ "scope": everything, "model": null, "capabilities": [], "privacyMode": "guarded" });
    assert!(parse(configuration).is_err());
  }

  fn bounds_item_ids(t: &TestDb, page_id: Option<&Uid>, scope: Option<&ScopeRef>) -> Vec<Uid> {
    let scope = scope.map(|scope| resolve_scope_ref(&t.db, &t.user_id, scope).unwrap());
    match search_bounds(&t.db, page_id, scope.as_ref(), false, &t.user_id).unwrap() {
      SearchBounds::Items(item_ids) => item_ids,
      SearchBounds::UnderRoot(root_id) => panic!("expected an item restriction, got root '{}'", root_id),
    }
  }

  #[tokio::test]
  async fn a_collection_bounds_search_and_an_unavailable_one_finds_nothing() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let trip = t.page(&home, "Trip").await;
    let plan = t.note(&trip, "plan", RelationshipToParent::Child).await;
    let other = t.page(&home, "Other").await;
    let collection = t.collection(&home, "Trip only").await;
    t.link(&collection, &trip).await;
    let bounds = |scope: ScopeRef| {
      let scope = resolve_scope_ref(&t.db, &t.user_id, &scope).unwrap();
      match search_bounds(&t.db, None, Some(&scope), false, &t.user_id).unwrap() {
        SearchBounds::Items(item_ids) => item_ids,
        SearchBounds::UnderRoot(root_id) => panic!("expected an item restriction, got root '{}'", root_id),
      }
    };
    assert_eq!(bounds(ScopeRef::Collection { id: collection.clone() }), sorted(vec![trip.clone(), plan.clone()]));
    let except = bounds(ScopeRef::EverythingExcept { id: collection.clone() });
    assert!(except.contains(&other) && except.contains(&collection));
    assert!(!except.contains(&trip) && !except.contains(&plan));
    assert!(bounds(ScopeRef::Collection { id: new_uid() }).is_empty());
    assert!(bounds(ScopeRef::Unavailable).is_empty());
  }

  fn sorted(mut item_ids: Vec<Uid>) -> Vec<Uid> {
    item_ids.sort();
    item_ids
  }

  #[tokio::test]
  async fn within_a_page_the_chat_also_searches_items_linked_into_it() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let trip = t.page(&home, "Trip").await;
    let plan = t.note(&trip, "plan", RelationshipToParent::Child).await;
    let bookings = t.page(&home, "Bookings").await;
    let booking = t.note(&bookings, "booking", RelationshipToParent::Child).await;
    let tag = t.note(&booking, "hotel", RelationshipToParent::Attachment).await;
    let archive = t.page(&home, "Archive").await;
    let archived = t.note(&archive, "archived", RelationshipToParent::Child).await;
    let to_booking = t.link(&trip, &booking).await;
    let to_archive = t.link(&trip, &archive).await;
    let hidden = t.collection_of("Bookings", &[&bookings]).await;
    let scope = resolve_scope_ref(&t.db, &t.user_id, &ScopeRef::EverythingExcept { id: hidden }).unwrap();
    let bounds = |linked: bool, scope: Option<&ResolvedScope>| match search_bounds(
      &t.db,
      Some(&trip),
      scope,
      linked,
      &t.user_id,
    ) {
      Ok(SearchBounds::Items(item_ids)) => item_ids,
      _ => panic!("expected an item restriction"),
    };

    let own = vec![trip.clone(), plan.clone(), to_booking.clone(), to_archive.clone()];
    assert_eq!(bounds(false, None), sorted(own.clone()));
    let with_linked = [own.clone(), vec![booking.clone(), tag.clone(), archive.clone()]].concat();
    assert_eq!(bounds(true, None), sorted(with_linked), "a linked page is added, not what it holds");
    assert!(!bounds(true, None).contains(&archived));
    assert_eq!(bounds(true, Some(&scope)), sorted([own, vec![archive]].concat()), "the scope still applies");
  }

  #[tokio::test]
  async fn search_bounds_apply_page_and_scope_together() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let a = t.page(&home, "A").await;
    let a1 = t.note(&a, "a1", RelationshipToParent::Child).await;
    let x = t.page(&a, "X").await;
    let x1 = t.note(&x, "x1", RelationshipToParent::Child).await;
    let b = t.page(&home, "B").await;
    let x_collection = t.collection_of("X", &[&x]).await;
    let no_x = ScopeRef::EverythingExcept { id: x_collection };
    let b_only = ScopeRef::Collection { id: t.collection_of("B", &[&b]).await };

    match search_bounds(&t.db, None, None, false, &t.user_id).unwrap() {
      SearchBounds::UnderRoot(root_id) => assert_eq!(root_id, home),
      SearchBounds::Items(_) => panic!("an unrestricted search should cover the home tree"),
    }
    assert_eq!(bounds_item_ids(&t, None, Some(&no_x)), sorted(vec![home.clone(), a.clone(), a1.clone(), b.clone()]));
    assert_eq!(bounds_item_ids(&t, Some(&a), None), sorted(vec![a.clone(), a1.clone(), x.clone(), x1.clone()]));
    assert_eq!(bounds_item_ids(&t, Some(&a), Some(&no_x)), sorted(vec![a.clone(), a1.clone()]));
    assert!(bounds_item_ids(&t, Some(&a), Some(&b_only)).is_empty());
  }

  #[tokio::test]
  async fn saved_chats_are_unreadable_and_startup_removes_their_stale_indexes() {
    use crate::ai::fragment::{FragmentInput, FragmentSourceKind, write_item_fragments};
    use crate::ai::fragment_indexing::{commit_user_updates, load_item_search_fragments};
    use crate::ai::search_reconciliation::reconcile_search_at_startup;

    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let note = t.note(&home, "kiwi notes", RelationshipToParent::Child).await;
    let chat = t
      .add(Item::new_text(
        &home,
        vec![],
        Vector { x: 0, y: 0 },
        GRID_SIZE,
        RelationshipToParent::Child,
        "kiwi.chat",
        crate::util::mime::CHAT_TRANSCRIPT_MIME_TYPE,
        1,
      ))
      .await;
    let link = t.link(&home, &chat).await;
    let access = super::super::workspace_tools::Access { user_id: &t.user_id, scope: None, granted: None };
    for id in [&chat, &link] {
      assert!(access.content(&t.db, t.db.item.get(id).unwrap()).is_none());
    }

    let data_dir = t.db.item.data_dir().to_owned();
    let user_id = t.user_id.clone();
    let fragment = |item_id: &Uid, text: &str| LexicalFragment {
      item_id: item_id.clone(),
      ordinal: 0,
      source_kind: ITEM_TITLE_SOURCE_KIND.to_owned(),
      text: text.to_owned(),
      context: None,
      page_start: None,
      page_end: None,
    };
    let (note_fragments, chat_fragments) = (vec![fragment(&note, "kiwi notes")], vec![fragment(&chat, "kiwi chat")]);
    let updates = vec![(note.as_str(), note_fragments.as_slice()), (chat.as_str(), chat_fragments.as_slice())];
    open_user_item_title_lexical_index(&data_dir, &user_id).unwrap().replace_items_titles(&updates).await.unwrap();
    write_item_fragments(
      &data_dir,
      t.db.item.get(&chat).unwrap(),
      FragmentSourceKind::Chat,
      vec![FragmentInput::new("kiwi conversation".to_owned())],
      None,
    )
    .await
    .unwrap();
    let fragments = load_item_search_fragments(&data_dir, &user_id, &chat).await.unwrap();
    assert_eq!(fragments.len(), 1);
    commit_user_updates(&data_dir, &user_id, &[(chat.clone(), fragments)]).await.unwrap();

    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let bounds = SearchBounds::UnderRoot(home.clone());
    let results = indexed_search_results(&db, &data_dir, &user_id, &bounds, "kiwi", 0, 10).await.unwrap();
    let exact = search_exact_paginated(&mut db.lock().await, "kiwi", home, &user_id, 0, 10).unwrap();
    for hits in [results, exact] {
      assert_eq!(hits.iter().filter_map(search_result_item_id).collect::<Vec<_>>(), vec![note.clone()]);
    }
    let work = reconcile_search_at_startup(&data_dir, db.clone(), false).await.unwrap();
    assert!(!work.content_item_ids.contains(&chat));
    assert!(load_item_search_fragments(&data_dir, &user_id, &chat).await.unwrap().is_empty());
    let titles = open_user_item_title_lexical_index(&data_dir, &user_id).unwrap().indexed_titles().await.unwrap();
    assert!(!titles.contains_key(&chat));
    let ids = open_user_document_fragment_lexical_index(&data_dir, &user_id).unwrap().indexed_item_ids().await.unwrap();
    assert!(!ids.contains(&chat));
    assert!(db.lock().await.item.get(&chat).is_ok());
  }

  #[tokio::test]
  async fn query_chats_are_searchable_except_by_their_own_tools() {
    use crate::ai::chat_transcripts::transcript_path;
    use crate::ai::fragment::sources::build_live_chat_fragment_artifact;
    use crate::ai::search_reconciliation::reconcile_search_at_startup;

    let mut t = TestDb::new().await;
    let user_id = t.user_id.clone();
    let queries = t.db.user.get(&user_id).unwrap().queries_page_id.clone();
    let data_dir = t.db.item.data_dir().to_owned();
    let query = || Item::new_query(&queries, vec![], Vector { x: 0, y: 0 }, GRID_SIZE, RelationshipToParent::Child);
    let earlier = t.add(query()).await;
    let current = t.add(query()).await;
    let mut moved = t.db.item.get(&current).unwrap().clone();
    moved.parent_id = Some(t.home_id.clone());
    t.db.item.update(&moved).await.unwrap();
    for id in [&earlier, &current] {
      let path = transcript_path(&data_dir, &user_id, id).unwrap();
      tokio::fs::create_dir_all(path.parent().unwrap()).await.unwrap();
      tokio::fs::write(path, b"{\"type\":\"user\",\"text\":\"kiwi\"}\n").await.unwrap();
    }
    let scope = ResolvedScope::for_chat(&t.db, &user_id, None, HashSet::from([current.clone()])).unwrap();
    let scoped = search_bounds(&t.db, None, Some(&scope), true, &user_id).unwrap();
    let home = SearchBounds::UnderRoot(t.home_id);
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let store = crate::storage::object::local_for_test(&data_dir);
    for id in [&earlier, &current] {
      let item = db.lock().await.item.get(id).unwrap().clone();
      build_live_chat_fragment_artifact(&data_dir, &db, &store, &item).await.unwrap();
    }
    reconcile_search_at_startup(&data_dir, db.clone(), false).await.unwrap();
    let hits = indexed_search_results(&db, &data_dir, &user_id, &home, "kiwi", 0, 10).await.unwrap();
    assert_eq!(
      hits.iter().filter_map(search_result_item_id).collect::<HashSet<_>>(),
      HashSet::from([earlier.clone(), current])
    );
    let hits = indexed_search_results(&db, &data_dir, &user_id, &scoped, "kiwi", 0, 10).await.unwrap();
    assert_eq!(hits.iter().filter_map(search_result_item_id).collect::<Vec<_>>(), vec![earlier]);
  }

  fn test_fragment(id: &Uid, kind: &str, text: &str) -> LexicalFragment {
    LexicalFragment {
      item_id: id.clone(),
      ordinal: 0,
      source_kind: kind.to_owned(),
      text: text.to_owned(),
      context: None,
      page_start: None,
      page_end: None,
    }
  }

  #[tokio::test]
  async fn a_winning_title_keeps_the_ranked_document_excerpts() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let report = t.note(&home, "Kiwi", RelationshipToParent::Child).await;
    let other = t.note(&home, "Other", RelationshipToParent::Child).await;
    let data_dir = t.db.item.data_dir().to_owned();
    let user_id = t.user_id.clone();
    open_user_item_title_lexical_index(&data_dir, &user_id)
      .unwrap()
      .replace_items_titles(&[(&report, &[test_fragment(&report, ITEM_TITLE_SOURCE_KIND, "Kiwi")])])
      .await
      .unwrap();
    let passage = |ordinal, page, text| LexicalFragment {
      ordinal,
      page_start: Some(page),
      page_end: Some(page),
      ..test_fragment(&report, "pdf_markdown", text)
    };
    let passages = [passage(3, 7, "Kiwi harvest"), passage(9, 14, "The kiwi harvest begins in autumn")];
    open_user_document_fragment_lexical_index(&data_dir, &user_id)
      .unwrap()
      .replace_items_fragments(&[(&report, &passages), (&other, &[test_fragment(&other, "text", "Kiwi")])])
      .await
      .unwrap();

    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    // The shorter document outranks the report in the document index. Restricting to the report ties the ranks.
    for ids in [vec![report.clone(), other], vec![report.clone()]] {
      let bounds = SearchBounds::Items(ids.clone());
      let results = indexed_search_results(&db, &data_dir, &user_id, &bounds, "kiwi", 0, 10).await.unwrap();
      assert_eq!(results.len(), ids.len());
      let hit = &results[0];
      assert_eq!(search_result_item_id(hit).as_ref(), Some(&report));
      assert_eq!(hit.score, 1.0);
      assert_eq!(hit.fragment_match.as_ref().unwrap().source_kind, ITEM_TITLE_SOURCE_KIND);
      let snippets = hit
        .additional_fragment_matches
        .iter()
        .map(|m| (m.fragment_ordinal, m.page_start, m.snippet.as_str()))
        .collect::<Vec<_>>();
      assert_eq!(snippets, [(3, Some(7), "Kiwi harvest"), (9, Some(14), "The kiwi harvest begins in autumn")]);
    }
  }

  #[tokio::test]
  async fn mixed_search_pages_match_one_long_search() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let mut ids = Vec::new();
    for _ in 0..180 {
      ids.push(t.note(&home, "note", RelationshipToParent::Child).await);
    }
    let data_dir = t.db.item.data_dir().to_owned();
    let user_id = t.user_id.clone();
    // The eleventh title is also the 67th document. Growing the fusion pool from 61 to 71
    // used to promote it onto the already returned first page and repeat the tenth title.
    let titles = ids[..11]
      .iter()
      .map(|id| test_fragment(id, ITEM_TITLE_SOURCE_KIND, if id == &ids[10] { "kiwi fruit" } else { "kiwi" }))
      .collect::<Vec<_>>();
    let documents = ids[10..]
      .iter()
      .enumerate()
      .map(|(i, id)| {
        let text = match i {
          0 => "kiwi fruit",
          1..=66 => "kiwi",
          _ => "kiwi fruit salad",
        };
        test_fragment(id, "text", text)
      })
      .collect::<Vec<_>>();
    fn updates(records: &[LexicalFragment]) -> Vec<(&str, &[LexicalFragment])> {
      records.iter().map(|r| (r.item_id.as_str(), std::slice::from_ref(r))).collect::<Vec<_>>()
    }
    open_user_item_title_lexical_index(&data_dir, &user_id)
      .unwrap()
      .replace_items_titles(&updates(&titles))
      .await
      .unwrap();
    open_user_document_fragment_lexical_index(&data_dir, &user_id)
      .unwrap()
      .replace_items_fragments(&updates(&documents))
      .await
      .unwrap();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let bounds = SearchBounds::UnderRoot(home);
    let page = async |start: i64, size: i64| {
      let hits =
        indexed_search_results(&db, &data_dir, &user_id, &bounds, "kiwi", start, start + size + 1).await.unwrap();
      let response = search_response_from_results(hits, size);
      assert_eq!(response.has_more, start + size < ids.len() as i64);
      response.results.iter().map(|r| (search_result_item_id(r).unwrap(), r.score)).collect::<Vec<_>>()
    };
    let all = page(0, 200).await;
    assert_eq!(sorted(all.iter().map(|(id, _)| id.clone()).collect()), sorted(ids.clone()));
    assert!(all.windows(2).all(|pair| pair[0].1 >= pair[1].1));
    for size in [10, 60] {
      for (n, expected) in all.chunks(size).enumerate() {
        assert_eq!(page((n * size) as i64, size as i64).await, expected);
      }
    }
  }

  #[tokio::test]
  async fn a_full_batch_of_fragments_from_one_item_does_not_hide_the_next_item() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let first = t.note(&home, "first", RelationshipToParent::Child).await;
    let second = t.note(&home, "second", RelationshipToParent::Child).await;
    let third = t.note(&home, "third", RelationshipToParent::Child).await;
    let data_dir = t.db.item.data_dir().to_owned();
    let user_id = t.user_id.clone();
    let batch = (SEARCH_FIRST_WINDOW + SEARCH_CANDIDATE_OVERFETCH) * SEARCH_LEXICAL_FRAGMENT_MULTIPLIER;
    let repeated = (0..batch)
      .map(|ordinal| LexicalFragment { ordinal, ..test_fragment(&first, "text", "kiwi fruit") })
      .collect::<Vec<_>>();
    open_user_document_fragment_lexical_index(&data_dir, &user_id)
      .unwrap()
      .replace_items_fragments(&[
        (&first, &repeated),
        (&second, &[test_fragment(&second, "text", "kiwi fruit salad")]),
        (&third, &[test_fragment(&third, "text", "kiwi")]),
      ])
      .await
      .unwrap();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let bounds = SearchBounds::UnderRoot(home);
    for (start, expected) in [first, second, third].into_iter().enumerate() {
      let start = start as i64;
      let hits =
        indexed_search_results(&db, &data_dir, &user_id, &bounds, "kiwi fruit", start, start + 2).await.unwrap();
      let page = search_response_from_results(hits, 1);
      assert_eq!(page.has_more, start < 2);
      assert_eq!(page.results.iter().filter_map(search_result_item_id).collect::<Vec<_>>(), [expected]);
    }
  }

  #[tokio::test]
  async fn natural_text_results_matching_more_words_come_first() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let mut titles = Vec::new();
    // Common words score low; a rare word in a short note scores high on its own.
    for index in 0..40 {
      titles.push(format!("montreal note {index}"));
      titles.push(format!("hotel note {index}"));
    }
    titles.push("liked".to_owned());
    let filler = (0..80).map(|index| format!("filler{index}")).collect::<Vec<_>>().join(" ");
    titles.push(format!("montreal hotel {filler}"));
    let mut ids = Vec::new();
    for title in &titles {
      ids.push(t.note(&home, title, RelationshipToParent::Child).await);
    }
    let data_dir = t.db.item.data_dir().to_owned();
    let user_id = t.user_id.clone();
    let fragments = ids
      .iter()
      .zip(&titles)
      .map(|(id, title)| {
        let source_kind = ITEM_TITLE_SOURCE_KIND.to_owned();
        vec![LexicalFragment {
          item_id: id.clone(),
          ordinal: 0,
          source_kind,
          text: title.clone(),
          context: None,
          page_start: None,
          page_end: None,
        }]
      })
      .collect::<Vec<_>>();
    let updates =
      ids.iter().zip(&fragments).map(|(id, fragments)| (id.as_str(), fragments.as_slice())).collect::<Vec<_>>();
    open_user_item_title_lexical_index(&data_dir, &user_id).unwrap().replace_items_titles(&updates).await.unwrap();
    let (liked, both) = (&ids[80], &ids[81]);
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let bounds = SearchBounds::UnderRoot(home);
    let item_ids = |results: &[SearchResult]| results.iter().filter_map(search_result_item_id).collect::<Vec<_>>();

    let (single_query, _) =
      tier_search_results(&db, &data_dir, &user_id, &bounds, 1, MatchedWords::Own, "montreal hotel liked", 10).await;
    assert_eq!(item_ids(&single_query.results).first(), Some(liked), "one OR query ranks the rare word first");

    let search = |start: i64, end: i64| {
      indexed_search_results(&db, &data_dir, &user_id, &bounds, "montreal hotel liked", start, end)
    };
    let first_results = search(0, 3).await.unwrap();
    let scores = first_results.iter().map(|result| result.score).collect::<Vec<_>>();
    assert!(scores.windows(2).all(|pair| pair[0] >= pair[1]), "a lower tier never scores higher: {scores:?}");
    let first_page = item_ids(&first_results);
    assert_eq!(first_page.first(), Some(both), "the item matching two words comes first");
    assert_eq!(first_page.get(1), Some(liked), "then the rarest single word");
    let second_page = item_ids(&search(3, 6).await.unwrap());
    assert_eq!(second_page.len(), 3);
    assert!(second_page.iter().all(|item_id| !first_page.contains(item_id)), "pages do not overlap");
  }

  #[tokio::test]
  async fn an_item_matching_only_by_its_parents_title_gives_way_to_the_parent() {
    let mut t = TestDb::new().await;
    let home = t.home_id.clone();
    let malaysia = t.page(&home, "Malaysia").await;
    let cocktails = t.note(&malaysia, "Cocktails", RelationshipToParent::Child).await;
    let hotel = t.note(&malaysia, "Hotel", RelationshipToParent::Child).await;
    let other_cocktails = t.note(&home, "Cocktails", RelationshipToParent::Child).await;
    let trip = t.page(&home, "Trip").await;
    t.link(&trip, &hotel).await;
    let data_dir = t.db.item.data_dir().to_owned();
    let user_id = t.user_id.clone();
    let titles = [&malaysia, &cocktails, &hotel, &other_cocktails, &trip]
      .into_iter()
      .map(|id| {
        let title = item_title_fragment_for_item(&t.db, t.db.item.get(id).unwrap()).unwrap().unwrap();
        (id.clone(), vec![lexical_fragment_from_item_title_fragment(title)])
      })
      .collect::<Vec<_>>();
    let updates = titles.iter().map(|(id, titles)| (id.as_str(), titles.as_slice())).collect::<Vec<_>>();
    open_user_item_title_lexical_index(&data_dir, &user_id).unwrap().replace_items_titles(&updates).await.unwrap();
    let within_trip = search_bounds(&t.db, Some(&trip), None, true, &user_id).unwrap();
    let db = Arc::new(tokio::sync::Mutex::new(t.db));
    let everywhere = SearchBounds::UnderRoot(home);
    let search = async |bounds: &SearchBounds, text: &str| {
      let results = indexed_search_results(&db, &data_dir, &user_id, bounds, text, 0, 10).await.unwrap();
      results.iter().filter_map(search_result_item_id).collect::<Vec<_>>()
    };

    assert_eq!(search(&everywhere, "malaysia").await, [malaysia.clone()], "the page, not what it holds");
    let results = search(&everywhere, "malaysia cocktails").await;
    assert_eq!(results.first(), Some(&cocktails), "its parent's title completes the match");
    assert_eq!(sorted(results[1..].to_vec()), sorted(vec![malaysia.clone(), other_cocktails.clone()]));
    assert_eq!(search(&within_trip, "malaysia").await, [hotel.clone()], "a linked item's parent is not searched");
  }

  #[test]
  fn snippets_find_inflected_forms_of_the_query_words() {
    let text = "The weather was mild. We stayed three nights at the harbour hotels. Breakfast was included.";
    let (excerpt, _, snippet) = search_match_excerpt("text", text, "staying hotel", 300);
    assert!(excerpt.contains("We stayed three nights at the harbour hotels"), "{excerpt}");
    assert!(!excerpt.contains("weather"), "{excerpt}");
    assert_eq!(snippet, "We stayed three nights at the harbour hotels");
  }
}

// Copyright (C) The Infumap Authors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Explicit PDF reconstruction requests. Each physical page is independently resumable.
//! These files are staging data and never participate in standard extraction readiness.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use config::Config;
use infusdk::util::infu::InfuResult;
use infusdk::util::time::unix_now_secs_i64;
use infusdk::util::uid::{is_uid, new_uid};
use once_cell::sync::OnceCell;
use reqwest::{
  Client, RequestBuilder, StatusCode,
  multipart::{Form, Part},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
  fs,
  sync::{Mutex, mpsc},
  time,
};

use super::published::{self, Publication};
use super::{PDF_SOURCE_MIME_TYPE, PDF_TOO_LARGE_ERROR_CODE, parse_pdf_error_response, read_pdf_object};
use crate::ai::artifact_io::{atomic_write, sha256};
use crate::ai::artifact_paths::{pdf_jobs_dir, published_pdfs_dir};
use crate::ai::gpu_tools::{
  GPU_TOOL_PDF_RECONSTRUCT_JOBS, PDF_JOB_PROTOCOL, PDF_RECONSTRUCTION_PROMPT_VERSION, gpu_tools_url_from_config,
  pdf_reconstruction_endpoint, resolve_gpu_tool_url,
};
use crate::ai::search_eligibility::is_in_trash;
use crate::storage::{db::Db, object::ObjectStore};
use crate::util::fs::expand_tilde;

const PDF_LIMIT: usize = 128 * 1024 * 1024;
const PAGE_LIMIT: usize = 2 * 1024 * 1024;
const RESULT_LIMIT: usize = 32 * 1024 * 1024;
const RETAIN_FAILED_SECS: i64 = 7 * 86400;
const PROMPT_CHANGED: &str = "pdf_prompt_changed";
static RUNNER: OnceCell<Arc<Runner>> = OnceCell::new();

struct Runner {
  root: PathBuf,
  db: Arc<Mutex<Db>>,
  store: Arc<ObjectStore>,
  gpu: Option<String>,
  http: Client,
  // Serialize the compare-and-write of request identity, cancellation and checkpoint progress.
  // Never hold this lock over object-store reads or gateway calls.
  writes: Mutex<()>,
  queue: mpsc::UnboundedSender<Job>,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum State {
  Queued,
  Running,
  Paused,
  Cancelled,
  Failed,
  Staged,
  Published,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Source {
  owner: String,
  item: String,
  created: i64,
  size: Option<i64>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct PageFailure {
  #[serde(rename = "errorCode", alias = "error_code")]
  error_code: String,
  error: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PdfReasoningEffort {
  #[default]
  Low,
  Medium,
  High,
  XHigh,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Job {
  source: Source,
  request_id: String,
  status: State,
  updated: i64,
  source_sha256: Option<String>,
  gateway_job_id: Option<String>,
  resume_token: Option<String>,
  #[serde(default)]
  resuming: bool,
  model: Option<String>,
  prompt_version: Option<u32>,
  // Missing on pre-protocol-3 jobs. The old worker used both high and low
  // with the same prompt version, so saved pages cannot be assigned a default.
  reasoning_effort: Option<PdfReasoningEffort>,
  page_count: usize,
  completed_pages: usize,
  #[serde(default)]
  saved_pages: BTreeSet<usize>,
  #[serde(default)]
  page_hashes: BTreeMap<usize, String>,
  #[serde(default)]
  page_errors: BTreeMap<usize, PageFailure>,
  current_page: Option<usize>,
  #[serde(default)]
  attempted_pages: usize,
  #[serde(skip)]
  saved_bytes: usize,
  last_error: Option<String>,
  error_code: Option<String>,
  restarts: u32,
}

impl Job {
  fn new(source: Source, reasoning_effort: PdfReasoningEffort) -> Self {
    Job {
      source,
      request_id: new_uid(),
      status: State::Queued,
      updated: 0,
      source_sha256: None,
      gateway_job_id: None,
      resume_token: None,
      resuming: false,
      model: None,
      // Identify even queued requests which have not reached the gateway yet.
      prompt_version: Some(PDF_RECONSTRUCTION_PROMPT_VERSION),
      reasoning_effort: Some(reasoning_effort),
      page_count: 0,
      completed_pages: 0,
      saved_pages: BTreeSet::new(),
      page_hashes: BTreeMap::new(),
      page_errors: BTreeMap::new(),
      current_page: None,
      attempted_pages: 0,
      saved_bytes: 0,
      last_error: None,
      error_code: None,
      restarts: 0,
    }
  }

  fn requires_restart(&self) -> bool {
    self.prompt_version != Some(PDF_RECONSTRUCTION_PROMPT_VERSION) || self.reasoning_effort.is_none()
  }

  fn active(&self) -> bool {
    matches!(self.status, State::Queued | State::Running | State::Staged)
  }

  fn require_match(&self) -> bool {
    self.resume_token.is_some() && (self.restarts > 0 || self.resuming && !self.saved_pages.is_empty())
  }

  fn clear_progress(&mut self) {
    self.completed_pages = 0;
    self.saved_pages.clear();
    self.page_hashes.clear();
    self.saved_bytes = 0;
    self.clear_pass();
    self.resume_token = None;
    self.resuming = false;
    self.page_count = 0;
    self.model = None;
    self.prompt_version = None;
  }

  fn clear_pass(&mut self) {
    self.page_errors.clear();
    self.current_page = None;
    self.attempted_pages = 0;
  }

  fn complete(&self) -> bool {
    self.page_count > 0 && self.page_errors.is_empty() && self.saved_pages.iter().copied().eq(1..=self.page_count)
  }

  fn record_page(&mut self, number: usize, bytes: &[u8]) -> InfuResult<()> {
    if self.saved_bytes + bytes.len() > RESULT_LIMIT {
      self.error_code = Some(PDF_TOO_LARGE_ERROR_CODE.to_owned());
      return Err("PDF reconstruction exceeds the 32 MiB result limit.".into());
    }
    self.saved_bytes += bytes.len();
    self.saved_pages.insert(number);
    self.page_hashes.insert(number, sha256(bytes));
    self.completed_pages = self.saved_pages.len();
    self.page_errors.remove(&number);
    Ok(())
  }

  fn saved_ranges(&self) -> String {
    let mut ranges = Vec::new();
    let mut pages = self.saved_pages.iter().copied().peekable();
    while let Some(first) = pages.next() {
      let mut last = first;
      while pages.next_if_eq(&(last + 1)).is_some() {
        last += 1;
      }
      ranges.push(if first == last { first.to_string() } else { format!("{first}-{last}") });
    }
    ranges.join(",")
  }

  fn incomplete_message(&self) -> String {
    let missing: Vec<_> = (1..=self.page_count).filter(|n| !self.saved_pages.contains(n)).collect();
    let mut pages = missing.iter().take(8).map(usize::to_string).collect::<Vec<_>>().join(", ");
    if missing.len() > 8 {
      pages.push_str(&format!(" and {} more", missing.len() - 8));
    }
    let detail = if missing.len() == 1 {
      format!("Page {pages} needs attention.")
    } else {
      format!("Pages {pages} need attention.")
    };
    format!("{} of {} pages saved. {detail}", self.saved_pages.len(), self.page_count)
  }
}

#[derive(Deserialize)]
struct Remote {
  job_protocol: u32,
  job_id: String,
  status: String,
  source_sha256: String,
  model: String,
  prompt_version: u32,
  reasoning_effort: PdfReasoningEffort,
  resume_token: String,
  page_count: usize,
  resumed_pages: BTreeSet<usize>,
  available_pages: BTreeSet<usize>,
  page_errors: BTreeMap<usize, PageFailure>,
  current_page: Option<usize>,
  attempted_pages: usize,
  completed_pages: usize,
  error_code: Option<String>,
  error: Option<String>,
}

impl Runner {
  fn directory(&self, owner: &str) -> PathBuf {
    pdf_jobs_dir(&self.root, owner)
  }

  fn path(&self, source: &Source) -> PathBuf {
    self.directory(&source.owner).join(&source.item)
  }

  async fn source(&self, owner: &str, id: &str) -> InfuResult<Source> {
    let db = self.db.lock().await;
    Self::source_locked(&db, owner, id)
  }

  fn source_locked(db: &Db, owner: &str, id: &str) -> InfuResult<Source> {
    if !is_uid(id) || !is_uid(owner) {
      return Err("Invalid PDF item or owner.".into());
    }
    let item = db.item.get(&id.to_owned())?;
    if item.owner_id != owner || db.user.get(&item.owner_id).is_none() {
      return Err("Not authorized to reconstruct this PDF.".into());
    }
    if item.mime_type.as_deref() != Some(PDF_SOURCE_MIME_TYPE) || is_in_trash(db, item) {
      return Err("Expected a PDF outside trash.".into());
    }
    if item.file_size_bytes.is_some_and(|size| size < 0 || size > PDF_LIMIT as i64) {
      return Err("PDF exceeds the 128 MiB reconstruction limit.".into());
    }
    // PDF objects are immutable for an item. Layout and title edits change
    // last_modified_date but not the PDF. We also hash the decrypted bytes.
    Ok(Source { owner: owner.to_owned(), item: id.to_owned(), created: item.creation_date, size: item.file_size_bytes })
  }

  async fn load(&self, source: &Source) -> InfuResult<Option<Job>> {
    match fs::read(self.path(source).join("request.json")).await {
      Ok(bytes) => {
        let job: Job = serde_json::from_slice(&bytes)?;
        if job.source.owner != source.owner
          || job.source.item != source.item
          || !is_uid(&job.request_id)
          || job.gateway_job_id.as_deref().is_some_and(|id| !is_uid(id))
          || job.completed_pages > job.page_count
          || job.page_count > 2000
        {
          return Err("Invalid PDF reconstruction state.".into());
        }
        Ok(Some(job))
      }
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
      Err(e) => Err(e.into()),
    }
  }

  async fn write(&self, job: &mut Job) -> InfuResult<()> {
    // Deletion already holds Db. Keep it across the small request commit so
    // a worker cannot recreate state after the item has been removed.
    let db = self.db.lock().await;
    if Self::source_locked(&db, &job.source.owner, &job.source.item).ok().as_ref() != Some(&job.source) {
      remove_dir(self.path(&job.source)).await?;
      return Err("PDF source changed before checkpoint commit.".into());
    }
    self.write_locked(job).await
  }

  async fn write_locked(&self, job: &mut Job) -> InfuResult<()> {
    job.updated = unix_now_secs_i64()?;
    atomic_write(&self.path(&job.source).join("request.json"), &serde_json::to_vec(job)?).await
  }

  async fn current(&self, job: &Job) -> InfuResult<bool> {
    let saved = self.load(&job.source).await?;
    if !saved.is_some_and(|j| j.active() && j.request_id == job.request_id) {
      return Ok(false);
    }
    if self.source(&job.source.owner, &job.source.item).await.ok().as_ref() != Some(&job.source) {
      remove_dir(self.path(&job.source)).await?;
      return Ok(false);
    }
    Ok(true)
  }

  async fn save(&self, job: &mut Job, page: Option<(usize, &[u8])>) -> InfuResult<()> {
    let _guard = self.writes.lock().await;
    if !self.current(job).await? {
      return Err("PDF reconstruction superseded or cancelled.".into());
    }
    if let Some((number, bytes)) = page {
      let path = self.path(&job.source).join("pages").join(format!("{number}.json"));
      atomic_write(&path, bytes).await?;
    }
    self.write(job).await
  }

  async fn endpoint(&self) -> InfuResult<String> {
    let (url, _) = pdf_reconstruction_endpoint(self.gpu.as_deref()).await?;
    Ok(url.as_str().trim_end_matches('/').to_string())
  }

  async fn read_source(&self, job: &Job) -> InfuResult<Vec<u8>> {
    let loaded = read_pdf_object(None, self.db.clone(), self.store.clone(), &job.source.item).await?;
    if loaded.candidate.user_id != job.source.owner
      || loaded.candidate.creation_date != job.source.created
      || loaded.file_bytes.len() > PDF_LIMIT
      || job.source.size.is_some_and(|n| n != loaded.file_bytes.len() as i64)
    {
      return Err("Source PDF changed or exceeds the size limit.".into());
    }
    Ok(loaded.file_bytes)
  }
}

async fn remove_dir(path: PathBuf) -> InfuResult<()> {
  match fs::remove_dir_all(path).await {
    Ok(()) => Ok(()),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
    Err(e) => Err(e.into()),
  }
}

/// Only the owner can read unpublished pages. Keep the request and checkpoint
/// together under the writer lock so a retry cannot substitute another page.
pub(crate) async fn preview_page(owner: &str, id: &str, request_id: &str, number: usize) -> Option<Value> {
  let runner = RUNNER.get()?;
  let _guard = runner.writes.lock().await;
  let source = runner.source(owner, id).await.ok()?;
  let job = runner.load(&source).await.ok()??;
  if job.source != source
    || job.request_id != request_id
    || !(job.active() || matches!(job.status, State::Failed | State::Paused))
    || !(1..=job.page_count).contains(&number)
    || !job.saved_pages.contains(&number)
    || !job.page_hashes.contains_key(&number)
    || job.page_errors.contains_key(&number)
  {
    return None;
  }
  // The item identifies an immutable PDF. Check the page against the
  // upload digest without fetching the entire PDF for each selection.
  let bytes = runner.read_checkpoint(&job, number).await.ok()?;
  let page = validate_page(&bytes, &job, number).ok()?;
  // Item deletion and moves to trash can race the disk read outside writes.
  if runner.source(owner, id).await.ok()? != source {
    return None;
  }
  // The zero-based separator is for assembling documents, not page content.
  let (_, markdown) = page.markdown.split_once("\n\n")?;
  Some(json!({ "requestId": request_id, "pageNumber": number, "markdown": markdown }))
}

/// The file route has already checked read permission. Readers can inspect
/// both extracts, but only the owner may see request details or run jobs.
pub(crate) async fn extraction_info(
  data_dir: &str,
  owner: &str,
  id: &str,
  is_owner: bool,
  in_trash: bool,
  size: Option<i64>,
) -> Value {
  let runner = RUNNER.get();
  let mut job = None;
  let mut checking_gpu = false;
  let capability = if !is_owner {
    Err("Only the PDF owner can run high-quality extraction.")
  } else if in_trash {
    Err("Restore this PDF from trash before running extraction.")
  } else if size.is_some_and(|n| n < 0 || n > PDF_LIMIT as i64) {
    Err("High-quality extraction supports PDFs up to 128 MiB.")
  } else if let Some(runner) = runner {
    // A sleeping GPU host can take ten seconds to time out. Let discovery
    // finish populating its shared cache while readers open saved text.
    let check = tokio::spawn(pdf_reconstruction_endpoint(runner.gpu.as_deref()));
    let capability = match time::timeout(Duration::from_millis(350), check).await {
      Ok(Ok(result)) => result.map(|(_, model)| model),
      Ok(Err(_)) => Err("Could not check GPU tools. Check the Infumap server."),
      Err(_) => {
        checking_gpu = true;
        Err("Checking GPU tools…")
      }
    };
    let _guard = runner.writes.lock().await;
    match runner.source(owner, id).await {
      Ok(source) => match runner.load(&source).await {
        Ok(saved) => {
          job = saved.filter(|j| j.source == source).map(|j| {
            json!({
              "requestId": j.request_id, "status": j.status, "model": j.model, "reasoningEffort": j.reasoning_effort,
              "pageCount": j.page_count, "completedPages": j.completed_pages,
              "currentPage": j.current_page, "attemptedPages": j.attempted_pages,
              "savedPages": j.saved_pages, "pageErrors": j.page_errors,
              "lastError": j.last_error, "errorCode": j.error_code,
            })
          });
          capability
        }
        Err(_) => Err("Cannot read the saved request. Check the reconstruction files on the server."),
      },
      Err(_) => Err("The PDF is no longer available for extraction. Refresh the item."),
    }
  } else {
    Err("PDF reconstruction is unavailable. Check the Infumap server.")
  };
  let (published, damage) = match published::active(data_dir, owner, id).await {
    Ok(pdf) => (
      pdf.map(|p| {
        json!({
          "model": p.manifest.model, "quantization": p.manifest.quantization,
          "reasoningEffort": p.manifest.reasoning_effort,
          "pageCount": p.manifest.page_count, "publishedAt": p.manifest.published_at,
        })
      }),
      None,
    ),
    Err(_) => (
      None,
      Some(
        "High-quality text is missing, damaged or edited. Preserve edits and restore the matching Markdown and manifest on the server.",
      ),
    ),
  };
  let standard = super::read_pdf_text(data_dir, owner, id, super::PdfVersion::Standard).await;
  let fragments = crate::ai::fragment::read_item_fragment_metadata(data_dir, owner, id).await;
  json!({
    "standardAvailable": matches!(standard, Ok(Some(ref text)) if !text.trim().is_empty()),
    "fragmentsAvailable": matches!(fragments, Ok(Some(_))),
    "published": published, "publicationError": damage, "job": job,
    "model": capability.as_ref().ok().and_then(|s| s.as_deref()),
    "unavailable": capability.err(),
    "checkingGpu": checking_gpu,
    "updatingSearch": crate::ai::fragment_indexing::pdf_search_pending(owner, id),
  })
}

pub(crate) async fn command(action: &str, data: &str, owner: Option<&str>) -> InfuResult<Option<String>> {
  let owner = owner.ok_or("Session is required for PDF reconstruction.")?;
  let runner = RUNNER.get().ok_or("PDF reconstruction runner is unavailable.")?;
  handle_command(runner, action, data, owner).await
}

async fn handle_command(runner: &Arc<Runner>, action: &str, data: &str, owner: &str) -> InfuResult<Option<String>> {
  #[derive(Deserialize)]
  #[serde(rename_all = "camelCase")]
  struct Target {
    id: String,
    expected_request_id: Option<String>,
    reasoning_effort: Option<PdfReasoningEffort>,
    #[serde(default)]
    only_if_missing: bool,
  }
  let target: Target = serde_json::from_str(data)?;
  let status = action == "pdf-reconstruction-status";
  let available = if status { runner.endpoint().await.is_ok() } else { runner.gpu.is_some() };
  let _guard = runner.writes.lock().await;
  let source = runner.source(owner, &target.id).await?;
  let mut saved = runner.load(&source).await?;
  if saved.as_ref().is_some_and(|j| j.source != source) {
    remove_dir(runner.path(&source)).await?;
    saved = None;
  }
  if status {
    let active = published::active(&runner.root.to_string_lossy(), owner, &target.id).await;
    let (published, damage) = match active {
      Ok(active) => (active.map(|p| p.manifest), None),
      Err(error) => (None, Some(error.to_string())),
    };
    let updating = crate::ai::fragment_indexing::pdf_search_pending(owner, &target.id);
    return Ok(Some(
      json!({
        "available": available, "job": saved, "published": published, "publicationError": damage,
        "updatingSearch": updating,
      })
      .to_string(),
    ));
  }
  // A stale popup must not cancel a newer request, or start another run
  // just because the one it saw on screen has since completed.
  if let Some(expected) = target.expected_request_id
    && saved.as_ref().map(|j| j.request_id.as_str()).unwrap_or_default() != expected
  {
    return Err("The PDF reconstruction request has changed. Refresh its status.".into());
  }
  let pause = action == "pause-pdf-reconstruction";
  if pause || action == "cancel-pdf-reconstruction" {
    if let Some(job) = &mut saved
      && (job.active() || !pause && job.status == State::Paused)
    {
      let gateway = job.gateway_job_id.take();
      if pause {
        job.status = State::Paused;
        job.current_page = None;
      } else {
        job.status = State::Cancelled;
        job.clear_progress();
        job.last_error = None;
        job.error_code = None;
      }
      runner.write(job).await?;
      // A restored gateway job can already be running while its local
      // request is still queued. Do not wait for the poller to reach it.
      if let Some(id) = gateway {
        runner.release_in_background(id);
      }
      if !pause {
        remove_dir(runner.path(&source).join("pages")).await?;
        remove_dir(runner.path(&source).join("ready")).await?;
      }
    }
    return Ok(Some(serde_json::to_string(&saved)?));
  }
  if !available {
    return Err("Configure gpu_tools_url to reconstruct PDFs.".into());
  }
  if saved.as_ref().is_some_and(Job::active) {
    return Ok(Some(serde_json::to_string(&saved)?));
  }
  if action != "retry-pdf-reconstruction"
    && saved.as_ref().is_some_and(|j| j.error_code.as_deref() == Some(PROMPT_CHANGED))
  {
    return Err("Choose Retry to restart this PDF from page 1.".into());
  }
  // Refuse to spend GPU time on a rerun which cannot safely replace the
  // current generation. Publication repeats this check after inference.
  if published::active(&runner.root.to_string_lossy(), owner, &target.id).await?.is_some() && target.only_if_missing {
    return Ok(Some(serde_json::to_string(&saved)?));
  }
  let resume = action == "resume-pdf-reconstruction";
  let mut job = if resume || action == "retry-pdf-reconstruction" {
    let mut job = if resume {
      saved.filter(|j| j.status == State::Paused).ok_or("No paused PDF reconstruction to resume.")?
    } else {
      saved
        .filter(|j| matches!(j.status, State::Failed | State::Cancelled))
        .ok_or("No failed or cancelled PDF reconstruction to retry.")?
    };
    if job.requires_restart() {
      if resume {
        return Err("PDF extraction has changed. Cancel this run before starting over.".into());
      }
      job.clear_progress();
      job.prompt_version = Some(PDF_RECONSTRUCTION_PROMPT_VERSION);
    }
    if resume || !job.saved_pages.is_empty() {
      if target.reasoning_effort.is_some() && target.reasoning_effort != job.reasoning_effort {
        return Err("Resume or retry with the original PDF reasoning effort.".into());
      }
    } else {
      job.reasoning_effort = Some(target.reasoning_effort.or(job.reasoning_effort).unwrap_or_default());
    }
    job.resuming = resume;
    job.status = if resume && job.complete() { State::Staged } else { State::Queued };
    job.clear_pass();
    job.request_id = new_uid();
    job.gateway_job_id = None;
    job.last_error = None;
    job.error_code = None;
    job.restarts = 0;
    job
  } else {
    if saved.is_some_and(|j| j.status == State::Paused) {
      return Err("Resume or cancel the paused PDF reconstruction first.".into());
    }
    Job::new(source, target.reasoning_effort.unwrap_or_default())
  };
  if job.resume_token.is_none() {
    remove_dir(runner.path(&job.source).join("pages")).await?;
  }
  remove_dir(runner.path(&job.source).join("ready")).await?;
  runner.write(&mut job).await?;
  runner.queue.send(job.clone()).map_err(|_| "PDF reconstruction runner stopped.")?;
  Ok(Some(serde_json::to_string(&job)?))
}

async fn fetch(request: RequestBuilder, job: &mut Job) -> InfuResult<Option<Vec<u8>>> {
  let mut response = request.send().await.map_err(|e| format!("PDF gateway request failed: {e}"))?;
  let status = response.status();
  if status == StatusCode::NOT_FOUND {
    return Ok(None);
  }
  let mut bytes = Vec::new();
  while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
    if bytes.len() + chunk.len() > PAGE_LIMIT {
      return Err("Oversized PDF gateway response.".into());
    }
    bytes.extend_from_slice(&chunk);
  }
  if !status.is_success() {
    let error = parse_pdf_error_response(&String::from_utf8_lossy(&bytes));
    job.error_code = if status == StatusCode::PAYLOAD_TOO_LARGE {
      Some(PDF_TOO_LARGE_ERROR_CODE.to_owned())
    } else {
      error.error_code
    };
    return Err(error.message.unwrap_or_else(|| format!("PDF gateway returned HTTP {status}.")).into());
  }
  Ok(Some(bytes))
}

struct ValidatedPage {
  markdown: String,
  quantization: Option<String>,
}

fn validate_page(bytes: &[u8], job: &Job, number: usize) -> InfuResult<ValidatedPage> {
  if !(1..=job.page_count).contains(&number) {
    return Err("Invalid reconstruction page number.".into());
  }
  let page: Value = serde_json::from_slice(bytes)?;
  let meta = &page["metadata"];
  let prefix = format!("{{{}}}--------\n\n", number - 1);
  let body = page["markdown"].as_str().and_then(|m| m.strip_prefix(&prefix)).ok_or("Missing PDF page marker.")?;
  let blank = meta["blank"].as_bool().ok_or("Missing PDF blank page check.")?;
  let decorative = meta["decorative"].as_bool().ok_or("Missing PDF decorative page status.")?;
  // Only a failed transcription can be followed by a fresh reading.
  let calls = meta["calls"].as_array().ok_or("Missing PDF reading history.")?;
  let valid_calls = match calls.as_slice() {
    [] => blank,
    [first] => !blank && first["reason"] == "transcription" && first["outcome"] == "ok",
    [first, retry] => {
      !blank
        && first["reason"] == "transcription"
        && first["outcome"].as_str().is_some_and(|v| !v.is_empty() && v != "ok")
        && first["validation"].as_str().is_some_and(|v| !v.is_empty())
        && retry["reason"] == "reread"
        && retry["outcome"] == "ok"
    }
    _ => false,
  };
  if page["success"] != true
    || meta["complete"] != true
    || meta["page_number"] != number
    || meta["page_count"] != job.page_count
    || job.source_sha256.is_none()
    || meta["source_sha256"].as_str() != job.source_sha256.as_deref()
    || job.model.as_deref().is_none_or(|m| m.trim().is_empty())
    || meta["model"].as_str() != job.model.as_deref()
    || job.prompt_version != Some(PDF_RECONSTRUCTION_PROMPT_VERSION)
    || meta["prompt_version"] != PDF_RECONSTRUCTION_PROMPT_VERSION
    || job.reasoning_effort.is_none()
    || meta["reasoning_effort"] != json!(job.reasoning_effort)
    || calls.iter().any(|call| call["reasoning_effort"] != meta["reasoning_effort"])
    || (blank && decorative)
    || !valid_calls
    || body.trim().is_empty() != (blank || decorative)
    || ["[UNREADABLE]", "[DECORATIVE]", "[BLANK]", "[UNCLEAR]"].iter().any(|s| body.trim().eq_ignore_ascii_case(s))
  {
    return Err(format!("Incomplete or inconsistent reconstruction of page {number}.").into());
  }
  let warnings = meta["warnings"].as_array().ok_or("Missing PDF page warnings.")?;
  if ((blank || decorative) && !warnings.is_empty())
    || (warnings.is_empty() && body.to_ascii_lowercase().contains("[unclear]"))
    || warnings.iter().any(|w| w.as_str().is_none_or(|s| s.trim().is_empty()))
  {
    return Err(format!("Invalid PDF warnings on page {number}.").into());
  }
  if body.split(['\r', '\n', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}']).any(|line| {
    line.trim().strip_prefix('{').and_then(|s| s.split_once('}')).is_some_and(|(id, rest)| {
      let id = id.strip_prefix('+').unwrap_or(id);
      !id.is_empty()
        && id.bytes().all(|c| c.is_ascii_digit())
        && rest.trim().len() >= 8
        && rest.trim().bytes().all(|c| c == b'-')
    })
  }) {
    return Err(format!("Unexpected page separator in PDF page {number}.").into());
  }
  Ok(ValidatedPage {
    markdown: format!("{prefix}{body}"),
    quantization: meta["quantization"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
  })
}

impl Runner {
  fn release_in_background(self: &Arc<Self>, id: String) {
    // An older gateway may still be spending GPU time on a previous request.
    // Version matching is required for submission, but not for cancellation.
    let runner = self.clone();
    tokio::spawn(async move {
      if let Ok(Some(url)) = resolve_gpu_tool_url(runner.gpu.as_deref(), GPU_TOOL_PDF_RECONSTRUCT_JOBS).await {
        runner.release(url.as_str().trim_end_matches('/'), &id).await;
      }
    });
  }

  async fn release(&self, base: &str, id: &str) {
    let _ = self.http.delete(format!("{base}/{id}")).timeout(Duration::from_secs(15)).send().await;
  }

  async fn restart(&self, job: &mut Job, base: &str) -> InfuResult<()> {
    if let Some(id) = job.gateway_job_id.take() {
      self.release(base, &id).await;
    }
    if job.restarts >= 3 {
      return Err("PDF gateway repeatedly lost the reconstruction job. Retry when GPU tools are stable.".into());
    }
    job.restarts += 1;
    job.clear_pass();
    job.status = State::Queued;
    self.save(job, None).await?;
    time::sleep(Duration::from_secs(2)).await;
    Ok(())
  }

  async fn submit(&self, base: &str, job: &mut Job) -> InfuResult<Remote> {
    let bytes = self.read_source(job).await?;
    let digest = sha256(&bytes);
    if job.source_sha256.as_ref().is_some_and(|old| old != &digest) {
      let _guard = self.writes.lock().await;
      if self.current(job).await? {
        remove_dir(self.path(&job.source)).await?;
      }
      return Err("The source PDF changed.".into());
    }
    job.source_sha256 = Some(digest);
    self.save(job, None).await?;
    let part = Part::bytes(bytes).file_name("source.pdf").mime_str("application/pdf").map_err(|e| e.to_string())?;
    let request = self
      .http
      .post(base)
      .timeout(Duration::from_secs(180))
      .header("Idempotency-Key", format!("{}-{}", job.request_id, job.restarts))
      .header("X-PDF-Saved-Pages", job.saved_ranges())
      .header("X-PDF-Require-Match", if job.require_match() { "1" } else { "0" })
      .query(&[
        ("prompt_version", PDF_RECONSTRUCTION_PROMPT_VERSION.to_string()),
        ("job_protocol", PDF_JOB_PROTOCOL.to_string()),
        ("resume_token", job.resume_token.clone().unwrap_or_default()),
      ])
      .query(&[("reasoning_effort", job.reasoning_effort.ok_or("Missing PDF reasoning effort.")?)])
      .multipart(Form::new().part("file", part));
    let bytes = fetch(request, job).await?.ok_or("PDF reconstruction endpoint not found.")?;
    let remote: Remote = serde_json::from_slice(&bytes)?;
    if !is_uid(&remote.job_id) {
      return Err("Invalid reconstruction job ID.".into());
    }
    job.gateway_job_id = Some(remote.job_id.clone());
    Ok(remote)
  }

  async fn accept_identity(&self, job: &mut Job, remote: &Remote, submitted: bool) -> InfuResult<()> {
    let valid = 1..=remote.page_count;
    if remote.job_protocol != PDF_JOB_PROTOCOL
      || Some(&remote.job_id) != job.gateway_job_id.as_ref()
      || Some(&remote.source_sha256) != job.source_sha256.as_ref()
      || !(1..=2000).contains(&remote.page_count)
      || remote.model.trim().is_empty()
      || remote.prompt_version != PDF_RECONSTRUCTION_PROMPT_VERSION
      || Some(remote.reasoning_effort) != job.reasoning_effort
      || remote.resume_token.is_empty()
      || remote.completed_pages != remote.resumed_pages.len() + remote.available_pages.len()
      || remote.attempted_pages != remote.available_pages.len() + remote.page_errors.len()
      || !remote.resumed_pages.is_disjoint(&remote.available_pages)
      || remote.resumed_pages.iter().chain(&remote.available_pages).any(|n| !valid.contains(n))
      || remote
        .page_errors
        .keys()
        .any(|n| !valid.contains(n) || remote.resumed_pages.contains(n) || remote.available_pages.contains(n))
      || remote.current_page.is_some_and(|n| {
        !valid.contains(&n)
          || remote.resumed_pages.contains(&n)
          || remote.available_pages.contains(&n)
          || remote.page_errors.contains_key(&n)
      })
      || remote.status == "succeeded" && (remote.completed_pages != remote.page_count || !remote.page_errors.is_empty())
    {
      return Err("Inconsistent reconstruction job identity or progress.".into());
    }
    if job.resume_token.as_ref() != Some(&remote.resume_token) {
      if !submitted || !remote.resumed_pages.is_empty() || job.require_match() {
        return Err("Gateway tried to mix PDF reconstruction configurations.".into());
      }
      let _guard = self.writes.lock().await;
      if !self.current(job).await? {
        return Err("PDF reconstruction superseded.".into());
      }
      // Remove old files before committing the new fingerprint. A crash in
      // between must never associate old pages with a new model alias.
      remove_dir(self.path(&job.source).join("pages")).await?;
      job.clear_progress();
      job.model = Some(remote.model.clone());
      job.prompt_version = Some(remote.prompt_version);
      job.page_count = remote.page_count;
      job.resume_token = Some(remote.resume_token.clone());
      self.write(job).await?;
    }
    if job.model.as_ref() != Some(&remote.model)
      || job.prompt_version != Some(remote.prompt_version)
      || remote.page_count != job.page_count
      || submitted && remote.resumed_pages != job.saved_pages
      || job.saved_pages.iter().any(|n| !remote.resumed_pages.contains(n) && !remote.available_pages.contains(n))
    {
      return Err("The gateway changed model, prompt version or page range during reconstruction.".into());
    }
    Ok(())
  }

  async fn read_checkpoint(&self, job: &Job, number: usize) -> InfuResult<Vec<u8>> {
    let path = self.path(&job.source).join("pages").join(format!("{number}.json"));
    if fs::metadata(&path).await?.len() > PAGE_LIMIT as u64 {
      return Err("Oversized saved PDF page.".into());
    }
    let bytes = fs::read(path).await?;
    // Files synced just before a crash may have no recorded digest yet.
    // Check their structure before adopting them.
    if job.page_hashes.get(&number).is_some_and(|digest| *digest != sha256(&bytes)) {
      return Err(format!("Saved PDF page {number} changed.").into());
    }
    Ok(bytes)
  }

  async fn revalidate(&self, job: &mut Job) -> InfuResult<()> {
    // Inspect every physical position, including files written just before
    // a crash interrupted the request.json update.
    if job.resume_token.is_none() {
      return Ok(());
    }
    job.saved_pages.clear();
    job.completed_pages = 0;
    job.saved_bytes = 0;
    for number in 1..=job.page_count {
      let Ok(bytes) = self.read_checkpoint(job, number).await else { continue };
      if validate_page(&bytes, job, number).is_ok() {
        job.record_page(number, &bytes)?;
      }
    }
    job.page_hashes.retain(|n, _| job.saved_pages.contains(n));
    if job.status == State::Staged && !job.complete() {
      // If the completed gateway job still exists it may have the missing
      // bytes. Otherwise the normal lost-job path gets a fresh submit key.
      job.status = State::Queued;
      job.clear_pass();
    }
    self.save(job, None).await
  }

  async fn process(&self, job: &mut Job, base: &str) -> InfuResult<()> {
    let mut outages = 0;
    let mut interrupted_transfers = 0;
    'poll: loop {
      {
        let _guard = self.writes.lock().await;
        if !self.current(job).await? {
          return Ok(());
        }
      }
      let submitted = job.gateway_job_id.is_none();
      let remote = if let Some(id) = &job.gateway_job_id {
        let request = self.http.get(format!("{base}/{id}"));
        match fetch(request, job).await {
          Ok(Some(bytes)) => serde_json::from_slice::<Remote>(&bytes)?,
          Ok(None) => {
            self.restart(job, base).await?;
            continue;
          }
          Err(_) if outages < 5 => {
            outages += 1;
            time::sleep(Duration::from_secs(2 * outages)).await;
            continue;
          }
          Err(e) => return Err(e),
        }
      } else {
        match self.submit(base, job).await {
          Ok(remote) => remote,
          // A lost submit response may still have started a job. Reuse
          // its idempotency key until we know the gateway job was lost.
          Err(_) if job.error_code.is_none() && interrupted_transfers < 3 => {
            interrupted_transfers += 1;
            time::sleep(Duration::from_secs(5 * interrupted_transfers)).await;
            continue;
          }
          Err(e) => return Err(e),
        }
      };
      outages = 0;
      self.accept_identity(job, &remote, submitted).await?;
      if job.status != State::Running
        || job.current_page != remote.current_page
        || job.attempted_pages != remote.attempted_pages
        || job.page_errors != remote.page_errors
      {
        job.status = State::Running;
        job.current_page = remote.current_page;
        job.attempted_pages = remote.attempted_pages;
        job.page_errors = remote.page_errors;
        self.save(job, None).await?;
      }
      let mut lost = false;
      for number in remote.available_pages {
        if job.saved_pages.contains(&number) {
          continue;
        }
        let request = self.http.get(format!("{base}/{}/pages/{number}", remote.job_id));
        let bytes = match fetch(request, job).await {
          Ok(Some(bytes)) => bytes,
          Ok(None) => {
            lost = true;
            break;
          }
          Err(_) if interrupted_transfers < 3 => {
            interrupted_transfers += 1;
            time::sleep(Duration::from_secs(2)).await;
            continue 'poll;
          }
          Err(e) => return Err(e),
        };
        validate_page(&bytes, job, number)?;
        job.record_page(number, &bytes)?;
        self.save(job, Some((number, &bytes))).await?;
      }
      // A file the live gateway skipped may have been damaged during a
      // restart. Harvest its other results before requesting that gap.
      if lost
        || remote.error_code.as_deref() == Some("source_lost")
        || (matches!(remote.status.as_str(), "queued" | "running" | "succeeded")
          && !remote.resumed_pages.is_subset(&job.saved_pages))
      {
        self.restart(job, base).await?;
        continue;
      }
      match remote.status.as_str() {
        "queued" | "running" => time::sleep(Duration::from_secs(2)).await,
        "succeeded" if job.complete() => {
          job.current_page = None;
          job.status = State::Staged;
          return self.save(job, None).await;
        }
        "failed" if remote.error_code.as_deref() == Some("pdf_pages_incomplete") && !job.complete() => {
          job.error_code = remote.error_code;
          return Err(job.incomplete_message().into());
        }
        _ => {
          job.error_code = remote.error_code;
          return Err(remote.error.unwrap_or_else(|| "Incomplete PDF reconstruction.".to_owned()).into());
        }
      }
    }
  }

  async fn run(&self, mut job: Job) -> InfuResult<()> {
    let mut base = None;
    let result: InfuResult<()> = async {
      self.revalidate(&mut job).await?;
      if job.status == State::Staged {
        return self.promote(&mut job).await;
      }
      // During a combined restart the shared model may still be loading.
      for attempt in 0..=3 {
        {
          let _guard = self.writes.lock().await;
          if !self.current(&job).await? {
            return Ok(());
          }
        }
        match self.endpoint().await {
          Ok(url) => {
            base = Some(url);
            break;
          }
          Err(e) if attempt == 3 => return Err(e),
          Err(_) => time::sleep(Duration::from_secs(21)).await,
        }
      }
      time::timeout(Duration::from_secs(86400), self.process(&mut job, base.as_deref().unwrap()))
        .await
        .map_err(|_| "PDF reconstruction exceeded its 24-hour deadline.")??;
      if job.status == State::Staged {
        self.promote(&mut job).await?;
      }
      Ok(())
    }
    .await;
    if let (Some(url), Some(id)) = (base, &job.gateway_job_id) {
      self.release(&url, id).await;
    }
    if let Err(e) = result {
      let _guard = self.writes.lock().await;
      if self.current(&job).await? {
        // A checkpoint write may have failed before the request was synced.
        let mut saved = self.load(&job.source).await?.ok_or("PDF reconstruction request missing.")?;
        // Resume must never silently spend a full run on a different model.
        saved.status = if job.resuming && job.error_code.as_deref() == Some("pdf_identity_changed") {
          State::Paused
        } else {
          State::Failed
        };
        saved.current_page = None;
        saved.last_error = Some(e.to_string());
        saved.error_code = job.error_code;
        self.write(&mut saved).await?;
      }
    }
    Ok(())
  }
}

impl Runner {
  async fn retire_old_request(self: &Arc<Self>, job: &mut Job) -> InfuResult<()> {
    // The manifest swap can precede the final request.json write. Recover
    // that publication without promoting any unpublished staged pages.
    let source = &job.source;
    let published = published::active(&self.root.to_string_lossy(), &source.owner, &source.item).await;
    if let Ok(Some(pdf)) = published
      && pdf.manifest.generation == job.request_id
    {
      job.status = State::Published;
      job.page_hashes.clear();
      job.last_error = None;
      job.error_code = None;
    } else {
      job.status = State::Failed;
      job.clear_progress();
      job.error_code = Some(PROMPT_CHANGED.to_owned());
      job.last_error = Some("PDF extraction has changed. Choose Retry to start again from page 1.".to_owned());
    }
    if let Some(id) = job.gateway_job_id.take() {
      self.release_in_background(id);
    }
    self.write(job).await
  }

  async fn scan(self: &Arc<Self>, mut resume: Option<&mut Vec<Job>>) -> InfuResult<()> {
    let owners = self.db.lock().await.user.all_user_ids();
    let now = unix_now_secs_i64()?;
    for owner in owners {
      let mut entries = match fs::read_dir(self.directory(&owner)).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
        Err(e) => return Err(e.into()),
      };
      while let Some(entry) = entries.next_entry().await? {
        let id = entry.file_name().to_string_lossy().to_string();
        if !is_uid(&id) || !entry.file_type().await?.is_dir() {
          continue;
        }
        let _guard = self.writes.lock().await;
        let Ok(source) = self.source(&owner, &id).await else {
          remove_dir(entry.path()).await?;
          continue;
        };
        let saved = match self.load(&source).await {
          Ok(value) => value,
          Err(e) => {
            log::warn!("Could not load PDF reconstruction for {id}: {e}");
            continue;
          }
        };
        match saved {
          Some(mut job) if job.source == source => {
            if resume.is_some()
              && job.requires_restart()
              && (job.active()
                || job.status == State::Paused
                || job.status == State::Failed && job.error_code.as_deref() != Some(PROMPT_CHANGED))
            {
              self.retire_old_request(&mut job).await?;
            }
            if job.active()
              && let Some(requests) = &mut resume
            {
              requests.push(job);
            } else if resume.is_some() && job.status == State::Published {
              // A shutdown after recording success can interrupt cleanup.
              remove_dir(entry.path().join("pages")).await?;
              remove_dir(entry.path().join("ready")).await?;
            } else if matches!(job.status, State::Cancelled | State::Failed) && now - job.updated > RETAIN_FAILED_SECS {
              remove_dir(entry.path()).await?;
            }
          }
          _ => remove_dir(entry.path()).await?,
        }
      }
    }
    Ok(())
  }
}

pub(crate) async fn init(config: &Config, db: Arc<Mutex<Db>>, store: Arc<ObjectStore>) -> InfuResult<()> {
  let root = expand_tilde(db.lock().await.item.data_dir()).ok_or("Invalid PDF reconstruction directory.")?;
  let (queue, mut requests) = mpsc::unbounded_channel();
  let runner = Arc::new(Runner {
    root,
    db,
    store,
    queue,
    writes: Mutex::new(()),
    gpu: gpu_tools_url_from_config(config)?,
    http: Client::builder()
      .timeout(Duration::from_secs(30))
      .redirect(reqwest::redirect::Policy::none())
      .build()
      .map_err(|e| e.to_string())?,
  });
  RUNNER.set(runner.clone()).map_err(|_| "PDF reconstruction runner already initialized.")?;
  let mut restored = Vec::new();
  if let Err(e) = runner.scan(Some(&mut restored)).await {
    log::warn!("Could not restore PDF reconstruction requests: {e}");
  }
  // Completed documents need no gateway. Do not strand them behind a long
  // reconstruction or an unavailable model during an upgrade.
  restored.sort_by_key(|job| job.status != State::Staged);
  for job in restored {
    runner.queue.send(job).map_err(|_| "PDF reconstruction runner stopped.")?;
  }
  let cleanup = runner.clone();
  tokio::spawn(async move {
    loop {
      time::sleep(Duration::from_secs(3600)).await;
      if let Err(e) = cleanup.scan(None).await {
        log::warn!("Could not clean up PDF reconstruction requests: {e}");
      }
    }
  });
  tokio::spawn(async move {
    while let Some(job) = requests.recv().await {
      if let Err(e) = runner.run(job).await {
        log::error!("Could not update PDF reconstruction state: {e}");
      }
    }
  });
  Ok(())
}

// Older checkpoints only have the served alias. Support sharded GGUF names
// there too. Never infer a quantization from parameter count.
fn model_quantization(model: &str) -> Option<String> {
  let upper = model.to_ascii_uppercase();
  let mut previous = "";
  for quant in upper.trim_end_matches(".GGUF").split('-') {
    let q = quant.strip_prefix('I').unwrap_or(quant);
    if q.strip_prefix('Q').is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()))
      || matches!(quant, "F32" | "F16" | "BF16")
    {
      return Some(if previous == "UD" { format!("UD-{quant}") } else { quant.to_owned() });
    }
    previous = quant;
  }
  None
}

impl Runner {
  async fn promote(&self, job: &mut Job) -> InfuResult<()> {
    let source = job.source.clone();
    let data_dir = self.root.to_string_lossy();
    let dir = published_pdfs_dir(&self.root, &source.owner).join(&source.item);
    let job_dir = self.path(&source);
    let staging = job_dir.join("ready");
    {
      let _guard = self.writes.lock().await;
      if !self.current(job).await? {
        return Ok(());
      }
    }
    let digest = sha256(&self.read_source(job).await?);
    if job.source_sha256.as_ref() != Some(&digest) || !job.complete() {
      return Err("Cannot publish incomplete reconstruction or changed PDF source.".into());
    }

    // Re-read the checkpoints from disk, including their individual source
    // page positions, instead of trusting a job's completed-page counter.
    let mut markdown = String::new();
    let mut quantization = None;
    let mut total_bytes = 0;
    for number in 1..=job.page_count {
      let bytes = self.read_checkpoint(job, number).await?;
      total_bytes += bytes.len();
      if total_bytes > RESULT_LIMIT {
        return Err("PDF reconstruction exceeds the 32 MiB result limit.".into());
      }
      let page = validate_page(&bytes, job, number)?;
      if let Some(label) = page.quantization {
        if quantization.as_ref().is_some_and(|old| old != &label) {
          return Err("PDF pages disagree on the model quantization.".into());
        }
        quantization = Some(label);
      }
      if number > 1 {
        markdown.push_str("\n\n");
      }
      markdown.push_str(&page.markdown);
    }
    let model = job.model.clone().filter(|m| !m.is_empty()).ok_or("Missing reconstruction model.")?;
    let manifest = Publication {
      schema_version: 1,
      generation: job.request_id.clone(),
      owner_id: source.owner.clone(),
      item_id: source.item.clone(),
      source_created: source.created,
      source_size: source.size,
      source_sha256: digest,
      quantization: quantization.or_else(|| model_quantization(&model)),
      model,
      prompt_version: PDF_RECONSTRUCTION_PROMPT_VERSION,
      reasoning_effort: job.reasoning_effort,
      published_at: unix_now_secs_i64()?,
      page_count: job.page_count,
      markdown_sha256: sha256(markdown.as_bytes()),
    };
    // Serialize against cancellation and later requests. Keep the original
    // object read and the large generation write outside the database lock.
    let _guard = self.writes.lock().await;
    if !self.current(job).await? {
      return Ok(());
    }
    manifest.prepare(&staging, markdown.as_bytes()).await?;
    let (item, committed) = {
      // Item deletion and transfers hold this lock. There must be no gap
      // between checking the live owner/revision and swapping the manifest.
      let db = self.db.lock().await;
      if Self::source_locked(&db, &source.owner, &source.item).ok().as_ref() != Some(&source) {
        remove_dir(job_dir).await?;
        return Ok(());
      }
      let saved = self.load(&source).await?.ok_or("Missing reconstruction request.")?;
      if saved.request_id != job.request_id
        || saved.status != State::Staged
        || saved.source != source
        || saved.source_sha256 != job.source_sha256
        || saved.prompt_version != job.prompt_version
        || saved.reasoning_effort != job.reasoning_effort
        || saved.gateway_job_id != job.gateway_job_id
      {
        return Err("Reconstruction request changed before publication.".into());
      }
      let _fragments = crate::ai::fragment::PDF_FRAGMENT_COMMIT.lock().await;
      let input = manifest.fragment_input_sha256()?;
      let publication = published::publish(&dir, &staging, &manifest).await;
      if let Err(error) = &publication {
        // A directory sync can fail after the manifest rename. In that
        // case readers already see the new text, so hide the old index
        // and keep the checkpoints for recovery on restart.
        let visible = published::active(&data_dir, &source.owner, &source.item).await?;
        if !visible.is_some_and(|p| {
          p.manifest.generation == manifest.generation && p.manifest.markdown_sha256 == manifest.markdown_sha256
        }) {
          return Err(error.to_string().into());
        }
      }
      crate::ai::fragment_indexing::mark_pdf_pending(&source.owner, &source.item, input);
      if let Err(error) =
        crate::ai::fragment::delete_item_fragment_artifacts(&data_dir, &source.owner, &source.item).await
      {
        log::warn!("Could not invalidate old PDF fragments for '{}': {error}", source.item);
      }
      job.status = State::Published;
      job.page_hashes.clear();
      // The active manifest is authoritative. A crash here leaves a staged
      // request which can finish this same generation without GPU work.
      let committed = match publication {
        Ok(()) => self.write_locked(job).await,
        Err(error) => Err(error),
      };
      (db.item.get(&source.item)?.clone(), committed)
    };
    if let Err(error) = committed {
      log::warn!("Published PDF '{}', but could not finish saving it: {error}", source.item);
    } else {
      for path in [job_dir.join("pages"), staging] {
        if let Err(error) = remove_dir(path).await {
          log::warn!("Could not clean up PDF checkpoints for '{}': {error}", source.item);
        }
      }
    }
    drop(_guard);
    crate::ai::fragment_indexing::enqueue_fragment_lexical_index_update(&source.owner, &source.item);
    crate::ai::document_pipeline::requeue_document_fragment_item_now(&item).await;
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::storage::object;

  async fn test_runner() -> (Arc<Runner>, mpsc::UnboundedReceiver<Job>, Source, impl Drop) {
    let (db, owner, id, dir) = crate::web::routes::command::test_pdf_db().await;
    let (queue, requests) = mpsc::unbounded_channel();
    let data_dir = db.item.data_dir();
    let store =
      object::new(data_dir, true, false, None, None, None, None, None, false, None, None, None, None, None, None)
        .unwrap();
    let runner = Arc::new(Runner {
      root: data_dir.into(),
      store,
      db: Arc::new(Mutex::new(db)),
      gpu: Some("http://localhost".to_owned()),
      http: Client::new(),
      writes: Mutex::new(()),
      queue,
    });
    let source = runner.source(&owner, &id).await.unwrap();
    (runner, requests, source, dir)
  }

  #[tokio::test]
  async fn effort_is_validated_and_legacy_checkpoints_restart_on_retry() {
    let (runner, mut requests, source, _dir) = test_runner().await;
    let owner = &source.owner;
    let invalid = json!({"id": source.item, "reasoningEffort": "unknown"}).to_string();
    assert!(handle_command(&runner, "start-pdf-reconstruction", &invalid, owner).await.is_err());
    let start = json!({"id": source.item}).to_string();
    handle_command(&runner, "start-pdf-reconstruction", &start, owner).await.unwrap();
    let mut job = requests.try_recv().unwrap();
    assert_eq!(job.reasoning_effort, Some(PdfReasoningEffort::Low));

    job.status = State::Paused;
    job.reasoning_effort = None;
    job.page_count = 2;
    job.completed_pages = 1;
    job.saved_pages.insert(1);
    job.resume_token = Some("legacy-token".into());
    runner.write(&mut job).await.unwrap();
    let mut restored = Vec::new();
    runner.scan(Some(&mut restored)).await.unwrap();
    assert!(restored.is_empty());
    let saved = runner.load(&source).await.unwrap().unwrap();
    assert_eq!(saved.error_code.as_deref(), Some(PROMPT_CHANGED));
    let retry = json!({"id": source.item, "reasoningEffort": "xhigh"}).to_string();
    handle_command(&runner, "retry-pdf-reconstruction", &retry, owner).await.unwrap();
    let job = requests.try_recv().unwrap();
    assert_eq!(job.reasoning_effort, Some(PdfReasoningEffort::XHigh));
    assert!(job.saved_pages.is_empty() && job.resume_token.is_none());
  }

  #[tokio::test]
  async fn pause_preserves_checkpoints_until_explicit_resume_or_discard() {
    let (runner, mut requests, source, _dir) = test_runner().await;
    let owner = source.owner.clone();
    let id = source.item.clone();
    let start = json!({"id": id, "reasoningEffort": "high"}).to_string();
    handle_command(&runner, "start-pdf-reconstruction", &start, &owner).await.unwrap();
    let mut job = requests.try_recv().unwrap();
    assert_eq!(job.reasoning_effort, Some(PdfReasoningEffort::High));
    job.status = State::Running;
    job.model = Some("vision".to_owned());
    job.source_sha256 = Some(sha256(b"x"));
    job.resume_token = Some("token".to_owned());
    job.page_count = 5;
    job.current_page = Some(5);
    runner.write(&mut job).await.unwrap();
    for number in [1, 3, 4] {
      let bytes = serde_json::to_vec(&json!({
        "success": true, "markdown": format!("{{{}}}--------\n\nPage {number}", number - 1),
        "metadata": {
          "complete": true, "page_number": number, "page_count": job.page_count,
          "source_sha256": job.source_sha256, "model": job.model, "prompt_version": job.prompt_version,
          "blank": false, "decorative": false, "warnings": [],
          "reasoning_effort": "high", "calls": [{"reason": "transcription", "outcome": "ok", "reasoning_effort": "high"}]
        }
      }))
      .unwrap();
      let mut wrong: Value = serde_json::from_slice(&bytes).unwrap();
      wrong["metadata"]["calls"][0]["reasoning_effort"] = json!("low");
      assert!(validate_page(&serde_json::to_vec(&wrong).unwrap(), &job, number).is_err());
      job.record_page(number, &bytes).unwrap();
      runner.save(&mut job, Some((number, &bytes))).await.unwrap();
    }

    let target = json!({"id": id, "expectedRequestId": job.request_id}).to_string();
    handle_command(&runner, "pause-pdf-reconstruction", &target, &owner).await.unwrap();
    let mut restored = Vec::new();
    runner.scan(Some(&mut restored)).await.unwrap();
    assert!(restored.is_empty());
    let paused = runner.load(&source).await.unwrap().unwrap();
    assert!(paused.status == State::Paused);
    assert_eq!(paused.current_page, None);
    assert_eq!(paused.saved_ranges(), "1,3-4");
    assert_eq!(paused.page_hashes, job.page_hashes);
    assert!(runner.save(&mut job, None).await.is_err());
    assert!(handle_command(&runner, "start-pdf-reconstruction", &target, &owner).await.is_err());

    let changed = json!({"id": id, "reasoningEffort": "low"}).to_string();
    assert!(handle_command(&runner, "resume-pdf-reconstruction", &changed, &owner).await.is_err());
    let pages = runner.path(&source).join("pages");
    fs::write(pages.join("4.json"), b"damaged").await.unwrap();
    handle_command(&runner, "resume-pdf-reconstruction", &target, &owner).await.unwrap();
    let mut resumed = requests.try_recv().unwrap();
    assert_ne!(resumed.request_id, job.request_id);
    assert!(resumed.status == State::Queued);
    assert_eq!(resumed.resume_token, job.resume_token);
    assert!(resumed.require_match());
    assert_eq!(resumed.reasoning_effort, Some(PdfReasoningEffort::High));
    runner.revalidate(&mut resumed).await.unwrap();
    assert_eq!(resumed.saved_ranges(), "1,3");
    assert!(runner.save(&mut job, None).await.is_err());
    assert!(handle_command(&runner, "cancel-pdf-reconstruction", &target, &owner).await.is_err());

    let target = json!({"id": id, "expectedRequestId": resumed.request_id}).to_string();
    handle_command(&runner, "pause-pdf-reconstruction", &target, &owner).await.unwrap();
    handle_command(&runner, "cancel-pdf-reconstruction", &target, &owner).await.unwrap();
    assert!(!pages.exists());
    assert!(handle_command(&runner, "resume-pdf-reconstruction", &target, &owner).await.is_err());
  }
}

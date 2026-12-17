use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use config::Config;
use infusdk::util::infu::InfuResult;
use once_cell::sync::OnceCell;
use reqwest::Url;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::config::CONFIG_GPU_TOOLS_URL;

pub const GPU_TOOL_IMAGE_EXTRACT: &str = "image_extract";
pub const GPU_TOOL_PDF_EXTRACT: &str = "pdf_extract";
pub const GPU_TOOL_PDF_EXTRACT_JOBS: &str = "pdf_extract_jobs";
pub const GPU_TOOL_PDF_RECONSTRUCT_JOBS: &str = "pdf_reconstruct_jobs";
pub(crate) const PDF_RECONSTRUCTION_PROMPT_VERSION: u32 = 7;
pub(crate) const PDF_JOB_PROTOCOL: u32 = 2;
pub const GPU_TOOL_PDF_EXTRACT_CAPTION_ONLY: &str = "pdf_extract_caption_only";
/// Base URL of an OpenAI-compatible Chat Completions API served by the image extraction model.
pub const GPU_TOOL_CHAT: &str = "chat";

const DISCOVERY_PATH: &str = "/gpu-tools";
const DISCOVERY_REQUEST_TIMEOUT_SECS: u64 = 10;

const DISCOVERY_CACHE_SECS: u64 = 60;

// The UI may show the category, but never the configured URL or an upstream response body.
#[derive(Clone)]
struct DiscoveryFailure {
  public: &'static str,
  detail: String,
}

type CachedDiscovery = (Instant, Result<Arc<GpuToolsDocument>, DiscoveryFailure>);
static GPU_TOOLS_DISCOVERY_CACHE: OnceCell<Mutex<HashMap<String, CachedDiscovery>>> = OnceCell::new();

#[derive(Clone, Deserialize)]
struct GpuToolsDocument {
  schema_version: u32,
  endpoints: Vec<GpuToolEndpoint>,
}

#[derive(Clone, Deserialize)]
struct GpuToolEndpoint {
  id: String,
  path: String,
  #[serde(default)]
  model: serde_json::Value,
  #[serde(default)]
  prompt_version: serde_json::Value,
  #[serde(default)]
  job_protocol: serde_json::Value,
}

/// Use the same discovery cache as the runner. A popup must not load a
/// model or send inference requests just to show which model would run.
pub(crate) async fn pdf_reconstruction_endpoint(gpu: Option<&str>) -> Result<(Url, Option<String>), &'static str> {
  let gpu = gpu.ok_or("Configure gpu_tools_url on the PDF's server to enable high-quality extraction.")?;
  let base = normalized_gpu_tools_base_url(gpu).map_err(|_| "Check gpu_tools_url on the PDF's server.")?;
  let doc = cached_gpu_tools_discovery(&base).await.1.map_err(|failure| failure.public)?;
  let endpoint = doc
    .endpoints
    .iter()
    .find(|e| e.id == GPU_TOOL_PDF_RECONSTRUCT_JOBS)
    .ok_or("GPU tools does not offer PDF reconstruction. Check the PDF service and shared vision model.")?;
  if endpoint.prompt_version != PDF_RECONSTRUCTION_PROMPT_VERSION {
    return Err("PDF prompt version mismatch. Update Infumap and GPU tools together.");
  }
  if endpoint.job_protocol != PDF_JOB_PROTOCOL {
    return Err("PDF job protocol mismatch. Update Infumap and GPU tools together.");
  }
  let url = endpoint_url(&base, &endpoint.path)
    .map_err(|_| "Check the PDF reconstruction endpoint on the GPU tools server.")?;
  Ok((url, endpoint.model.as_str().map(str::to_owned)))
}

impl GpuToolsDocument {
  fn endpoint_path(&self, endpoint_id: &str) -> Option<&str> {
    self.endpoints.iter().find(|endpoint| endpoint.id == endpoint_id).map(|endpoint| endpoint.path.as_str())
  }
}

pub fn gpu_tools_url_from_config(config: &Config) -> InfuResult<Option<String>> {
  match config.get_string(CONFIG_GPU_TOOLS_URL) {
    Ok(value) => {
      let trimmed = value.trim();
      if trimmed.is_empty() { Ok(None) } else { Ok(Some(trimmed.to_owned())) }
    }
    Err(_) => Ok(None),
  }
}

pub async fn resolve_configured_gpu_tool_url(config: &Config, endpoint_id: &str) -> InfuResult<Option<Url>> {
  let gpu_tools_url = gpu_tools_url_from_config(config)?;
  resolve_gpu_tool_url(gpu_tools_url.as_deref(), endpoint_id).await
}

pub async fn resolve_gpu_tool_url(gpu_tools_url: Option<&str>, endpoint_id: &str) -> InfuResult<Option<Url>> {
  let Some(gpu_tools_url) = gpu_tools_url.map(str::trim).filter(|url| !url.is_empty()) else {
    return Ok(None);
  };
  let base_url = normalized_gpu_tools_base_url(gpu_tools_url)?;
  let discovery = cached_gpu_tools_discovery(&base_url).await.1.map_err(|failure| failure.detail)?;
  let Some(endpoint_path) = discovery.endpoint_path(endpoint_id) else {
    return Ok(None);
  };
  Ok(Some(endpoint_url(&base_url, endpoint_path)?))
}

/// Only match errors produced by discovery and the extraction clients.
/// Generic timeouts can also come from reading the source object.
pub(super) fn gpu_unavailable(reason: &str) -> bool {
  let reason = reason.strip_prefix("Could not discover PDF first-page caption fallback endpoint: ").unwrap_or(reason);
  if let Some(detail) = reason
    .strip_prefix("Text extraction endpoint unavailable: ")
    .or_else(|| reason.strip_prefix("Image tagging endpoint unavailable: "))
  {
    // These clients also use EndpointUnavailable for malformed responses
    // and expired jobs. Retrying those on every discovery can repeat costly work.
    return detail.starts_with("error sending request")
      || detail.starts_with("Could not submit async job:")
      || detail.starts_with("Could not poll async job:")
      || detail.starts_with("Could not fetch async job result:")
      || detail.starts_with("Could not read ")
      || detail.starts_with("HTTP 5")
      || detail.starts_with("Async submit returned HTTP 5")
      || detail.starts_with("Async poll returned HTTP 5");
  }
  [
    "Could not call GPU tools discovery endpoint",
    "Could not read GPU tools discovery response",
    "Could not parse GPU tools discovery response",
    "GPU tools discovery endpoint",
    "Configured GPU service does not advertise",
  ]
  .iter()
  .any(|prefix| reason.starts_with(prefix))
}

/// A cached success from before the outage cannot confirm recovery. Waiting
/// workers share this check with the PDF popup, even when nobody opens it.
pub(super) async fn gpu_tool_recovered(gpu: Option<&str>, endpoint: &str, since: Instant) -> bool {
  let Some(base) = gpu.and_then(|url| normalized_gpu_tools_base_url(url).ok()) else { return false };
  let (fetched, result) = cached_gpu_tools_discovery(&base).await;
  fetched > since && result.is_ok_and(|doc| doc.endpoint_path(endpoint).is_some())
}

async fn cached_gpu_tools_discovery(base_url: &Url) -> CachedDiscovery {
  let cache_key = base_url.as_str().trim_end_matches('/').to_owned();
  let cache = GPU_TOOLS_DISCOVERY_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
  // Also cache failures briefly and serialize refreshes to avoid one discovery
  // request per queued item during a long outage.
  let mut cache = cache.lock().await;
  if let Some((fetched, result)) = cache.get(&cache_key) {
    if fetched.elapsed() < Duration::from_secs(DISCOVERY_CACHE_SECS) {
      return (*fetched, result.clone());
    }
  }
  let result = fetch_gpu_tools_discovery(base_url).await.map(Arc::new);
  let previous = cache.get(&cache_key).and_then(|(_, result)| result.as_ref().err());
  match &result {
    Err(failure) if previous.is_none_or(|old| old.public != failure.public) => {
      log::warn!("GPU tools discovery failed. {}", failure.public);
    }
    Ok(_) if previous.is_some() => log::info!("GPU tools discovery succeeded again."),
    _ => {}
  }
  let entry = (Instant::now(), result);
  cache.insert(cache_key, entry.clone());
  entry
}

async fn fetch_gpu_tools_discovery(base_url: &Url) -> Result<GpuToolsDocument, DiscoveryFailure> {
  let discovery_url = endpoint_url(base_url, DISCOVERY_PATH)
    .map_err(|e| DiscoveryFailure { public: "Check gpu_tools_url on the PDF's server.", detail: e.to_string() })?;
  let client = reqwest::ClientBuilder::new()
    .timeout(Duration::from_secs(DISCOVERY_REQUEST_TIMEOUT_SECS))
    .build()
    .map_err(|e| DiscoveryFailure {
      public: "Could not initialize GPU tools discovery on the PDF's server.",
      detail: format!("Could not build GPU tools discovery HTTP client: {e}"),
    })?;
  let response = client.get(discovery_url.clone()).send().await.map_err(|e| DiscoveryFailure {
    public: if e.is_timeout() {
      "GPU tools discovery timed out. Check connectivity from the PDF's server to the gateway."
    } else {
      "The PDF's server could not connect to GPU tools. Check gpu_tools_url and gateway access from that server."
    },
    detail: format!("Could not call GPU tools discovery endpoint '{discovery_url}': {e}"),
  })?;
  let status = response.status();
  let body = response.text().await.map_err(|e| DiscoveryFailure {
    public: "The PDF's server could not read the GPU tools discovery response.",
    detail: format!("Could not read GPU tools discovery response body from '{discovery_url}': {e}"),
  })?;
  if !status.is_success() {
    return Err(DiscoveryFailure {
      public: match status.as_u16() {
        401 | 403 => "The gateway denied the PDF server access to /gpu-tools.",
        404 => "The gateway could not find /gpu-tools. Check gpu_tools_url on the PDF's server.",
        _ => "GPU tools discovery returned an HTTP error. Check the gateway and Infumap server logs.",
      },
      detail: format!("GPU tools discovery endpoint '{discovery_url}' returned HTTP {status}: {body}"),
    });
  }
  let discovery = serde_json::from_str::<GpuToolsDocument>(&body).map_err(|e| DiscoveryFailure {
    public: "Invalid GPU tools discovery response. Check that gpu_tools_url points to the gateway.",
    detail: format!("Could not parse GPU tools discovery response from '{discovery_url}': {e}"),
  })?;
  if discovery.schema_version != 1 {
    return Err(DiscoveryFailure {
      public: "Unsupported GPU tools discovery version. Check the gateway and Infumap versions.",
      detail: format!(
        "GPU tools discovery endpoint '{discovery_url}' returned unsupported schema_version {}.",
        discovery.schema_version
      ),
    });
  }
  Ok(discovery)
}

fn normalized_gpu_tools_base_url(gpu_tools_url: &str) -> InfuResult<Url> {
  let mut url = Url::parse(gpu_tools_url)
    .map_err(|e| format!("Could not parse {} '{}': {}", CONFIG_GPU_TOOLS_URL, gpu_tools_url, e))?;
  url.set_query(None);
  url.set_fragment(None);
  let path = url.path().trim_end_matches('/').to_owned();
  if let Some(prefix) = path.strip_suffix(DISCOVERY_PATH) {
    url.set_path(if prefix.is_empty() { "/" } else { prefix });
  }
  Ok(url)
}

fn endpoint_url(base_url: &Url, endpoint_path: &str) -> InfuResult<Url> {
  let mut url = base_url.clone();
  url.set_path(&joined_endpoint_path(base_url.path(), endpoint_path));
  url.set_query(None);
  url.set_fragment(None);
  Ok(url)
}

fn joined_endpoint_path(base_path: &str, endpoint_path: &str) -> String {
  let base_path = base_path.trim_end_matches('/');
  let endpoint_path = endpoint_path.trim_start_matches('/');
  if base_path.is_empty() {
    format!("/{endpoint_path}")
  } else if endpoint_path.is_empty() {
    base_path.to_owned()
  } else {
    format!("{base_path}/{endpoint_path}")
  }
}

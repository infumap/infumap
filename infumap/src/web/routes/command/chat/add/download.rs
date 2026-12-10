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

//! Text items whose text is downloaded from a web address ("fromUrl"), through the service `web_download_url` names.
//!
//! Infumap doesn't fetch pages itself. Getting a page's text can take a real browser, a person passing a challenge in
//! one, and PDF extraction; a separate service (IMWebSearch's `/download`) does that, and Infumap only needs its
//! interface: `POST {"url": …}` as JSON; 200 with the text as the body and the address it was read from, after
//! redirects, in `X-Final-Url`; otherwise `{"error": …}`.
//!
//! The text goes from the service into the item without passing through the model, which is the point: a model that
//! fetched a page and then wrote it into a text item would spend the page's length twice, in its context and its
//! output.

use std::sync::Arc;
use std::time::Duration;

use config::Config;
use infusdk::util::infu::InfuResult;
use reqwest::{StatusCode, Url};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::spec::AddCall;
use crate::config::CONFIG_WEB_DOWNLOAD_URL;

/// Above the download service's own budget for one page: IMWebSearch allows up to five minutes when a person may have
/// to pass a challenge in the relay browser.
const TIMEOUT: Duration = Duration::from_secs(6 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const FINAL_URL_HEADER: &str = "x-final-url";
/// The most text one download may give, and all of a call's downloads, in bytes. Far above a press release or an
/// article; an item past it is not added rather than cut short, since a cut document would pass for a whole one.
pub const MAX_DOWNLOAD_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_CALL_DOWNLOAD_BYTES: usize = 64 * 1024 * 1024;
/// How many downloads run at once. The service paces itself per site; this only keeps a long call moving.
const CONCURRENT_DOWNLOADS: usize = 4;

#[derive(Clone, Debug)]
pub struct Downloader {
  endpoint: Url,
  client: reqwest::Client,
}

impl Downloader {
  /// The configured download service, if there is one. A malformed `web_download_url` is refused at startup, so here
  /// it only means there is none.
  pub fn from_config(config: &Config) -> InfuResult<Option<Downloader>> {
    let Some(endpoint) = web_download_url_from_config(config)? else {
      return Ok(None);
    };
    let client = reqwest::Client::builder()
      // The address is the operator's: a redirect from it is a misconfiguration, not somewhere to send requests.
      .redirect(reqwest::redirect::Policy::none())
      .connect_timeout(CONNECT_TIMEOUT)
      .timeout(TIMEOUT)
      .build()
      .map_err(|e| format!("Could not build the HTTP client for {CONFIG_WEB_DOWNLOAD_URL}: {e}"))?;
    Ok(Some(Downloader { endpoint, client }))
  }

  /// The text at `url`, and where it came from after redirects; or why it couldn't be had, written for the model.
  async fn download(&self, url: &str) -> Result<(String, Option<String>), String> {
    let mut response =
      self.client.post(self.endpoint.clone()).json(&json!({ "url": url })).send().await.map_err(|e| {
        match e.is_timeout() {
          true => "the download took too long".to_owned(),
          false => format!("the download service couldn't be reached ({e})"),
        }
      })?;
    let status = response.status();
    let final_url = response
      .headers()
      .get(FINAL_URL_HEADER)
      .and_then(|value| value.to_str().ok())
      .filter(|value| Url::parse(value).is_ok_and(|url| matches!(url.scheme(), "http" | "https")))
      .map(str::to_owned);
    let mut body = Vec::new();
    loop {
      match response.chunk().await {
        Ok(Some(chunk)) => {
          body.extend_from_slice(&chunk);
          if body.len() > MAX_DOWNLOAD_BYTES {
            return Err(format!("its text is over the {} MiB a download may be", MAX_DOWNLOAD_BYTES / (1024 * 1024)));
          }
        }
        Ok(None) => break,
        Err(e) if e.is_timeout() => return Err("the download took too long".to_owned()),
        Err(e) => return Err(format!("the download was cut off ({e})")),
      }
    }
    if status != StatusCode::OK {
      return Err(error_message(status, &body));
    }
    let text = String::from_utf8(body).map_err(|_| "the download service sent text that isn't UTF-8".to_owned())?;
    if text.trim().is_empty() {
      return Err("the page has no text".to_owned());
    }
    Ok((text, final_url))
  }
}

pub fn web_download_url_from_config(config: &Config) -> InfuResult<Option<Url>> {
  let Ok(value) = config.get_string(CONFIG_WEB_DOWNLOAD_URL) else {
    return Ok(None);
  };
  let value = value.trim();
  if value.is_empty() {
    return Ok(None);
  }
  let url = Url::parse(value).map_err(|e| format!("{CONFIG_WEB_DOWNLOAD_URL} '{value}' is not a valid URL: {e}"))?;
  if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
    return Err(format!("{CONFIG_WEB_DOWNLOAD_URL} '{value}' must be an http or https URL.").into());
  }
  Ok(Some(url))
}

/// The service's own message, which says what went wrong with the page, or the status if it gave none.
fn error_message(status: StatusCode, body: &[u8]) -> String {
  let message = serde_json::from_slice::<Value>(body)
    .ok()
    .and_then(|value| value.get("error").and_then(Value::as_str).map(str::to_owned))
    .filter(|message| !message.trim().is_empty());
  match message {
    Some(message) => message,
    None => format!("the download service answered {status}"),
  }
}

/// Downloads the text of the call's "fromUrl" text items, without the database lock, a few at a time. Each gets its
/// text and where it came from, or why it failed: one failure doesn't stop the rest. Past the call's limit, later
/// items fail, in the call's order, so the same call fails the same items.
pub async fn download_all(downloader: &Downloader, call: &mut AddCall) {
  let urls = call.texts().into_iter().map(|text| text.from_url.clone()).collect::<Vec<_>>();
  let permits = Arc::new(Semaphore::new(CONCURRENT_DOWNLOADS));
  let mut downloads = JoinSet::new();
  for (index, url) in urls.into_iter().enumerate() {
    let Some(url) = url else { continue };
    let (downloader, permits) = (downloader.clone(), permits.clone());
    downloads.spawn(async move {
      let _permit = permits.acquire_owned().await;
      (index, downloader.download(&url).await)
    });
  }
  let mut results = Vec::new();
  while let Some(joined) = downloads.join_next().await {
    match joined {
      Ok(result) => results.push(result),
      // A task that panicked leaves its item without text; it is marked failed below.
      Err(e) => log::warn!("A download task failed: {e}"),
    }
  }
  results.sort_by_key(|(index, _)| *index);
  let mut results = results.into_iter().peekable();
  let mut total = 0;
  for (index, text) in call.texts_mut().into_iter().enumerate() {
    if text.from_url.is_none() {
      continue;
    }
    let result = match results.peek() {
      Some((at, _)) if *at == index => results.next().map(|(_, result)| result),
      _ => None,
    };
    match result {
      Some(Ok((downloaded, final_url))) => {
        total += downloaded.len();
        if total > MAX_CALL_DOWNLOAD_BYTES {
          text.failed = Some(format!(
            "the call's downloads came to over {} MiB; add this one in a later call",
            MAX_CALL_DOWNLOAD_BYTES / (1024 * 1024)
          ));
          continue;
        }
        text.text = downloaded;
        text.final_url = final_url;
      }
      Some(Err(message)) => text.failed = Some(message),
      None => text.failed = Some("the download failed".to_owned()),
    }
  }
}

#[cfg(test)]
pub(super) mod tests {
  use super::super::spec::parse_call;
  use super::*;
  use config::{File, FileFormat};
  use std::net::SocketAddr;
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  use tokio::net::TcpListener;

  /// A download service answering by the requested address: `/ok/…` with its path as the text, `/redirected` from
  /// elsewhere, `/big` with more than a download may be, `/empty` with nothing, and anything else with an error.
  pub async fn fake_service() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
      loop {
        let Ok((mut stream, _)) = listener.accept().await else { return };
        tokio::spawn(async move {
          let mut request = Vec::new();
          let mut buffer = [0u8; 4096];
          // Headers, then a body of the length they give.
          let (head_end, length) = loop {
            let read = stream.read(&mut buffer).await.unwrap();
            request.extend_from_slice(&buffer[..read]);
            if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
              let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
              let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .map_or(0, |value| value.trim().parse::<usize>().unwrap());
              break (end + 4, length);
            }
          };
          while request.len() < head_end + length {
            let read = stream.read(&mut buffer).await.unwrap();
            request.extend_from_slice(&buffer[..read]);
          }
          let body: Value = serde_json::from_slice(&request[head_end..]).unwrap();
          let url = body["url"].as_str().unwrap().to_owned();
          let path = Url::parse(&url).unwrap().path().to_owned();
          let (status, headers, text) = if let Some(rest) = path.strip_prefix("/ok/") {
            ("200 OK", format!("x-final-url: {url}\r\n"), format!("# {rest}\n\nText of {rest}."))
          } else if path == "/redirected" {
            ("200 OK", "x-final-url: https://elsewhere.example/final\r\n".to_owned(), "Moved text.".to_owned())
          } else if path == "/big" {
            ("200 OK", String::new(), "x".repeat(MAX_DOWNLOAD_BYTES + 1))
          } else if path == "/empty" {
            ("200 OK", String::new(), " \n".to_owned())
          } else {
            ("502 Bad Gateway", String::new(), json!({ "error": "Failed to fetch URL: HTTP 404" }).to_string())
          };
          let response =
            format!("HTTP/1.1 {status}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n", text.len());
          let _ = stream.write_all(response.as_bytes()).await;
          let _ = stream.write_all(text.as_bytes()).await;
        });
      }
    });
    addr
  }

  pub fn downloader(addr: SocketAddr) -> Downloader {
    let config = Config::builder()
      .add_source(File::from_str(&format!("web_download_url = \"http://{addr}/download\""), FileFormat::Toml))
      .build()
      .unwrap();
    Downloader::from_config(&config).unwrap().unwrap()
  }

  #[test]
  fn the_setting_must_be_a_web_address() {
    let from = |toml: &str| {
      let config = Config::builder().add_source(File::from_str(toml, FileFormat::Toml)).build().unwrap();
      web_download_url_from_config(&config)
    };
    assert!(from("").unwrap().is_none());
    assert!(from("web_download_url = \" \"").unwrap().is_none());
    assert_eq!(
      from("web_download_url = \"http://127.0.0.1:8791/download\"").unwrap().unwrap().as_str(),
      "http://127.0.0.1:8791/download"
    );
    assert!(from("web_download_url = \"127.0.0.1:8791\"").is_err());
    assert!(from("web_download_url = \"file:///tmp/x\"").is_err());
  }

  #[tokio::test]
  async fn each_download_gets_its_text_or_its_failure() {
    let downloader = downloader(fake_service().await);
    let text = |title: &str, url: &str| json!({"type": "text", "title": title, "fromUrl": url});
    let mut call = parse_call(&json!({"additions": [{"at": {"into": "infumap://0123456789abcdef0123456789abcdef"},
      "items": [
        text("a.md", "https://news.example/ok/a"),
        {"type": "text", "title": "given.md", "text": "Given."},
        text("missing.md", "https://news.example/missing"),
        text("moved.md", "https://news.example/redirected"),
        text("big.md", "https://news.example/big"),
        text("empty.md", "https://news.example/empty"),
        {"type": "note", "text": "Row", "attachments": [text("b.md", "https://news.example/ok/b")]}]}]}))
    .unwrap();
    download_all(&downloader, &mut call).await;
    let texts = call.texts();
    let outcome =
      |index: usize| (texts[index].text.as_str(), texts[index].final_url.as_deref(), texts[index].failed.as_deref());
    assert_eq!(outcome(0), ("# a\n\nText of a.", Some("https://news.example/ok/a"), None));
    assert_eq!(outcome(1), ("Given.", None, None));
    assert_eq!(outcome(2), ("", None, Some("Failed to fetch URL: HTTP 404")));
    assert_eq!(outcome(3), ("Moved text.", Some("https://elsewhere.example/final"), None));
    assert_eq!(outcome(4).2, Some("its text is over the 16 MiB a download may be"));
    assert_eq!(outcome(5).2, Some("the page has no text"));
    assert_eq!(outcome(6), ("# b\n\nText of b.", Some("https://news.example/ok/b"), None));
  }

  #[tokio::test]
  async fn an_unreachable_service_fails_each_download() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let mut call = parse_call(&json!({"additions": [{"at": {"into": "infumap://0123456789abcdef0123456789abcdef"},
      "items": [{"type": "text", "title": "a.md", "fromUrl": "https://news.example/ok/a"}]}]}))
    .unwrap();
    download_all(&downloader(addr), &mut call).await;
    assert!(call.texts()[0].failed.as_deref().unwrap().starts_with("the download service couldn't be reached"));
  }
}

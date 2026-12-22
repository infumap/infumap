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

//! A stand-in for llama-server in tests: it records each request body and streams back what the test says to.

use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;

/// Lets a test hold an in-flight request and know when the server tried to send its reply.
#[derive(Default)]
pub struct ReplyGate {
  pub received: Notify,
  pub release: Notify,
  pub sent: Notify,
}

/// What the fake server sends for one request.
pub struct FakeReply {
  /// The `data:` payloads, in order. `[DONE]` follows them.
  pub chunks: Vec<Value>,
  pub gate: Option<Arc<ReplyGate>>,
}

impl FakeReply {
  /// A reply whose text is `text`.
  pub fn text(text: &str) -> Self {
    Self {
      chunks: vec![
        serde_json::json!({ "choices": [{ "index": 0, "delta": { "content": text } }] }),
        serde_json::json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }] }),
      ],
      gate: None,
    }
  }

  /// A reply that calls the tool `name` with `arguments`, encoded as a string as providers send them.
  pub fn tool_call(name: &str, arguments: &Value) -> Self {
    let call = serde_json::json!({
      "index": 0, "id": "call-1", "type": "function",
      "function": { "name": name, "arguments": arguments.to_string() },
    });
    Self {
      chunks: vec![
        serde_json::json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [call] } }] }),
        serde_json::json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }] }),
      ],
      gate: None,
    }
  }
}

/// Starts the server. `respond` is given each request body and how many came before it. Returns the chat completions
/// URL and the request bodies received so far.
pub async fn fake_model_server_with(
  respond: impl Fn(&Value, usize) -> FakeReply + Send + Sync + 'static,
) -> (reqwest::Url, Arc<Mutex<Vec<Value>>>) {
  fake_model_server_recording(|body| serde_json::from_slice(body).unwrap(), respond).await
}

/// Replay tests keep the original body bytes so a JSON round trip cannot hide formatting changes.
pub async fn fake_model_server_recording<T: Send + 'static>(
  record: fn(&[u8]) -> T,
  respond: impl Fn(&T, usize) -> FakeReply + Send + Sync + 'static,
) -> (reqwest::Url, Arc<Mutex<Vec<T>>>) {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = reqwest::Url::parse(&format!("http://{}/v1/chat/completions", listener.local_addr().unwrap())).unwrap();
  let bodies = Arc::new(Mutex::new(Vec::new()));
  let recorded = bodies.clone();
  let respond = Arc::new(respond);
  tokio::spawn(async move {
    while let Ok((mut socket, _)) = listener.accept().await {
      let (recorded, respond) = (recorded.clone(), respond.clone());
      tokio::spawn(async move {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 8192];
        let header_end = loop {
          let read = socket.read(&mut chunk).await.unwrap();
          if read == 0 {
            return;
          }
          buffer.extend_from_slice(&chunk[..read]);
          if let Some(index) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
          }
        };
        let headers = String::from_utf8_lossy(&buffer[..header_end]).to_lowercase();
        let length = headers
          .lines()
          .find_map(|line| line.strip_prefix("content-length:"))
          .map_or(0, |value| value.trim().parse::<usize>().unwrap());
        while buffer.len() < header_end + length {
          let read = socket.read(&mut chunk).await.unwrap();
          if read == 0 {
            break;
          }
          buffer.extend_from_slice(&chunk[..read]);
        }
        let body = record(&buffer[header_end..header_end + length]);
        let reply = {
          let mut recorded = recorded.lock().unwrap();
          let reply = respond(&body, recorded.len());
          recorded.push(body);
          reply
        };
        if let Some(gate) = &reply.gate {
          gate.received.notify_one();
          gate.release.notified().await;
        }
        let mut response = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n".to_owned();
        for chunk in reply.chunks {
          response.push_str(&format!("data: {chunk}\n\n"));
        }
        response.push_str("data: [DONE]\n\n");
        // The client may have gone, when a test cancels a request in flight.
        let _ = socket.write_all(response.as_bytes()).await;
        socket.shutdown().await.ok();
        if let Some(gate) = reply.gate {
          gate.sent.notify_one();
        }
      });
    }
  });
  (url, bodies)
}

/// A server configuration with one provider, `test`, at the fake model server.
pub fn fake_provider_config(url: &reqwest::Url) -> Arc<config::Config> {
  let base_url = url.as_str().strip_suffix("/chat/completions").unwrap();
  Arc::new(
    config::Config::builder()
      .add_source(config::File::from_str(
        &format!("[[chat_providers]]\nid = \"test\"\nurl = \"{base_url}\"\nadapter = \"openai_compatible\"\ndiscover_models = false\ntrusted = true"),
        config::FileFormat::Toml,
      ))
      .build()
      .unwrap(),
  )
}
